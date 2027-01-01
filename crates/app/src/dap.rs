//! Dialogo con i debug adapter, i programmi che guidano un debugger per conto degli editor.
//!
//! Il protocollo è DAP, sui messaggi di [`crate::framed`]. Le risposte possono arrivare in
//! qualsiasi ordine: molti adapter rispondono a `launch` solo dopo `configurationDone`, che va
//! inviato quando arriva l'evento `initialized`. Chi aspetta una risposta deve quindi
//! continuare a leggere i messaggi.

use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender, WeakReceiver};
use developme_plugin_api::Process;
use serde_json::{Value, json};

pub use crate::framed::Incoming;
use crate::{
    debug_adapter::{Link, Start},
    debug_server::{self, FAREWELL, Place, Server, Socket},
    framed, java_debug,
    process::Running,
};

/// Gli adapter che si stanno chiudendo.
static LEAVING: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Aspetta che gli adapter lasciati cadere abbiano finito. Va chiamata quando l'editor si
/// chiude: dopo, nessuno fermerebbe quelli che non rispondono.
pub fn wait_closed() {
    let leaving = std::mem::take(&mut *LEAVING.lock().unwrap());
    for thread in leaving {
        thread.join().ok();
    }
}

pub type Answer = Result<Value, String>;

/// Ciò che l'adapter dice di sua iniziativa.
#[derive(Debug, PartialEq)]
pub enum Received {
    Event {
        name: String,
        body: Value,
    },
    /// Aspetta una risposta con [`Client::respond`].
    Request {
        seq: i64,
        command: String,
        arguments: Value,
    },
}

/// Un adapter in esecuzione. Lasciandolo cadere si chiude, con il programma sotto esame se lo ha
/// avviato lui: uno a cui ci si è collegati continua.
pub struct Client {
    outgoing: mpsc::Sender<Value>,
    /// Da chiudere con il client, se qualcuno lo tiene ancora.
    incoming: WeakReceiver<Incoming>,
    waiting: HashMap<i64, Sender<Answer>>,
    last_seq: i64,
    engine: Engine,
    /// Come comincia la sessione.
    pub start: Start,
    /// L'utente vuole il programma nel terminale: l'adapter può chiederlo.
    pub terminal: bool,
    /// Nei test, le connessioni che [`Client::join`] apre.
    #[cfg(test)]
    pub spare: Vec<(Client, Receiver<Incoming>)>,
}

/// Chi c'è dall'altra parte, da chiudere con il client.
enum Engine {
    /// Nei test.
    #[cfg(test)]
    None,
    Program(Running),
    /// Il server si ferma con l'ultimo dei suoi client.
    Server(Arc<Server>, Arc<AtomicBool>),
    /// Un programma altrui raggiunto in rete: si aspetta solo la fine del dialogo.
    Socket(Arc<AtomicBool>),
    /// L'adapter interno, che finisce con il dialogo.
    Java(JoinHandle<()>),
    /// Una connessione in più a un programma che chiude un altro client.
    Guest,
}

/// Messaggi che non servono all'utente né alla sessione, e che possono essere centinaia.
fn is_noise(message: &Value) -> bool {
    message["type"] == "event"
        && (matches!(
            message["event"].as_str(),
            Some("telemetry" | "loadedSource")
        ) || message["body"]["category"] == "telemetry")
}

impl Client {
    pub fn open(link: &Link) -> io::Result<(Self, Receiver<Incoming>)> {
        match link {
            Link::Program(process) => Self::start(process),
            Link::Server(process, profile) => {
                let (mut server, socket) = debug_server::start(process, is_noise)?;
                server.profile = profile.clone();
                Ok(Self::on_server(Arc::new(server), socket))
            }
            Link::Java => {
                let adapter = java_debug::start()?;
                let engine = Engine::Java(adapter.thread);
                Ok(Self::new(adapter.outgoing, adapter.incoming, engine))
            }
            Link::Socket(stream) => {
                let socket = debug_server::adopt(stream.try_clone()?, is_noise);
                let engine = Engine::Socket(socket.closed);
                Ok(Self::new(socket.outgoing, socket.incoming, engine))
            }
        }
    }

    pub fn start(process: &Process) -> io::Result<(Self, Receiver<Incoming>)> {
        let connection = framed::start(process, is_noise)?;
        let engine = Engine::Program(connection.running);
        Ok(Self::new(connection.outgoing, connection.incoming, engine))
    }

