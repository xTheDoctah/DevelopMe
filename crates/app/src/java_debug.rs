//! L'adapter per Java: un debug adapter che gira dentro Fucina invece che in un programma.
//!
//! Verso la sessione parla DAP come gli altri, verso la JVM parla JDWP. Tutto avviene in un
//! thread suo, che riceve in un solo canale le richieste, gli eventi della JVM e la fine dei
//! programmi. La JVM si collega a una porta su cui Fucina ascolta, solo su questo computer: così
//! nessuno può collegarsi al suo posto, e la porta è sempre libera.

use std::{
    collections::{BTreeMap, HashMap},
    env, fs, io,
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

use async_channel::Sender;
use developme_plugin_api::Process;
use serde_json::{Value, json};

use crate::{
    framed::{BACKLOG, Incoming},
    java_eval::{self, Expression},
    java_launch::{self, Build, Launch},
    java_values::{Handle, MOST_CHILDREN, Scope, Shown, type_name},
    java_vm::{self, Depth, Frame, Vm},
    jdwp::{self, Connection, Error, Location, Reader},
    process::{self, Running, StreamEvent},
};

/// Quanto può metterci la JVM a partire e a collegarsi.
const CONNECTING: Duration = Duration::from_secs(60);
/// Quanto può metterci un programma fermato a sparire.
const ENDING: Duration = Duration::from_secs(2);
/// Quanto può metterci la JVM a finire dopo aver chiuso il collegamento.
const LAST_WORDS: Duration = Duration::from_secs(10);
const MOST_THREADS: usize = 1000;

/// I gruppi dei thread di servizio del JDK, che ci sono sempre.
const HIDDEN_GROUPS: [&str; 2] = ["system", "InnocuousThreadGroup"];

enum Event {
    Request(Value),
    /// La sessione è finita.
    Left,
    Connected(Option<Connection>),
    Jvm(jdwp::Incoming),
    /// È finito il programma con questo numero.
    Finished {
        id: u64,
        code: Option<i32>,
    },
}

/// Ciò che serve a [`crate::dap::Client`].
pub struct Adapter {
    pub outgoing: mpsc::Sender<Value>,
    pub incoming: async_channel::Receiver<Incoming>,
    /// Finisce dopo aver chiuso il programma sotto esame.
    pub thread: JoinHandle<()>,
}

pub fn start() -> io::Result<Adapter> {
    let (outgoing, requests) = mpsc::channel::<Value>();
    let (sender, incoming) = async_channel::unbounded();
    let (events, received) = mpsc::channel();
    let closing = Arc::new(AtomicBool::new(false));
    let (forward, leaving) = (events.clone(), closing.clone());
    thread::Builder::new().spawn(move || {
        for request in requests {
            if request["command"] == "disconnect" {
                break;
            }
            if forward.send(Event::Request(request)).is_err() {
                return;
            }
        }
        // Prima di tutto: chi aspetta la JVM deve smettere.
        leaving.store(true, Ordering::Relaxed);
        forward.send(Event::Left).ok();
    })?;
    let thread = thread::Builder::new()
        .name("debug di Java".into())
        .spawn(move || {
            // Anche se qualcosa va storto, la sessione deve sapere che è finita.
            let _farewell = Farewell(sender.clone());
            Debugger::new(sender, events, closing).run(&received);
        })?;
    Ok(Adapter {
        outgoing,
        incoming,
        thread,
    })
}

struct Farewell(Sender<Incoming>);

impl Drop for Farewell {
    fn drop(&mut self) {
        self.0.try_send(Incoming::Closed(String::new())).ok();
    }
}

/// Una cartella che sparisce quando non serve più.
struct Temporary(PathBuf);

impl Temporary {
    fn new() -> io::Result<Self> {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let now = now.map_or(0, |now| now.as_nanos());
        let number = LAST.fetch_add(1, Ordering::Relaxed);
        let name = format!("fucina-java-{}-{number}-{now}", std::process::id());
        let path = env::temp_dir().join(name);
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            // Il codice che c'è dentro si esegue: nessun altro deve poterlo cambiare.
            builder.mode(0o700);
        }
        // Se c'è già è un errore: qualcuno potrebbe averla preparata.
        builder.create(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

struct Source {
    /// Il nome che le classi ricordano.
    name: String,
    package: String,
    /// La richiesta di sapere quando si caricano le sue classi.
    request: Option<i32>,
    /// Si sono già cercate quelle caricate prima della richiesta.
    listed: bool,
    /// Quelle caricate.
    classes: Vec<(u8, u64)>,
    points: Vec<Point>,
}

struct Point {
    id: i64,
    line: i64,
    text: String,
    condition: Option<Expression>,
    /// Perché la condizione non si può usare.
    error: Option<String>,
    /// Le richieste fatte alla JVM, e dove.
    requests: Vec<(Location, i32)>,
    /// Le classi in cui si è già cercata la riga.
    searched: Vec<u64>,
}

impl Point {
    fn describe(&self, loaded: bool) -> Value {
        let mut found = json!({
            "id": self.id,
            "line": self.line,
            "verified": !self.requests.is_empty(),
        });
        if self.requests.is_empty() {
            let reason = match &self.error {
                Some(error) => error.clone(),
                None if loaded => "nessuna istruzione in questa riga".into(),
                None => "la sua classe non è ancora caricata".into(),
            };
            found["message"] = reason.into();
            // Gli altri possono ancora essere accettati, quando si carica un'altra classe.
            let state = if self.error.is_some() {
                "failed"
            } else {
                "pending"
            };
            found["reason"] = state.into();
        }
        found
    }
}

struct Stop {
    reason: &'static str,
    thread: u64,
    /// Tipo e messaggio di un'eccezione.
    text: Option<(String, String)>,
}

struct Debugger {
    sender: Sender<Incoming>,
    events: mpsc::Sender<Event>,
    closing: Arc<AtomicBool>,
    last_seq: i64,
    launch: Option<Launch>,
    /// La richiesta `launch`, a cui si risponde quando la JVM è pronta.
    launching: Option<Value>,
    /// Il compilatore, poi il programma.
    running: Option<(u64, Running)>,
    last_program: u64,
    building: bool,
    temporary: Option<Temporary>,
    vm: Option<Vm>,
    /// La JVM è ferma all'inizio finché la sessione non ha mandato i breakpoint.
    started: bool,
    configured: bool,
    /// Se fermarsi alle eccezioni che nessuno gestisce, e la richiesta fatta alla JVM.
    uncaught: bool,
    exceptions: Option<i32>,
    /// Quante volte la JVM è stata sospesa, e va quindi fatta ripartire.
    suspended: usize,
    /// La JVM ha chiuso il collegamento, ma il programma non è ancora finito.
    ended: Option<Instant>,
    sources: BTreeMap<PathBuf, Source>,
    last_point: i64,
    step: Option<i32>,
    stopped: bool,
    /// Il thread per cui ci si è fermati.
    current: Option<u64>,
    /// I numeri dei thread per la sessione, che partono da 1.
    threads: Vec<u64>,
    numbers: HashMap<u64, usize>,
    hidden: HashMap<u64, bool>,
    // Valgono fino alla ripresa. I numeri per la sessione partono da 1.
    frames: Vec<Frame>,
    /// Con l'espressione che li indica, se c'è.
    handles: Vec<(Handle, Option<String>)>,
    files: HashMap<u64, Option<PathBuf>>,
}

impl Debugger {
    fn new(
        sender: Sender<Incoming>,
        events: mpsc::Sender<Event>,
        closing: Arc<AtomicBool>,
    ) -> Self {
        Self {
            sender,
            events,
            closing,
            last_seq: 0,
            launch: None,
            launching: None,
            running: None,
            last_program: 0,
            building: false,
            temporary: None,
            vm: None,
            started: false,
            configured: false,
            uncaught: false,
            exceptions: None,
            suspended: 0,
            ended: None,
            sources: BTreeMap::new(),
            last_point: 0,
            step: None,
            stopped: false,
            current: None,
            threads: Vec::new(),
            numbers: HashMap::new(),
            hidden: HashMap::new(),
            frames: Vec::new(),
            handles: Vec::new(),
            files: HashMap::new(),
        }
    }

    fn run(mut self, events: &mpsc::Receiver<Event>) {
        loop {
            let event = match self.ended {
                None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(ended) => events.recv_timeout(LAST_WORDS.saturating_sub(ended.elapsed())),
            };
            let going = match event {
                Ok(Event::Left) | Err(RecvTimeoutError::Disconnected) => false,
                Ok(Event::Request(request)) => {
                    self.request(request);
                    true
                }
                Ok(Event::Connected(connection)) => self.connected(connection),
                Ok(Event::Jvm(jdwp::Incoming::Command { set, command, data })) => {
                    // L'unico comando che la JVM manda: un gruppo di eventi.
                    match (set, command) {
                        (64, 100) => self.composite(data).unwrap_or_else(|error| {
                            if error != Error::Closed {
                                self.write(&format!("Un evento della JVM si è perso: {error}\n"));
                            }
                            true
                        }),
                        _ => true,
                    }
                }
                Ok(Event::Jvm(jdwp::Incoming::Closed)) => {
                    self.vm = None;
                    self.ended = Some(Instant::now());
                    true
                }
                Ok(Event::Finished { id, code }) => {
                    let current = self.running.as_ref().is_some_and(|(last, _)| *last == id);
                    !current || self.finished(code)
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.fail("La JVM ha chiuso il debug senza finire: Fucina la ferma".into())
                }
            };
            if !going {
                break;
            }
        }
        self.closing.store(true, Ordering::Relaxed);
        // Prima il collegamento: la JVM non deve aspettare il debugger per finire.
        self.vm = None;
        if let Some((_, running)) = self.running.take() {
            running.stop(true);
            let start = Instant::now();
            while !running.finished() && start.elapsed() < ENDING {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    // --- Messaggi ---

    fn send(&mut self, mut message: Value) {
        self.last_seq += 1;
        message["seq"] = self.last_seq.into();
        self.sender.try_send(Incoming::Message(message)).ok();
    }

    fn event(&mut self, name: &str, body: Value) {
        self.send(json!({"type": "event", "event": name, "body": body}));
    }

    fn write(&mut self, text: &str) {
        self.event("output", output(text));
    }

    fn answer(&mut self, request: &Value, result: Result<Value, String>) {
        let mut message = json!({
            "type": "response",
            "request_seq": request["seq"],
            "command": request["command"],
            "success": result.is_ok(),
        });
        match result {
            Ok(body) => message["body"] = body,
            Err(error) => message["message"] = error.into(),
        }
        self.send(message);
    }

    fn request(&mut self, request: Value) {
        let arguments = &request["arguments"];
        let result = match request["command"].as_str().unwrap_or_default() {
            "initialize" => Ok(json!({
                "supportsConfigurationDoneRequest": true,
                "supportsConditionalBreakpoints": true,
                "supportsSetVariable": true,
                "supportsSetExpression": true,
                "exceptionBreakpointFilters": [{
                    "filter": "uncaught",
                    "label": "Eccezioni non gestite",
                    "default": true,
                }],
            })),
            "launch" => match self.launch(arguments) {
                Ok(()) => {
                    // La risposta arriva quando la JVM è pronta, o se non parte.
                    self.launching = Some(request);
                    return;
                }
                Err(error) => Err(error),
            },
            "setBreakpoints" => self.set_breakpoints(arguments),
            "setExceptionBreakpoints" => {
                let filters = arguments["filters"].as_array();
                self.uncaught = filters.is_some_and(|all| all.contains(&"uncaught".into()));
                let followed = self.follow_exceptions();
                followed.map(|()| Value::Null).map_err(String::from)
            }
            "configurationDone" => {
                self.configured = true;
                match self.started {
                    true => (self.resume_all())
                        .map(|()| Value::Null)
                        .map_err(String::from),
                    false => Ok(Value::Null),
                }
            }
            "threads" => self.list_threads(),
            "stackTrace" => self.stack(arguments),
            "scopes" => self.scopes(arguments),
            "variables" => self.variables(arguments),
            "setVariable" => self.set_variable(arguments),
            "setExpression" => self.set_expression(arguments),
            "evaluate" => self.evaluate(arguments),
            "continue" => (self.stopped_thread(arguments))
                .and_then(|_| Ok(self.resume_all()?))
                .map(|()| json!({"allThreadsContinued": true})),
            "next" => self.step(arguments, Depth::Over),
            "stepIn" => self.step(arguments, Depth::Into),
            "stepOut" => self.step(arguments, Depth::Out),
            "pause" => return self.pause(request),
            other => Err(format!("{other}: non previsto per Java")),
        };
        let ready = request["command"] == "initialize";
        self.answer(&request, result);
        if ready {
            self.event("initialized", Value::Null);
        }
    }

    fn with_vm<T>(&mut self, ask: impl FnOnce(&mut Vm) -> Result<T, Error>) -> Result<T, String> {
        let vm = self.vm.as_mut().ok_or("il programma non è in esecuzione")?;
        Ok(ask(vm)?)
    }

    // --- Avvio ---

    fn launch(&mut self, arguments: &Value) -> Result<(), String> {
        if self.launch.is_some() {
            return Err("il programma è già avviato".into());
        }
        let launch: Launch = serde_json::from_value(arguments.clone())
            .map_err(|error| format!("configurazione non valida: {error}"))?;
        let temporary = Temporary::new()
            .map_err(|error| format!("la cartella temporanea non si può creare: {error}"))?;
        let build = launch
            .build(&temporary.0)
            .map_err(|error| error.to_string())?;
        match &launch.build {
            Some(Build::Maven { .. }) => self.write("Maven compila il progetto…\n"),
            Some(Build::Gradle { .. }) => self.write("Gradle compila il progetto…\n"),
            _ => {}
        }
        self.launch = Some(launch);
        self.temporary = Some(temporary);
        match build {
            Some(build) => {
                self.building = true;
                self.spawn(&build)
            }
            None => self.start_program(),
        }
    }

    /// L'output va alla sessione da un altro thread: quando questo aspetta la JVM non si ferma.
    fn spawn(&mut self, process: &Process) -> Result<(), String> {
        let (running, output_events) = process::stream(process)
            .map_err(|error| format!("{} non si avvia: {error}", process.program))?;
        self.last_program += 1;
        let id = self.last_program;
        self.running = Some((id, running));
        let (sender, events) = (self.sender.clone(), self.events.clone());
        let closing = self.closing.clone();
        thread::spawn(move || {
            while let Ok(event) = output_events.recv_blocking() {
                match event {
                    StreamEvent::Text(text) => {
                        // Un programma che scrive senza sosta aspetta l'interfaccia.
                        while sender.len() > BACKLOG
                            && !sender.is_closed()
                            && !closing.load(Ordering::Relaxed)
                        {
                            thread::sleep(Duration::from_millis(5));
                        }
                        let message = json!({
                            "type": "event",
                            "event": "output",
                            "body": output(&text),
                        });
                        sender.try_send(Incoming::Message(message)).ok();
                    }
                    StreamEvent::Finished { code, .. } => {
                        events.send(Event::Finished { id, code }).ok();
                    }
                }
            }
        });
        Ok(())
    }

    fn start_program(&mut self) -> Result<(), String> {
        self.building = false;
        let (Some(launch), Some(temporary)) = (&self.launch, &self.temporary) else {
            return Err("manca la configurazione".into());
        };
        let cannot = |error: io::Error| format!("il debugger non può ascoltare: {error}");
        let listener = TcpListener::bind("127.0.0.1:0").map_err(cannot)?;
        let port = listener.local_addr().map_err(cannot)?.port();
        let command = launch.command(&temporary.0, port)?;
        self.spawn(&command)?;
        let (events, closing) = (self.events.clone(), self.closing.clone());
        thread::spawn(move || {
            let connection = jdwp::accept(&listener, &closing, CONNECTING).and_then(|stream| {
                let events = events.clone();
                let deliver = move |incoming| {
                    events.send(Event::Jvm(incoming)).ok();
                };
                Connection::new(stream, closing, deliver).ok()
            });
            events.send(Event::Connected(connection)).ok();
        });
        Ok(())
    }

    fn fail(&mut self, error: String) -> bool {
        match self.launching.take() {
            Some(request) => self.answer(&request, Err(error)),
            None => {
                self.write(&format!("{error}\n"));
                self.event("terminated", Value::Null);
            }
        }
        false
    }

    /// Falso se non c'è altro da fare.
    fn finished(&mut self, code: Option<i32>) -> bool {
        self.running = None;
        if self.building {
            if code != Some(0) {
                return self.fail("la compilazione non è riuscita".into());
            }
            return match self.start_program() {
                Ok(()) => true,
                Err(error) => self.fail(error),
            };
        }
        if self.launching.is_some() {
            return self.fail("la JVM è finita prima di cominciare".into());
        }
        if let Some(code) = code {
            self.event("exited", json!({"exitCode": code}));
        }
        self.event("terminated", Value::Null);
        false
    }

    fn connected(&mut self, connection: Option<Connection>) -> bool {
        let Some(connection) = connection else {
            // Se è già finita lo dice la fine del programma.
            return self.running.is_none() || self.fail("la JVM non si collega".into());
        };
        match Vm::new(connection) {
            Ok(vm) => {
                self.vm = Some(vm);
                true
            }
            Err(error) => self.fail(format!("il debug di Java non è pronto: {error}")),
        }
    }

    /// La JVM è pronta e aspetta prima di eseguire qualsiasi cosa.
    fn prepare(&mut self, main: u64) -> Result<(), Error> {
        self.started = true;
        self.announce(main, "started");
        if let Some(vm) = &mut self.vm {
            vm.request_threads()?;
        }
        self.follow_exceptions()?;
        let paths: Vec<_> = self.sources.keys().cloned().collect();
        for path in paths {
            self.follow(&path)?;
        }
        if let Some(request) = self.launching.take() {
            self.answer(&request, Ok(Value::Null));
        }
        if self.configured {
            self.resume_all()?;
        }
        Ok(())
    }

    fn follow_exceptions(&mut self) -> Result<(), Error> {
        let Some(vm) = self.vm.as_mut().filter(|_| self.started) else {
            return Ok(());
        };
        match self.exceptions {
            None if self.uncaught => self.exceptions = Some(vm.request_uncaught()?),
            Some(request) if !self.uncaught => {
                vm.clear(java_vm::EXCEPTION, request)?;
                self.exceptions = None;
            }
            _ => {}
        }
        Ok(())
    }

    // --- Breakpoint ---

    fn set_breakpoints(&mut self, arguments: &Value) -> Result<Value, String> {
        let path = arguments["source"]["path"].as_str();
        let path = PathBuf::from(path.ok_or("manca il file")?);
        let wanted = arguments["breakpoints"].as_array().cloned();
        let source = self.sources.entry(path.clone()).or_insert_with(|| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let text = fs::read(&path).unwrap_or_default();
            Source {
                name: name.into_owned(),
                package: java_launch::outline(&String::from_utf8_lossy(&text)).package,
                request: None,
                listed: false,
                classes: Vec::new(),
                points: Vec::new(),
            }
        });
        // Quelli che restano uguali non si toccano: intanto il programma potrebbe passarci.
        let mut old = std::mem::take(&mut source.points);
        for wanted in wanted.iter().flatten() {
            let line = wanted["line"].as_i64().unwrap_or(0);
            let text = wanted["condition"].as_str().unwrap_or_default().trim();
            let same = old.iter();
            let same = same
                .clone()
                .position(|old| old.line == line && old.text == text);
            if let Some(same) = same {
                source.points.push(old.remove(same));
                continue;
            }
            let (condition, error) = match text {
                "" => (None, None),
                text => match java_eval::parse(text) {
                    Ok(condition) => (Some(condition), None),
                    Err(error) => (None, Some(error)),
                },
            };
            self.last_point += 1;
            source.points.push(Point {
                id: self.last_point,
                line,
                text: text.to_owned(),
                condition,
                error,
                requests: Vec::new(),
                searched: Vec::new(),
            });
        }
        let removed = old.into_iter().flat_map(|point| point.requests);
        for (_, request) in removed.collect::<Vec<_>>() {
            self.with_vm(|vm| vm.clear(java_vm::BREAKPOINT, request))
                .ok();
        }
        if self.started && self.vm.is_some() {
            self.follow(&path)?;
        }
        let source = &self.sources[&path];
        let loaded = !source.classes.is_empty();
        let points = source.points.iter().map(|point| point.describe(loaded));
        Ok(json!({"breakpoints": points.collect::<Vec<_>>()}))
    }

    /// Mette i breakpoint di un file nelle classi già caricate, e chiede di sapere delle altre.
    fn follow(&mut self, path: &Path) -> Result<(), Error> {
        let (Some(vm), Some(source)) = (&mut self.vm, self.sources.get_mut(path)) else {
            return Ok(());
        };
        if source.request.is_none() && !source.points.is_empty() {
            // Prima la richiesta: una classe caricata in questo momento non deve sfuggire.
            source.request = Some(vm.request_classes(&source.name, &source.package)?);
        }
        if source.request.is_some() && !source.listed {
            // Se non riesce si ritenta la prossima volta. Intanto può essersene aggiunta qualcuna.
            for class in vm.loaded()?.iter().filter(|class| class.prepared) {
                let known = (class.kind, class.id);
                if !source.classes.contains(&known)
                    && belongs(vm, source, class.id, &class.signature)?
                {
                    source.classes.push(known);
                }
            }
            source.listed = true;
        }
        for (kind, class) in source.classes.clone() {
            place(vm, source, kind, class)?;
        }
        Ok(())
    }

    fn class_prepared(&mut self, kind: u8, class: u64, signature: &str) -> Result<(), Error> {
        let Some(vm) = &mut self.vm else {
            return Ok(());
        };
        let mut verified = Vec::new();
        for source in self.sources.values_mut() {
            if source.classes.contains(&(kind, class)) || !belongs(vm, source, class, signature)? {
                continue;
            }
            let first = source.classes.is_empty();
            source.classes.push((kind, class));
            let changed = place(vm, source, kind, class)?;
            for point in &source.points {
                // Alla prima classe cambia anche il motivo di quelli rimasti fuori.
                if first || changed.contains(&point.id) {
                    verified.push(point.describe(true));
                }
            }
        }
        for breakpoint in verified {
            let body = json!({"reason": "changed", "breakpoint": breakpoint});
            self.event("breakpoint", body);
        }
        Ok(())
    }

    /// Se bisogna fermarsi al breakpoint con questa richiesta.
    fn is_hit(&mut self, request: i32, thread: u64) -> Result<bool, Error> {
        let points = self.sources.values().flat_map(|source| &source.points);
        let mut points = points.filter(|point| {
            let mut requests = point.requests.iter();
            requests.any(|(_, found)| *found == request)
        });
        // Potrebbe essere appena stato tolto.
        let Some(point) = points.next() else {
            return Ok(false);
        };
        let Some(condition) = point.condition.clone() else {
            return Ok(true);
        };
        let (id, line) = (point.id, point.line);
        let Some(vm) = &mut self.vm else {
            return Ok(false);
        };
        let frame = vm.frames(thread, 0, 1)?.first().copied();
        let mut scope = Scope { vm, frame };
        let value = java_eval::evaluate(&condition, &mut scope);
        match value.and_then(|value| java_eval::truth(value, &mut scope)) {
            Ok(hit) => Ok(hit),
            Err(error) => {
                // Accettato, ma la condizione no: lo dice la sessione, come per gli altri.
                let breakpoint = json!({
                    "id": id,
                    "line": line,
                    "verified": true,
                    "reason": "failed",
                    "message": error,
                });
                let body = json!({"reason": "changed", "breakpoint": breakpoint});
                self.event("breakpoint", body);
                Ok(true)
            }
        }
    }

    // --- Eventi della JVM ---

    /// Falso se il programma non può cominciare, e quindi non c'è altro da fare.
    fn composite(&mut self, data: Vec<u8>) -> Result<bool, Error> {
        let Some(vm) = &self.vm else {
            return Ok(true);
        };
        let mut data = vm.reader(data);
        let policy = data.u8()?;
        if policy == java_vm::EVERYBODY {
            self.suspended += 1;
        }
        let mut waiting = None;
        let mut stop = None;
        let mut start = None;
        let read = self.read_events(&mut data, &mut waiting, &mut stop, &mut start);
        if let Some(main) = start {
            // Resta ferma finché la sessione non è pronta.
            return match self.prepare(main) {
                Ok(()) => Ok(true),
                // La JVM è finita, o la sessione: lo dice un altro evento.
                Err(Error::Closed) => Err(Error::Closed),
                Err(error) => Ok(self.fail(format!("il debug di Java non è pronto: {error}"))),
            };
        }
        let read = read.map(|()| true);
        if let Some(stop) = stop {
            self.halt(stop);
            return read;
        }
        // Anche dopo un errore: il programma non deve restare fermo per sempre.
        let Some(vm) = &mut self.vm else {
            return read;
        };
        match (policy, waiting) {
            (java_vm::EVERYBODY, _) => {
                self.suspended = self.suspended.saturating_sub(1);
                vm.resume()?;
            }
            (java_vm::EVENT_THREAD, Some(thread)) => vm.resume_thread(thread)?,
            _ => {}
        }
        read
    }

    fn read_events(
        &mut self,
        data: &mut Reader,
        waiting: &mut Option<u64>,
        stop: &mut Option<Stop>,
        start: &mut Option<u64>,
    ) -> Result<(), Error> {
        for _ in 0..data.count()? {
            let kind = data.u8()?;
            let request = data.i32()?;
            if kind == java_vm::VM_DEATH {
                continue;
            }
            let thread = data.object()?;
            *waiting = Some(thread);
            match kind {
                java_vm::VM_START => *start = Some(thread),
                java_vm::THREAD_START => self.announce(thread, "started"),
                java_vm::THREAD_DEATH => self.announce(thread, "exited"),
                java_vm::BREAKPOINT => {
                    data.location()?;
                    if self.is_hit(request, thread)? {
                        *stop = Some(Stop {
                            reason: "breakpoint",
                            thread,
                            text: None,
                        });
                    }
                }
                java_vm::STEP => {
                    data.location()?;
                    // Insieme a un breakpoint, conta quello.
                    if self.step == Some(request) && stop.is_none() {
                        *stop = Some(Stop {
                            reason: "step",
                            thread,
                            text: None,
                        });
                    }
                }
                java_vm::EXCEPTION => {
                    data.location()?;
                    let exception = data.value()?;
                    data.location()?;
                    let text = match exception {
                        jdwp::Value::Object(object) => self.exception(thread, object).ok(),
                        _ => None,
                    };
                    *stop = Some(Stop {
                        reason: "exception",
                        thread,
                        text,
                    });
                }
                java_vm::CLASS_PREPARE => {
                    let (kind, class) = (data.u8()?, data.class()?);
                    let signature = data.string()?;
                    data.i32()?;
                    self.class_prepared(kind, class, &signature)?;
                }
                _ => return Err(Error::Malformed),
            }
        }
        Ok(())
    }

    /// Il tipo e il messaggio.
    fn exception(
        &mut self,
        thread: u64,
        exception: jdwp::Object,
    ) -> Result<(String, String), Error> {
        const NULL_POINTER: &str = "Ljava/lang/NullPointerException;";
        let vm = self.vm.as_mut().ok_or(Error::Closed)?;
        let class = vm.class_of(exception.id)?;
        let signature = vm.class(class)?.signature.clone();
        let kind = type_name(&signature);
        let shown = vm.show(jdwp::Value::Object(exception), "")?.text;
        if let Some((_, message)) = shown.split_once(": ") {
            return Ok((kind, message.to_owned()));
        }
        if signature == NULL_POINTER {
            // Dice cosa era `null`, ma lo calcola solo se glielo si chiede.
            let methods = vm.methods(class)?;
            let mut methods = methods.iter();
            let method = methods.find(|method| {
                (method.name.as_str(), method.signature.as_str())
                    == ("getMessage", "()Ljava/lang/String;")
            });
            if let Some(method) = method
                && let jdwp::Value::Object(text) =
                    vm.call(thread, exception.id, class, method.id)?
                && text.id != 0
            {
                return Ok((kind, vm.string(text.id)?));
            }
        }
        Ok((kind, String::new()))
    }

    // --- Fermata e ripresa ---

    fn halt(&mut self, stop: Stop) {
        self.forget();
        self.stopped = true;
        self.current = Some(stop.thread);
        let thread = self.number(stop.thread);
        let mut body = json!({
            "reason": stop.reason,
            "threadId": thread,
            "allThreadsStopped": true,
        });
        if let Some((kind, message)) = stop.text {
            body["text"] = kind.into();
            body["description"] = message.into();
        }
        self.event("stopped", body);
    }

    /// Ciò che valeva per la fermata precedente, compreso il passo in corso.
    fn forget(&mut self) {
        self.frames.clear();
        self.handles.clear();
        if let (Some(step), Some(vm)) = (self.step.take(), &mut self.vm) {
            // Se il thread è finito non c'è più.
            vm.clear(java_vm::STEP, step).ok();
        }
    }

    fn resume_all(&mut self) -> Result<(), Error> {
        self.frames.clear();
        self.handles.clear();
        self.stopped = false;
        while self.suspended > 0 {
            self.vm.as_mut().ok_or(Error::Closed)?.resume()?;
            self.suspended -= 1;
        }
        Ok(())
    }

    /// Il thread di una richiesta che vale solo a programma fermo.
    fn stopped_thread(&self, arguments: &Value) -> Result<u64, String> {
        if !self.stopped {
            return Err("il programma è in esecuzione".into());
        }
        let index = arguments["threadId"]
            .as_u64()
            .and_then(|id| id.checked_sub(1));
        let thread = index.and_then(|index| self.threads.get(index as usize));
        thread
            .copied()
            .ok_or_else(|| "il thread non c'è più".into())
    }

    fn step(&mut self, arguments: &Value, depth: Depth) -> Result<Value, String> {
        let thread = self.stopped_thread(arguments)?;
        self.step = Some(self.with_vm(|vm| vm.request_step(thread, depth))?);
        self.resume_all()?;
        Ok(json!({"allThreadsContinued": true}))
    }

    fn pause(&mut self, request: Value) {
        if self.stopped || !self.started {
            let error = "il programma non è in esecuzione".to_owned();
            return self.answer(&request, Err(error));
        }
        if let Err(error) = self.with_vm(Vm::suspend) {
            return self.answer(&request, Err(error));
        }
        self.suspended += 1;
        let index = request["arguments"]["threadId"].as_u64().unwrap_or(0);
        let index = usize::try_from(index).unwrap_or(0).checked_sub(1);
        let asked = index.and_then(|index| self.threads.get(index).copied());
        let thread = self.interesting(asked);
        self.answer(&request, Ok(Value::Null));
        self.halt(Stop {
            reason: "pause",
            thread,
            text: None,
        });
    }

    /// Un thread che esegue codice del progetto: quello chiesto, se si può.
    fn interesting(&mut self, asked: Option<u64>) -> u64 {
        let all = self.visible_threads().unwrap_or_default();
        let asked = asked.filter(|thread| all.contains(thread));
        let order: Vec<_> = asked.iter().chain(&all).copied().collect();
        for &thread in &order {
            if self.runs_known_code(thread).unwrap_or(false) {
                return thread;
            }
        }
        order.first().copied().unwrap_or(0)
    }

    fn runs_known_code(&mut self, thread: u64) -> Result<bool, Error> {
        const ENOUGH: usize = 50;
        let Some(vm) = &mut self.vm else {
            return Ok(false);
        };
        let count = vm.frame_count(thread)?.min(ENOUGH);
        for frame in vm.frames(thread, 0, count)? {
            if self.file(frame.location.class)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // --- Thread e stack ---

    /// Il numero di un thread per la sessione.
    fn number(&mut self, thread: u64) -> usize {
        *self.numbers.entry(thread).or_insert_with(|| {
            self.threads.push(thread);
            self.threads.len()
        })
    }

    fn announce(&mut self, thread: u64, reason: &str) {
        let number = self.number(thread);
        self.event("thread", json!({"reason": reason, "threadId": number}));
    }

    /// Senza quelli di servizio, a meno che non ci si sia fermati lì.
    fn visible_threads(&mut self) -> Result<Vec<u64>, Error> {
        let vm = self.vm.as_mut().ok_or(Error::Closed)?;
        let mut found = Vec::new();
        for thread in vm.threads()? {
            let hidden = match self.hidden.get(&thread) {
                Some(hidden) => *hidden,
                None => {
                    let group = vm.thread_group(thread).unwrap_or_default();
                    // Aspetta la fine degli altri, dopo il `main`.
                    let hidden = HIDDEN_GROUPS.contains(&group.as_str())
                        || vm
                            .thread_name(thread)
                            .is_ok_and(|name| name == "DestroyJavaVM");
                    self.hidden.insert(thread, hidden);
                    hidden
                }
            };
            if !hidden {
                found.push(thread);
            }
        }
        found.truncate(MOST_THREADS);
        // Un thread virtuale non compare nell'elenco.
        if let Some(current) = self.current.filter(|_| self.stopped)
            && !found.contains(&current)
        {
            found.push(current);
        }
        Ok(found)
    }

    fn list_threads(&mut self) -> Result<Value, String> {
        let mut found = Vec::new();
        for thread in self.visible_threads()? {
            // Intanto può essere finito.
            let Ok(name) = self.with_vm(|vm| vm.thread_name(thread)) else {
                continue;
            };
            found.push(json!({"id": self.number(thread), "name": name}));
        }
        Ok(json!({"threads": found}))
    }

    fn stack(&mut self, arguments: &Value) -> Result<Value, String> {
        let thread = self.stopped_thread(arguments)?;
        let number = |name: &str| arguments[name].as_u64().unwrap_or(0) as usize;
        let total = self.with_vm(|vm| vm.frame_count(thread))?;
        let start = number("startFrame").min(total);
        let count = match number("levels") {
            0 => total - start,
            levels => levels.min(total - start),
        };
        let mut found = Vec::new();
        for frame in self.with_vm(|vm| vm.frames(thread, start, count))? {
            self.frames.push(frame);
            let id = self.frames.len();
            found.push(self.frame(id, &frame.location)?);
        }
        Ok(json!({"stackFrames": found, "totalFrames": total}))
    }

    fn frame(&mut self, id: usize, location: &Location) -> Result<Value, Error> {
        let vm = self.vm.as_mut().ok_or(Error::Closed)?;
        let class = type_name(&vm.class(location.class)?.signature);
        let methods = vm.methods(location.class)?;
        let method = methods.iter().find(|method| method.id == location.method);
        let line = vm.line(location)?;
        let name = method.map_or("?", |method| &method.name);
        // Per esempio `lambda$main$0`.
        let lambda = name
            .strip_prefix("lambda$")
            .and_then(|name| name.rsplit_once('$'));
        let name = match (name, lambda) {
            (_, Some((method, _))) => format!("lambda in {class}.{method}"),
            ("<init>", _) => format!("new {class}"),
            ("<clinit>", _) => format!("static di {class}"),
            (name, _) => format!("{class}.{name}"),
        };
        let mut frame = json!({"id": id, "name": name, "line": line, "column": 0});
        if let Some(file) = self.file(location.class)? {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            frame["source"] = json!({"name": name, "path": file});
        }
        Ok(frame)
    }

    /// Il sorgente di una classe, se è nel progetto.
    fn file(&mut self, class: u64) -> Result<Option<PathBuf>, Error> {
        if let Some(file) = self.files.get(&class) {
            return Ok(file.clone());
        }
        let vm = self.vm.as_mut().ok_or(Error::Closed)?;
        let name = vm.source_name(class)?;
        let signature = vm.class(class)?.signature.clone();
        let package = package_of(&signature);
        // Il nome viene dalla classe: non deve portare altrove.
        let name = name.filter(|name| !name.contains(['/', '\\']) && name != "..");
        let sources = self.launch.iter().flat_map(|launch| &launch.sources);
        let file = name.and_then(|name| {
            // Un file con breakpoint può stare in una cartella che non si conosceva.
            let marked = self.sources.iter();
            let marked = marked.filter(|(_, source)| source.name == name);
            let marked = marked.filter(|(_, source)| source.package == package);
            let relative = Path::new(&package.replace('.', "/")).join(&name);
            let mut found = sources
                .map(|folder| folder.join(&relative))
                .chain(marked.map(|(path, _)| path.clone()));
            found.find(|file| file.is_file())
        });
        self.files.insert(class, file.clone());
        Ok(file)
    }

    // --- Variabili ---

    /// Il punto dello stack con questo numero.
    fn frame_with(&self, id: &Value) -> Result<Frame, String> {
        let index = id.as_u64().and_then(|id| id.checked_sub(1));
        let frame = index.and_then(|index| self.frames.get(index as usize));
        frame
            .copied()
            .ok_or_else(|| "il punto dello stack non è più valido".into())
    }

    fn handle(&mut self, handle: Handle, expression: Option<String>) -> usize {
        self.handles.push((handle, expression));
        self.handles.len()
    }

    fn handle_with(&self, id: &Value) -> Result<(Handle, Option<String>), String> {
        let index = id.as_u64().and_then(|id| id.checked_sub(1));
        let handle = index.and_then(|index| self.handles.get(index as usize));
        handle
            .cloned()
            .ok_or_else(|| "la variabile non è più valida".into())
    }

    /// L'ultimo punto dello stack di cui si sono chieste le variabili.
    fn last_frame(&self) -> Option<Frame> {
        let mut handles = self.handles.iter().rev();
        handles.find_map(|(handle, _)| match handle {
            Handle::Locals(frame) => Some(*frame),
            _ => None,
        })
    }

    fn scopes(&mut self, arguments: &Value) -> Result<Value, String> {
        let frame = self.frame_with(&arguments["frameId"])?;
        let class = frame.location.class;
        let mut scopes = vec![json!({
            "name": "Locali",
            "presentationHint": "locals",
            "variablesReference": self.handle(Handle::Locals(frame), None),
            "expensive": false,
        })];
        if self.with_vm(|vm| vm.has_statics(class))? {
            scopes.push(json!({
                "name": "Statici",
                "variablesReference": self.handle(Handle::Statics(class), None),
                "expensive": false,
            }));
        }
        Ok(json!({"scopes": scopes}))
    }

    /// `expression` indica questo valore nel punto scelto dello stack.
    fn describe(&mut self, shown: Shown, expression: Option<String>) -> Value {
        let mut found = json!({
            "value": shown.text,
            "type": shown.kind,
            "variablesReference": 0,
        });
        if let Some(inside) = shown.inside {
            found["variablesReference"] = self.handle(Handle::Object(inside), expression).into();
        }
        if shown.count > 0 {
            found["indexedVariables"] = shown.count.into();
        }
        found
    }

    fn variables(&mut self, arguments: &Value) -> Result<Value, String> {
        let (handle, owner) = self.handle_with(&arguments["variablesReference"])?;
        let number = |name: &str| arguments[name].as_u64().unwrap_or(0) as usize;
        let count = match number("count") {
            0 => MOST_CHILDREN,
            count => count,
        };
        let children = self.with_vm(|vm| vm.children(handle, number("start"), count))?;
        let is_collection = match handle {
            Handle::Object(object) => self.with_vm(|vm| vm.is_collection(object))?,
            _ => false,
        };
        let mut variables: Vec<Value> = Vec::new();
        for (name, shown) in children {
            // Un campo nascosto da un altro con lo stesso nome non si può indicare.
            let repeated = variables
                .iter()
                .any(|variable| variable["name"] == name.as_str());
            let expression = match (handle, &owner) {
                _ if is_collection || repeated || !name.starts_with('[') && !is_plain(&name) => {
                    None
                }
                (Handle::Locals(_), _) => Some(name.clone()),
                (Handle::Statics(class), _) => match self.last_frame() {
                    Some(frame) => self.with_vm(|vm| vm.static_expression(&frame, class, &name))?,
                    None => None,
                },
                (_, Some(owner)) if name.starts_with('[') => Some(format!("{owner}{name}")),
                (_, Some(owner)) => Some(format!("{owner}.{name}")),
                (_, None) => None,
            };
            let mut found = self.describe(shown, expression.clone());
            if is_collection || repeated || name == "this" {
                found["presentationHint"] = json!({"attributes": ["readOnly"]});
            }
            if let Some(expression) = expression {
                found["evaluateName"] = expression.into();
            }
            found["name"] = name.into();
            variables.push(found);
        }
        Ok(json!({ "variables": variables }))
    }

    fn set_variable(&mut self, arguments: &Value) -> Result<Value, String> {
        let (handle, owner) = self.handle_with(&arguments["variablesReference"])?;
        let text = |name: &str| arguments[name].as_str().unwrap_or_default();
        // Un campo non dice da quale punto dello stack lo si guarda: vale l'ultimo aperto.
        let frame = match handle {
            Handle::Locals(frame) => Some(frame),
            _ => self.last_frame(),
        };
        let vm = self.vm.as_mut().ok_or("il programma non è in esecuzione")?;
        let shown = vm.set(handle, text("name"), text("value"), frame)?;
        let expression = owner.map(|owner| match text("name").starts_with('[') {
            true => owner + text("name"),
            false => format!("{owner}.{}", text("name")),
        });
        Ok(self.describe(shown, expression))
    }

    fn set_expression(&mut self, arguments: &Value) -> Result<Value, String> {
        let frame = Some(self.frame_with(&arguments["frameId"])?);
        let text = |name: &str| arguments[name].as_str().unwrap_or_default();
        let vm = self.vm.as_mut().ok_or("il programma non è in esecuzione")?;
        let shown = Scope { vm, frame }.assign(text("expression"), text("value"))?;
        Ok(self.describe(shown, Some(text("expression").to_owned())))
    }

    fn evaluate(&mut self, arguments: &Value) -> Result<Value, String> {
        if !self.stopped {
            return Err("il programma è in esecuzione".into());
        }
        let frame = match arguments["frameId"].is_null() {
            true => None,
            false => Some(self.frame_with(&arguments["frameId"])?),
        };
        let vm = self.vm.as_mut().ok_or("il programma non è in esecuzione")?;
        let text = arguments["expression"].as_str().unwrap_or_default();
        let shown = Scope { vm, frame }.evaluate(text)?;
        // Le parentesi servono solo se non è già una variabile, un campo o un elemento.
        let expression = match java_eval::parse(text)? {
            Expression::Path(_) | Expression::Field(..) | Expression::Index(..) => text.to_owned(),
            _ => format!("({text})"),
        };
        let mut found = self.describe(shown, Some(expression));
        found["result"] = found["value"].take();
        Ok(found)
    }
}

/// Se un nome si può scrivere in un'espressione.
fn is_plain(name: &str) -> bool {
    name.chars()
        .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '$'))
}

fn output(text: &str) -> Value {
    json!({"category": "stdout", "output": text})
}

/// Da `Lit/prova/Main;` a `it.prova`.
fn package_of(signature: &str) -> String {
    let name = signature.strip_prefix('L').unwrap_or(signature);
    // Nel nome delle classi nascoste c'è un'altra barra, dopo.
    let name = name.split(['$', ';']).next().unwrap_or_default();
    let package = name.rsplit_once('/').map(|(package, _)| package);
    package.unwrap_or_default().replace('/', ".")
}

/// Se una classe viene da questo file: conta anche il package, perché il nome si ripete.
fn belongs(vm: &mut Vm, source: &Source, class: u64, signature: &str) -> Result<bool, Error> {
    if signature.starts_with('[') || package_of(signature) != source.package {
        return Ok(false);
    }
    let name = match vm.source_name(class) {
        // Intanto può essere stata scaricata.
        Err(Error::Refused(_)) => None,
        name => name?,
    };
    Ok(name.as_deref() == Some(&source.name))
}

/// Mette in una classe i breakpoint che le appartengono e che non ci sono già, e dà il numero di
/// quelli messi. Dopo un errore si può ripetere.
fn place(vm: &mut Vm, source: &mut Source, kind: u8, class: u64) -> Result<Vec<i64>, Error> {
    let mut placed = Vec::new();
    for point in &mut source.points {
        if point.error.is_some() || point.searched.contains(&class) {
            continue;
        }
        let line = i32::try_from(point.line).unwrap_or(0);
        let locations = match vm.places(kind, class, line) {
            // La classe può essere stata scaricata.
            Err(Error::Refused(_)) => return Ok(placed),
            locations => locations?,
        };
        for location in locations {
            if (point.requests.iter()).any(|(known, _)| *known == location) {
                continue;
            }
            let request = vm.request_breakpoint(&location)?;
            point.requests.push((location, request));
            placed.push(point.id);
        }
        point.searched.push(class);
    }
    Ok(placed)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::jdwp::fake;

    /// Cosa fa la JVM finta: quante volte rifiutare un comando, e ciò che le si è chiesto.
    #[derive(Default)]
    struct Jvm {
        refuse: HashMap<(u8, u8), usize>,
        asked: Vec<(u8, u8)>,
        /// Le classi caricate, tutte da `Main.java`. Ognuna ha un metodo con la riga 3.
        classes: Vec<u64>,
    }

    impl Jvm {
        fn answer(&mut self, set: u8, command: u8, data: &[u8]) -> fake::Answer {
            use fake::{id, number, text};
            self.asked.push((set, command));
            if let Some(left) = self
                .refuse
                .get_mut(&(set, command))
                .filter(|left| **left > 0)
            {
                *left -= 1;
                return Err(99);
            }
            let class = |data: &[u8]| u64::from_be_bytes(data[..8].try_into().unwrap());
            Ok(match (set, command) {
                (1, 3) => {
                    let mut found = number(self.classes.len() as i32);
                    for &class in &self.classes {
                        found.extend([vec![1], id(class), text("LMain;"), number(7)].concat());
                    }
                    found
                }
                // Il sorgente, i metodi e le righe.
                (2, 7) => text("Main.java"),
                (2, 5) => [
                    number(1),
                    id(class(data)),
                    text("m"),
                    text("()V"),
                    number(0),
                ]
                .concat(),
                (6, 1) => [id(0), id(9), number(1), id(0), number(3)].concat(),
                (15, 1) => number(self.asked.len() as i32),
                (1, 9) | (15, 2) => Vec::new(),
                _ => return fake::greet(set, command),
            })
        }

        fn count(&self, command: (u8, u8)) -> usize {
            self.asked.iter().filter(|asked| **asked == command).count()
        }
    }

    /// L'adapter con una JVM finta al posto di quella vera, e con un programma che non finisce.
    fn debugger(jvm: Jvm) -> (Debugger, Arc<Mutex<Jvm>>, async_channel::Receiver<Incoming>) {
        let jvm = Arc::new(Mutex::new(jvm));
        let (sender, incoming) = async_channel::unbounded();
        let (events, _) = mpsc::channel();
        let mut debugger = Debugger::new(sender, events, Arc::new(AtomicBool::new(false)));
        let answering = jvm.clone();
        let connection = fake::connection(move |set, command, data| {
            answering.lock().unwrap().answer(set, command, data)
        });
        debugger.vm = Some(Vm::new(connection).unwrap());
        debugger.launching = Some(json!({"seq": 1, "command": "launch"}));
        debugger.configured = true;
        (debugger, jvm, incoming)
    }

    fn breakpoint(line: i64) -> Value {
        json!({"source": {"path": "/p/Main.java"}, "breakpoints": [{"line": line}]})
    }

    /// Il gruppo di eventi con cui la JVM dice di essere pronta, e ferma.
    fn started() -> jdwp::Incoming {
        let parts = [
            vec![java_vm::EVERYBODY],
            fake::number(1),
            vec![java_vm::VM_START],
            fake::number(0),
            fake::id(1),
        ];
        jdwp::Incoming::Command {
            set: 64,
            command: 100,
            data: parts.concat(),
        }
    }

    fn messages(incoming: &async_channel::Receiver<Incoming>) -> Vec<Value> {
        let all = std::iter::from_fn(|| incoming.try_recv().ok());
        let all = all.filter_map(|incoming| match incoming {
            Incoming::Message(message) => Some(message),
            Incoming::Closed(_) => None,
        });
        all.collect()
    }

    #[test]
    fn a_jvm_that_cannot_be_prepared_is_not_left_suspended() {
        // I thread, le classi, l'elenco di quelle caricate, la ripresa.
        for refused in [(15, 1), (1, 3), (1, 9)] {
            let (mut debugger, jvm, incoming) = debugger(Jvm {
                refuse: [(refused, 1)].into(),
                ..Jvm::default()
            });
            debugger.set_breakpoints(&breakpoint(3)).unwrap();
            let (events, received) = mpsc::channel();
            events.send(Event::Jvm(started())).unwrap();
            // Deve finire da sé, chiudendo il collegamento e il programma: non perché glielo si
            // chiede.
            events.send(Event::Left).unwrap();
            debugger.run(&received);
            assert!(received.try_recv().is_ok(), "restava in attesa");
            let messages = messages(&incoming);
            if refused == (1, 9) {
                // Già avviato per la sessione: gli si dice che è finito, e perché.
                let text = &messages[messages.len() - 2]["body"]["output"];
                assert!(text.as_str().unwrap().contains("non è pronto"), "{text}");
                assert_eq!(messages.last().unwrap()["event"], "terminated");
            } else {
                let last = messages.last().unwrap();
                assert_eq!(last["command"], "launch");
                assert_eq!(last["success"], false);
                let error = last["message"].as_str().unwrap();
                assert!(error.contains("errore 99"), "{error}");
                assert_eq!(jvm.lock().unwrap().count((1, 9)), 0);
            }
        }
    }

    #[test]
    fn a_ready_jvm_answers_and_resumes() {
        let (mut debugger, jvm, incoming) = debugger(Jvm::default());
        let jdwp::Incoming::Command { data, .. } = started() else {
            unreachable!();
        };
        assert_eq!(debugger.composite(data), Ok(true));
        assert_eq!(debugger.suspended, 0);
        assert_eq!(jvm.lock().unwrap().count((1, 9)), 1);
        let messages = messages(&incoming);
        assert_eq!(messages.last().unwrap()["success"], true);
    }

    #[test]
    fn loaded_classes_are_looked_for_again_after_an_error() {
        let (mut debugger, jvm, incoming) = debugger(Jvm {
            refuse: [((1, 3), 1)].into(),
            classes: vec![10, 11],
            ..Jvm::default()
        });
        debugger.started = true;
        assert!(debugger.set_breakpoints(&breakpoint(3)).is_err());
        // Intanto se ne carica una, che poi sarà anche nell'elenco.
        debugger.class_prepared(1, 11, "LMain;").unwrap();
        assert_eq!(messages(&incoming).last().unwrap()["event"], "breakpoint");

        let answer = debugger.set_breakpoints(&breakpoint(3)).unwrap();
        assert_eq!(answer["breakpoints"][0]["verified"], true);
        let path = Path::new("/p/Main.java");
        let classes = |debugger: &Debugger| debugger.sources[path].classes.clone();
        assert_eq!(classes(&debugger), [(1, 11), (1, 10)]);
        let places = |debugger: &Debugger| {
            let requests = debugger.sources[path].points[0].requests.iter();
            requests.map(|(place, _)| place.class).collect::<Vec<_>>()
        };
        // Anche in quella caricata prima, e una volta sola in ognuna.
        assert_eq!(places(&debugger), [11, 10]);
        // Due breakpoint e una sola richiesta per le classi.
        assert_eq!(jvm.lock().unwrap().count((15, 1)), 3);
        assert_eq!(jvm.lock().unwrap().count((1, 3)), 2);

        // Ripetere non cambia nulla.
        debugger.set_breakpoints(&breakpoint(3)).unwrap();
        debugger.class_prepared(1, 10, "LMain;").unwrap();
        assert_eq!(classes(&debugger).len(), 2);
        assert_eq!(jvm.lock().unwrap().count((15, 1)), 3);
        assert_eq!(jvm.lock().unwrap().count((1, 3)), 2);
    }

    #[test]
    fn a_breakpoint_refused_halfway_is_completed() {
        let (mut debugger, jvm, _incoming) = debugger(Jvm {
            classes: vec![10, 11],
            ..Jvm::default()
        });
        debugger.started = true;
        debugger.set_breakpoints(&breakpoint(4)).unwrap();
        // La riga 3 va in tutte e due le classi, ma la prima volta non ci riesce.
        jvm.lock().unwrap().refuse.insert((15, 1), 1);
        assert!(debugger.set_breakpoints(&breakpoint(3)).is_err());
        debugger.set_breakpoints(&breakpoint(3)).unwrap();
        let source = &debugger.sources[Path::new("/p/Main.java")];
        assert_eq!(source.points[0].requests.len(), 2);
    }
}