    fn on_server(server: Arc<Server>, socket: Socket) -> (Self, Receiver<Incoming>) {
        let engine = Engine::Server(server, socket.closed);
        Self::new(socket.outgoing, socket.incoming, engine)
    }

    /// Un'altra connessione, per un processo figlio che l'adapter chiede di seguire. Non
    /// aspetta che sia aperta.
    pub fn join(&mut self, configuration: &Value) -> Result<(Self, Receiver<Incoming>), String> {
        #[cfg(test)]
        if let Some(client) = self.spare.pop() {
            return Ok(client);
        }
        // debugpy dice dove collegarsi, js-debug sottintende lo stesso server.
        let place = &configuration["connect"];
        let port = place["port"].as_u64().and_then(|port| port.try_into().ok());
        if let Some(port) = port {
            let host = place["host"].as_str().unwrap_or("127.0.0.1");
            let host = host
                .parse()
                .map_err(|_| format!("indirizzo non valido: {host}"))?;
            let socket =
                debug_server::connect(Place::Network(SocketAddr::new(host, port)), is_noise);
            return Ok(Self::new(socket.outgoing, socket.incoming, Engine::Guest));
        }
        if let Engine::Server(server, _) = &self.engine
            && let Some(place) = server.place()
        {
            let socket = debug_server::connect(place.clone(), is_noise);
            return Ok(Self::on_server(server.clone(), socket));
        }
        Err("l'adapter non dice dove collegarsi".into())
    }

    fn new(
        outgoing: mpsc::Sender<Value>,
        incoming: Receiver<Incoming>,
        engine: Engine,
    ) -> (Self, Receiver<Incoming>) {
        let client = Self {
            outgoing,
            incoming: incoming.downgrade(),
            waiting: HashMap::new(),
            last_seq: 0,
            engine,
            start: Start::Launch,
            terminal: false,
            #[cfg(test)]
            spare: Vec::new(),
        };
        (client, incoming)
    }

    /// Senza programma: i messaggi inviati finiscono nel canale.
    #[cfg(test)]
    pub fn fake() -> (Self, mpsc::Receiver<Value>) {
        let (outgoing, sent) = mpsc::channel();
        let (_, incoming) = async_channel::bounded(1);
        (Self::new(outgoing, incoming, Engine::None).0, sent)
    }

    /// Un errore di invio non conta: la chiusura arriva come [`Incoming::Closed`].
    fn send(&mut self, kind: &str, mut message: Value) -> i64 {
        self.last_seq += 1;
        message["seq"] = self.last_seq.into();
        message["type"] = kind.into();
        self.outgoing.send(message).ok();
        self.last_seq
    }

    /// La prima richiesta. La risposta elenca ciò che l'adapter sa fare.
    pub fn initialize(&mut self, adapter: &str) -> Receiver<Answer> {
        let arguments = json!({
            "clientID": "fucina",
            "clientName": "Fucina",
            "adapterID": adapter,
            "pathFormat": "path",
            "linesStartAt1": true,
            "columnsStartAt1": true,
            "supportsVariableType": true,
            "supportsVariablePaging": true,
            "supportsRunInTerminalRequest": self.terminal,
            "supportsStartDebuggingRequest": true,
        });
        self.request("initialize", arguments)
    }

    /// La risposta arriva nel canale, che si chiude se il client cade.
    pub fn request(&mut self, command: &str, arguments: Value) -> Receiver<Answer> {
        let mut message = json!({"command": command});
        if !arguments.is_null() {
            message["arguments"] = arguments;
        }
        let (sender, answer) = async_channel::bounded(1);
        // Chi non aspetta più una risposta ha lasciato cadere il suo canale.
        self.waiting.retain(|_, sender| !sender.is_closed());
        let seq = self.send("request", message);
        self.waiting.insert(seq, sender);
        answer
    }

    /// Risponde a una richiesta dell'adapter.
    pub fn respond(&mut self, seq: i64, command: &str, result: Answer) {
        let mut message = json!({"request_seq": seq, "command": command});
        message["success"] = result.is_ok().into();
        match result {
            Ok(body) if body.is_null() => {}
            Ok(body) => message["body"] = body,
            Err(text) => message["message"] = text.into(),
        }
        self.send("response", message);
    }

    /// Consegna le risposte a chi le ha chieste e restituisce il resto.
    pub fn received(&mut self, mut message: Value) -> Option<Received> {
        let text = |value: &Value| value.as_str().map(str::to_owned);
        match message["type"].as_str()? {
            "response" => {
                let seq = message["request_seq"].as_i64()?;
                let sender = self.waiting.remove(&seq)?;
                let answer = match message["success"].as_bool() {
                    Some(true) => Ok(message["body"].take()),
                    _ => Err(problem(&message)),
                };
                sender.try_send(answer).ok();
                None
            }
            "event" => Some(Received::Event {
                name: text(&message["event"])?,
                body: message["body"].take(),
            }),
            "request" => Some(Received::Request {
                seq: message["seq"].as_i64()?,
                command: text(&message["command"])?,
                arguments: message["arguments"].take(),
            }),
            _ => None,
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Il programma sotto esame può non essere tra i figli dell'adapter: lo chiude lui.
        let attached = matches!(self.start, Start::Attach(_));
        self.send(
            "request",
            json!({"command": "disconnect", "arguments": {"terminateDebuggee": !attached}}),
        );
        // Da qui nessuno legge più. Chi consegna i messaggi può essere fermo sul canale pieno, e
        // chi li legge cade solo quando l'interfaccia torna libera: ma se la finestra si chiude,
        // l'interfaccia aspetta proprio l'adapter.
        if let Some(incoming) = self.incoming.upgrade() {
            incoming.close();
        }
        let engine = std::mem::replace(&mut self.engine, Engine::Guest);
        let leaving = match engine {
            Engine::Program(running) => thread::spawn(move || {
                wait(|| running.finished());
                if running.finished() {
                    return;
                }
                if attached {
                    // Ucciso di colpo, un debugger può portare con sé il programma o lasciarci
                    // dentro i breakpoint: piuttosto resta in esecuzione. Su Windows non c'è
                    // una richiesta gentile.
                    if cfg!(unix) {
                        running.stop(false);
                        wait(|| running.finished());
                    }
                    running.release();
                    return;
                }
                // Non ha dato ascolto: chiederglielo di nuovo non servirebbe.
                running.stop(true);
            }),
            Engine::Server(server, closed) => thread::spawn(move || {
                // Il server resta in ascolto: ha finito quando chiude la connessione.
                if server.place().is_some() {
                    wait(|| closed.load(Ordering::Relaxed) || server.running.finished());
                }
                if let Some(server) = Arc::into_inner(server) {
                    server.running.stop(true);
                }
            }),
            Engine::Socket(closed) => thread::spawn(move || {
                wait(|| closed.load(Ordering::Relaxed));
            }),
            Engine::Java(thread) => thread,
            _ => return,
        };
        let mut all = LEAVING.lock().unwrap();
        all.retain(|thread| !thread.is_finished());
        all.push(leaving);
    }
}

/// Aspetta, ma non oltre [`FAREWELL`].
fn wait(done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() && start.elapsed() < FAREWELL {
        thread::sleep(Duration::from_millis(30));
    }
}

/// Il motivo di un rifiuto. `message` è spesso solo un codice: il testo per le persone è
/// `format`, con le variabili tra graffe.
fn problem(message: &Value) -> String {
    let error = &message["body"]["error"];
    let Some(format) = error["format"].as_str().filter(|text| !text.is_empty()) else {
        let short = message["message"].as_str();
        return short.unwrap_or("errore").to_owned();
    };
    let mut text = String::new();
    let mut rest = format;
    while let Some((before, after)) = rest.split_once('{') {
        text.push_str(before);
        let known = after.split_once('}').and_then(|(name, after)| {
            let value = error["variables"][name].as_str()?;
            Some((value, after))
        });
        match known {
            Some((value, after)) => {
                text.push_str(value);
                rest = after;
            }
            None => {
                text.push('{');
                rest = after;
            }
        }
    }
    text += rest;
    // js-debug aggiunge lo stack di JavaScript, che qui non dice nulla di più.
    match text.split_once("\n    at ") {
        Some((error, _)) => error.to_owned(),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_reach_who_asked() {
        let (mut client, sent) = Client::fake();
        let first = client.request("launch", json!({"program": "x"}));
        let second = client.request("threads", Value::Null);
        let expected = json!({"seq": 1, "type": "request", "command": "launch",
            "arguments": {"program": "x"}});
        assert_eq!(sent.recv().unwrap(), expected);
        assert!(sent.recv().unwrap().get("arguments").is_none());

        // In ordine inverso, e una che nessuno ha chiesto.
        let answer = |seq: i64| {
            json!({"seq": 9, "type": "response", "request_seq": seq, "success": true,
                "command": "", "body": {"n": seq}})
        };
        for seq in [2, 7] {
            assert_eq!(client.received(answer(seq)), None);
        }
        assert_eq!(second.try_recv().unwrap(), Ok(json!({"n": 2})));
        assert!(first.try_recv().is_err());
        drop(client);
        assert!(first.is_closed());
        let last = sent.recv().unwrap();
        assert_eq!(last["command"], "disconnect");
        assert_eq!(last["arguments"]["terminateDebuggee"], true);
    }

    #[test]
    fn attached_programs_are_left_alone() {
        let (mut client, sent) = Client::fake();
        client.start = Start::Attach(Some(1));
        drop(client);
        let last = sent.recv().unwrap();
        assert_eq!(last["command"], "disconnect");
        assert_eq!(last["arguments"]["terminateDebuggee"], false);
    }

    #[test]
    fn refusals_are_readable() {
        let refused = |body: Value| {
            let (mut client, _sent) = Client::fake();
            let answer = client.request("launch", Value::Null);
            client.received(
                json!({"type": "response", "request_seq": 1, "success": false,
                "message": "codice", "body": body}),
            );
            answer.try_recv().unwrap().unwrap_err()
        };
        assert_eq!(refused(Value::Null), "codice");
        let variables = json!({"file": "{a}.py", "a": "no"});
        for (format, expected) in [
            ("{file} non c'è", "{a}.py non c'è"),
            ("{altro} {file}", "{altro} {a}.py"),
            ("aperta {", "aperta {"),
            ("", "codice"),
        ] {
            let error = json!({"error": {"id": 1, "format": format, "variables": variables}});
            assert_eq!(refused(error), expected);
        }
    }

    #[test]
    fn the_adapter_can_speak_first() {
        let (mut client, sent) = Client::fake();
        let event = json!({"seq": 1, "type": "event", "event": "stopped",
            "body": {"threadId": 1}});
        let expected = Received::Event {
            name: "stopped".into(),
            body: json!({"threadId": 1}),
        };
        assert_eq!(client.received(event), Some(expected));

        let request = json!({"seq": 5, "type": "request", "command": "runInTerminal"});
        let Some(Received::Request { seq, command, .. }) = client.received(request) else {
            panic!("non è una richiesta");
        };
        client.respond(seq, &command, Err("non disponibile".into()));
        let expected = json!({"seq": 1, "type": "response", "request_seq": 5,
            "command": "runInTerminal", "success": false, "message": "non disponibile"});
        assert_eq!(sent.recv().unwrap(), expected);
        for wrong in [Value::Null, json!({}), json!({"type": "event"})] {
            assert_eq!(client.received(wrong), None);
        }
    }

    /// Un adapter che scrive senza sosta aspetta chi legge, e lasciandolo cadere finisce comunque
    /// bene: chiede di uscire solo quando ha potuto scrivere tutto.
    #[cfg(unix)]
    #[test]
    fn a_full_channel_slows_the_adapter_but_not_its_end() {
        let folder = tempfile::tempdir().unwrap();
        // Ogni messaggio porta il suo numero: così si sa quanti ne sono usciti.
        let script = "i=0; while [ $i -lt 2000 ]; do \
            printf 'Content-Length: 1000\r\n\r\n{\"n\":%-994d}' $i; i=$((i+1)); \
            echo $i > scritti; done; head -c 1 > /dev/null; echo bene > fine";
        let (program, arguments) = crate::process::shell(script);
        let process = Process {
            program,
            arguments,
            directory: folder.path().to_owned(),
            ..Process::default()
        };
        let (client, incoming) = Client::start(&process).unwrap();
        let start = Instant::now();
        while incoming.len() < framed::BACKLOG {
            assert!(start.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(5));
        }
        thread::sleep(Duration::from_millis(300));
        assert_eq!(incoming.len(), framed::BACKLOG, "è limitato");
        let written = std::fs::read_to_string(folder.path().join("scritti")).unwrap();
        assert!(written.trim().parse::<usize>().unwrap() < 2000, "aspetta");
        // Chi legge riceve tutto in ordine.
        for n in 0..600 {
            let Ok(Incoming::Message(message)) = incoming.recv_blocking() else {
                panic!("chiuso");
            };
            assert_eq!(message["n"], n);
        }
        // Come alla chiusura della finestra: il canale è pieno e chi legge non è ancora caduto.
        let start = Instant::now();
        drop(client);
        let fine = folder.path().join("fine");
        while !fine.exists() {
            assert!(start.elapsed() < FAREWELL, "fermato invece di finire");
            thread::sleep(Duration::from_millis(5));
        }
        drop(incoming);
    }

    /// Con un adapter vero, fino a un breakpoint e poi lasciandolo cadere.
    #[cfg(unix)]
    #[test]
    #[ignore = "serve gdb 14 o successivo e un compilatore C"]
    fn a_real_debugger_stops_at_a_breakpoint() {
        use std::{fs, process::Command};

        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("prova.c");
        let program = folder.path().join("prova");
        let code = "#include <unistd.h>\nint main(void) {\n  int mio = 41;\n  mio++;\n  \
            sleep(60);\n  return mio;\n}\n";
        fs::write(&source, code).unwrap();
        let mut compiler = Command::new("cc");
        compiler
            .args(["-g", "-O0", "-o"])
            .arg(&program)
            .arg(&source);
        assert!(compiler.status().unwrap().success());

        let process = Process {
            program: "gdb".into(),
            arguments: ["-nx", "-q", "--interpreter=dap"].map(str::to_owned).into(),
            directory: folder.path().to_owned(),
            ..Process::default()
        };
        let (mut client, incoming) = Client::start(&process).unwrap();
        let mut events = Vec::new();
        /// Legge finché `done` non ha un risultato.
        fn pump<T>(
            client: &mut Client,
            incoming: &Receiver<Incoming>,
            events: &mut Vec<(String, Value)>,
            mut done: impl FnMut(&mut Vec<(String, Value)>) -> Option<T>,
        ) -> T {
            let start = Instant::now();
            loop {
                if let Some(result) = done(events) {
                    return result;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "{events:?}");
                match incoming.try_recv() {
                    Ok(Incoming::Message(message)) => {
                        if let Some(Received::Event { name, body }) = client.received(message) {
                            events.push((name, body));
                        }
                    }
                    Ok(Incoming::Closed(reason)) => panic!("chiuso: {reason}"),
                    Err(_) => thread::sleep(Duration::from_millis(10)),
                }
            }
        }
        let event = |wanted: &'static str| {
            move |events: &mut Vec<(String, Value)>| {
                let index = events.iter().position(|(name, _)| name == wanted)?;
                Some(events.remove(index).1)
            }
        };
        macro_rules! ask {
            ($command:expr, $arguments:expr) => {{
                let answer = client.request($command, $arguments);
                pump(&mut client, &incoming, &mut events, |_| {
                    answer.try_recv().ok()
                })
                .unwrap()
            }};
        }

        let answer = client.initialize("gdb");
        let known = pump(&mut client, &incoming, &mut events, |_| {
            answer.try_recv().ok()
        });
        assert_eq!(known.unwrap()["supportsConfigurationDoneRequest"], true);
        let launched = client.request("launch", json!({"program": program}));
        pump(&mut client, &incoming, &mut events, event("initialized"));
        ask!(
            "setBreakpoints",
            json!({"source": {"path": source}, "breakpoints": [{"line": 4}]})
        );
        ask!("configurationDone", Value::Null);
        pump(&mut client, &incoming, &mut events, |_| {
            launched.try_recv().ok()
        })
        .unwrap();
        let started = pump(&mut client, &incoming, &mut events, event("process"));
        let stopped = pump(&mut client, &incoming, &mut events, event("stopped"));
        assert_eq!(stopped["reason"], "breakpoint");

        let stack = ask!("stackTrace", json!({"threadId": stopped["threadId"]}));
        assert_eq!(stack["stackFrames"][0]["line"], 4);
        let frame = &stack["stackFrames"][0]["id"];
        let value = ask!("evaluate", json!({"expression": "mio", "frameId": frame}));
        assert_eq!(value["result"], "41");

        // Il programma sotto esame non deve sopravvivere al client.
        let id = started["systemProcessId"].as_i64().unwrap() as libc::pid_t;
        // SAFETY: il segnale 0 controlla solo se il processo esiste.
        let alive = || unsafe { libc::kill(id, 0) } == 0;
        assert!(alive());
        drop(client);
        drop(incoming);
        let start = Instant::now();
        while alive() {
            assert!(start.elapsed() < FAREWELL * 2, "ancora vivo");
            thread::sleep(Duration::from_millis(20));
        }
    }
}
