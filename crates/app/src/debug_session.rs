//! La sessione di debug: guida un adapter dall'avvio alla fine del programma e tiene ciò che
//! si vede quando è fermo.
//!
//! Le righe del protocollo partono da 1, quelle conservate qui da 0. Gli identificatori di
//! frame e variabili valgono solo fino alla ripresa: le risposte che arrivano dopo si scartano.
//!
//! Un adapter può chiedere di seguire altri processi, ognuno con una connessione propria, un
//! [`Peer`]. Per l'utente la sessione resta una: i breakpoint vanno a tutti, e stack, variabili
//! e comandi riguardano quello in primo piano, che è uno di quelli fermi.

mod conditions;
mod values;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::Duration,
};

use async_channel::Receiver;
use gpui::{AppContext, Context, Entity, EventEmitter, Subscription, Task};
use serde_json::{Value, json};

use values::Changed;

use crate::{
    attach,
    breakpoints::{Breakpoints, BreakpointsEdited, Spelling},
    dap::{self, Answer, Client, Incoming, Received},
    debug_adapter::{Found, Start},
    debug_terminal::{Console, Job, Program, Wanted},
    process::Cleaner,
    watches::Watches,
};

/// Una ricorsione infinita ne ha centinaia di migliaia.
const MOST_FRAMES: usize = 200;
/// Quanti thread mostrare: un server ne ha migliaia.
const MOST_THREADS: usize = 50;
/// Quante variabili mostrare sotto un'altra.
const MOST_CHILDREN: usize = 1000;
/// Oltre, un valore non si legge comunque.
const LONGEST_VALUE: usize = 1000;
/// Quanto aspettare l'ultimo output di un programma finito.
const LAST_OUTPUT: Duration = Duration::from_millis(300);
/// Quanti messaggi trattare prima di lasciar disegnare la finestra.
const BUSY: usize = 500;
/// Quanto aspettare la fine di un passo prima di mostrare un altro processo già fermo.
const STEP: Duration = Duration::from_millis(500);
/// L'inizio del nome con cui si parla a js-debug, che cambia con ciò che si esamina.
const JS_DEBUG: &str = "pwa-";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State {
    Idle,
    Starting,
    Running,
    Stopped,
}

pub enum DebugEvent {
    /// Comincia una sessione: ciò che ha scritto quella di prima non serve più.
    Started,
    Output(String),
    /// È cambiato il punto da mostrare, che ora è [`Debugger::location`].
    Moved,
    /// L'adapter ha rifiutato una richiesta.
    Refused(String),
    /// Con il motivo, se non è finita bene.
    Ended(Option<String>),
    /// Il programma va in un terminale: si risponde con [`Debugger::terminal_opened`].
    Terminal(Wanted),
}

type Then = Box<dyn FnOnce(&mut Debugger, Answer, &mut Context<Debugger>)>;

/// Il numero è unico solo dentro la sua connessione.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadId {
    peer: u32,
    number: i64,
}

impl std::fmt::Display for ThreadId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self.peer {
            0 => write!(formatter, "{}", self.number),
            peer => write!(formatter, "{peer}-{}", self.number),
        }
    }
}

pub struct Thread {
    pub id: ThreadId,
    pub name: String,
}

pub struct Frame {
    id: i64,
    pub name: String,
    /// Assente se il sorgente non c'è, come per le librerie di sistema.
    pub place: Option<(PathBuf, usize)>,
}

/// Una riga dell'albero delle variabili: uno scope, una variabile o un'espressione valutata.
pub struct Row {
    pub id: u64,
    pub depth: usize,
    pub name: String,
    pub value: String,
    pub kind: String,
    /// Serve a chiedere cosa contiene. Zero se non contiene nulla.
    reference: i64,
    /// Quanti elementi ha, se è un elenco.
    count: usize,
    pub open: bool,
    loading: bool,
    pub failed: bool,
    evaluated: bool,
    /// Un'espressione osservata.
    pub watched: bool,
    /// L'espressione che la indica, se l'adapter la dà.
    pub expression: Option<String>,
    read_only: bool,
}

impl Row {
    pub fn has_children(&self) -> bool {
        self.reference > 0
    }

    /// Viene dal campo Valuta.
    pub fn is_evaluated(&self) -> bool {
        self.evaluated
    }
}

#[derive(Default)]
struct Placed {
    /// Aumenta a ogni invio: conta solo l'ultima risposta.
    version: u64,
    found: Vec<PlacedBreakpoint>,
}

struct PlacedBreakpoint {
    id: Option<i64>,
    line: usize,
    /// Il motivo, che può essere vuoto, se l'adapter non lo ha accettato.
    rejected: Option<String>,
    condition: Option<String>,
    /// L'errore nel calcolare la condizione, scoperto mentre il programma girava.
    problem: Option<String>,
}

/// Una connessione all'adapter: la prima, numero 0, o quella di un processo figlio.
struct Peer {
    id: u32,
    /// Il nome del processo figlio.
    name: String,
    client: Client,
    /// L'adapter è pronto a ricevere i breakpoint.
    initialized: bool,
    launched: bool,
    configured: bool,
    /// Il suo processo è finito, ma si aspettano i figli.
    over: bool,
    /// Il thread e il motivo, se è fermo.
    halted: Option<(Option<i64>, String)>,
    /// Aumenta quando si ferma e quando riparte.
    stop: u64,
    /// I thread annunciati dall'adapter, anche mentre il programma gira.
    alive: Vec<i64>,
    placed: BTreeMap<PathBuf, Placed>,
    /// Il breakpoint di cui l'adapter sta spiegando un errore nella condizione.
    failing: Option<i64>,
    _reader: Task<()>,
}

pub struct Session {
    id: u64,
    /// Come si presenta l'editor all'adapter.
    adapter: String,
    peers: Vec<Peer>,
    last_peer: u32,
    /// Quello in primo piano.
    focus: u32,
    waiting: Vec<(Receiver<Answer>, Then)>,
    capabilities: Value,
    state: State,
    /// Aumenta quando il programma si ferma e quando riparte.
    stop: u64,
    pub reason: String,
    pub threads: Vec<Thread>,
    pub thread: Option<ThreadId>,
    pub frames: Vec<Frame>,
    /// Lo stack continua oltre [`MOST_FRAMES`].
    pub has_more_frames: bool,
    pub frame: Option<usize>,
    /// Aumenta quando si sceglie un frame.
    view: u64,
    pub rows: Vec<Row>,
    last_row: u64,
    /// I valori cambiati da quando il programma è fermo.
    changed: Vec<Changed>,
    /// I nomi, dalla radice, delle righe aperte dall'utente: restano aperte al passo dopo.
    open: BTreeSet<Vec<String>>,
    /// Si è già detto che l'adapter non accetta condizioni.
    warned: bool,
    /// Gli errori nelle condizioni di cui non si sa il breakpoint, già detti.
    unplaced: BTreeSet<String>,
    cleaner: Cleaner,
    /// L'output da mostrare alla fine dell'aggiornamento in corso.
    text: String,
    exit_code: Option<i64>,
    /// Il programma è finito e si aspetta il suo ultimo output.
    ending: bool,
    /// debugpy non è riuscito a entrare nel processo e sta per dire perché.
    rejected_attach: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Prima i figli: chiudendo il primo, l'adapter può finire senza ascoltare gli altri.
        while let Some(peer) = self.peers.pop() {
            drop(peer);
        }
    }
}

impl Session {
    /// I breakpoint che l'adapter non ha accettato o con una condizione sbagliata, e il motivo.
    #[cfg(test)]
    pub fn rejected(&self) -> impl Iterator<Item = (&std::path::Path, usize, &str)> {
        // Molti adapter li accettano solo quando il programma è caricato.
        let started = self.state != State::Starting;
        // Tutto ciò che ne dicono i processi.
        let mut found: BTreeMap<(&std::path::Path, usize), Vec<&PlacedBreakpoint>> =
            BTreeMap::new();
        for peer in self.peers.iter().filter(|peer| started && !peer.over) {
            for (path, placed) in &peer.placed {
                for placed in &placed.found {
                    found.entry((path, placed.line)).or_default().push(placed);
                }
            }
        }
        let rejected = found.into_iter();
        rejected.filter_map(|((path, line), all)| Some((path, line, conditions::verdict(&all)?)))
    }

    fn peer(&mut self, id: u32) -> Option<&mut Peer> {
        self.peers.iter_mut().find(|peer| peer.id == id)
    }

    /// I thread da mostrare, e quanti ne restano fuori. Quello scelto c'è sempre, e poi quelli per
    /// cui i processi si sono fermati.
    pub fn shown_threads(&self) -> (Vec<&Thread>, usize) {
        let halted: Vec<_> = (self.peers.iter())
            .filter_map(|peer| {
                let (number, _) = peer.halted.as_ref()?;
                Some(ThreadId {
                    peer: peer.id,
                    number: (*number)?,
                })
            })
            .collect();
        let mut shown: Vec<_> = (0..self.threads.len()).collect();
        shown.sort_by_key(|&index| {
            let id = self.threads[index].id;
            (self.thread != Some(id), !halted.contains(&id))
        });
        shown.truncate(MOST_THREADS);
        shown.sort_unstable();
        let missing = self.threads.len() - shown.len();
        let shown = shown.into_iter().map(|index| &self.threads[index]);
        (shown.collect(), missing)
    }

    /// Un processo fermo da mettere in primo piano.
    fn next_halted(&self) -> Option<u32> {
        let halted = self.peers.iter().find(|peer| peer.halted.is_some());
        halted.map(|peer| peer.id)
    }

    /// Dimentica tutto ciò che valeva per lo stop precedente.
    fn forget(&mut self) {
        self.stop += 1;
        self.threads.clear();
        self.frames.clear();
        self.has_more_frames = false;
        self.frame = None;
        self.rows.clear();
        self.changed.clear();
    }

    fn row(&mut self, depth: usize, name: &str, value: &str, body: &Value) -> Row {
        self.last_row += 1;
        let number = |name: &str| body[name].as_i64().unwrap_or(0);
        // Con nome si contano solo i campi, che non si possono chiedere a gruppi.
        let count = match number("namedVariables") {
            0 => number("indexedVariables"),
            _ => 0,
        };
        Row {
            id: self.last_row,
            depth,
            name: name.to_owned(),
            value: one_line(value),
            kind: one_line(body["type"].as_str().unwrap_or_default()),
            reference: number("variablesReference"),
            count: count.try_into().unwrap_or(0),
            open: false,
            loading: false,
            failed: false,
            evaluated: false,
            watched: false,
            expression: (body["evaluateName"].as_str())
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
            read_only: values::is_read_only(body),
        }
    }

    /// Una riga che non è una variabile, per spiegare.
    fn note(&mut self, depth: usize, text: &str, failed: bool) -> Row {
        Row {
            failed,
            ..self.row(depth, "", text, &Value::Null)
        }
    }

    fn position(&self, row: u64) -> Option<usize> {
        self.rows.iter().position(|found| found.id == row)
    }

    /// I nomi dalla radice fino a questa riga.
    fn path_of(&self, index: usize) -> Vec<String> {
        let mut depth = self.rows[index].depth + 1;
        let mut names = Vec::new();
        for row in self.rows[..=index].iter().rev() {
            if row.depth < depth {
                depth = row.depth;
                names.push(row.name.clone());
            }
        }
        names.reverse();
        names
    }
}

/// Esiste sempre, con al massimo una sessione per volta.
pub struct Debugger {
    breakpoints: Entity<Breakpoints>,
    watches: Entity<Watches>,
    /// Le espressioni osservate, quando non c'è un frame in cui calcolarle.
    resting: Vec<Row>,
    /// La ricerca dell'adapter, prima che ci sia una sessione.
    searching: Option<Task<()>>,
    /// Cosa si aspetta prima di cominciare, se si sa.
    waiting: Option<String>,
    session: Option<Session>,
    last_session: u64,
    _edited: Subscription,
    _watched: Subscription,
}

impl EventEmitter<DebugEvent> for Debugger {}

impl Debugger {
    pub fn new(breakpoints: Entity<Breakpoints>, cx: &mut Context<Self>) -> Self {
        // Chiudendo la finestra l'editor finisce subito dopo: nessuno fermerebbe più l'adapter.
        cx.on_release(|this, _| this.abandon()).detach();
        cx.on_app_quit(|this, _| {
            this.abandon();
            async {}
        })
        .detach();
        let edited = cx.subscribe(&breakpoints, |this, _, edited: &BreakpointsEdited, cx| {
            let peers = this.session.iter().flat_map(|session| &session.peers);
            let configured = peers.filter(|peer| peer.configured && !peer.over);
            let configured: Vec<_> = configured.map(|peer| peer.id).collect();
            for peer in configured {
                this.send_breakpoints(peer, edited.0.clone(), cx);
            }
        });
        let watches = cx.new(|_| Watches::default());
        let watched = cx.observe(&watches, |this, _, cx| this.watches_changed(cx));
        Self {
            breakpoints,
            watches,
            resting: Vec::new(),
            searching: None,
            waiting: None,
            session: None,
            last_session: 0,
            _edited: edited,
            _watched: watched,
        }
    }

    /// La connessione per il prossimo processo figlio.
    #[cfg(test)]
    pub fn spare(&mut self, connection: (Client, Receiver<Incoming>)) {
        let session = self.session.as_mut().unwrap();
        session.peers[0].client.spare.push(connection);
    }

    fn abandon(&mut self) {
        self.searching = None;
        self.session = None;
        dap::wait_closed();
    }

    pub fn state(&self) -> State {
        match &self.session {
            Some(session) => session.state,
            None if self.searching.is_some() => State::Starting,
            None => State::Idle,
        }
    }

    pub fn session(&self) -> Option<&Session> {
        self.session.as_ref()
    }

    /// Il file e la riga del frame scelto.
    pub fn location(&self) -> Option<&(PathBuf, usize)> {
        let session = self.session.as_ref()?;
        session.frames.get(session.frame?)?.place.as_ref()
    }

    // --- Avvio ---

    /// `find` cerca l'adapter: può metterci dei secondi, quindi lavora in background.
    pub fn start(
        &mut self,
        find: impl FnOnce() -> Result<Found, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.state() != State::Idle {
            return;
        }
        let found = cx.background_executor().spawn(async move { find() });
        self.begin(found, cx);
    }

    /// Come [`Self::start`]. Se la sessione si annulla prima, `found` cade.
    pub fn begin(&mut self, found: Task<Result<Found, String>>, cx: &mut Context<Self>) {
        if self.state() != State::Idle {
            return;
        }
        self.waiting = None;
        cx.emit(DebugEvent::Started);
        cx.notify();
        self.searching = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                let started = found.and_then(|found| {
                    let mut client = Client::open(&found.link)
                        .map_err(|error| format!("{} non si avvia: {error}", found.adapter))?;
                    client.0.start = found.start;
                    client.0.terminal = matches!(found.console, Console::Requested);
                    Ok((found, client))
                });
                match started {
                    Ok((found, (client, events))) => {
                        this.connect(found.adapter, found.launch, client, events, cx);
                        #[cfg(unix)]
                        if let Console::Tty(tty) = found.console {
                            this.want_terminal(0, None, Job::Tty(tty), cx);
                        }
                    }
                    Err(error) => this.finish(Some(error), cx),
                }
            })
            .ok();
        }));
    }

    /// Cosa manca prima di cominciare, da mostrare.
    pub fn set_waiting(&mut self, text: String, cx: &mut Context<Self>) {
        self.waiting = Some(text);
        cx.notify();
    }

    pub fn waiting(&self) -> Option<&str> {
        self.waiting.as_deref()
    }

    /// Comincia a dialogare con un adapter già avviato.
    pub fn connect(
        &mut self,
        adapter: &str,
        launch: Value,
        client: Client,
        events: Receiver<Incoming>,
        cx: &mut Context<Self>,
    ) {
        self.searching = None;
        self.last_session += 1;
        self.session = Some(Session {
            id: self.last_session,
            adapter: adapter.to_owned(),
            peers: Vec::new(),
            last_peer: 0,
            focus: 0,
            waiting: Vec::new(),
            capabilities: Value::Null,
            state: State::Starting,
            stop: 0,
            reason: String::new(),
            threads: Vec::new(),
            thread: None,
            frames: Vec::new(),
            has_more_frames: false,
            frame: None,
            view: 0,
            rows: Vec::new(),
            last_row: 0,
            changed: Vec::new(),
            open: BTreeSet::new(),
            cleaner: Cleaner::default(),
            text: String::new(),
            exit_code: None,
            warned: false,
            unplaced: BTreeSet::new(),
            ending: false,
            rejected_attach: false,
        });
        let request = match client.start {
            Start::Launch => "launch",
            Start::Attach(_) => "attach",
        };
        self.add_peer(0, String::new(), request, launch, client, events, cx);
        cx.notify();
    }

    /// `request` è `launch` o `attach`.
    #[allow(clippy::too_many_arguments)]
    fn add_peer(
        &mut self,
        id: u32,
        name: String,
        request: &'static str,
        arguments: Value,
        mut client: Client,
        events: Receiver<Incoming>,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &mut self.session else {
            return;
        };
        let ready: Then = Box::new(move |this, answer, cx| match answer {
            Ok(capabilities) => this.launch(id, capabilities, request, arguments, cx),
            Err(error) => this.lose(id, format!("Il debugger non è pronto: {error}"), cx),
        });
        let answer = client.initialize(&session.adapter);
        session.waiting.push((answer, ready));
        let number = session.id;
        let reader = cx.spawn(async move |this, cx| {
            let mut handled = 0;
            while let Ok(first) = events.recv().await {
                // Tutto ciò che è già arrivato, in un solo aggiornamento.
                let more = std::iter::from_fn(|| events.try_recv().ok());
                let batch: Vec<_> = std::iter::once(first).chain(more).take(BUSY).collect();
                handled += batch.len();
                let going = this.update(cx, |this, cx| this.receive(number, id, batch, cx));
                if !matches!(going, Ok(true)) {
                    break;
                }
                if handled >= BUSY {
                    handled = 0;
                    let pause = Duration::from_millis(5);
                    cx.background_executor().timer(pause).await;
                }
            }
        });
        session.peers.push(Peer {
            id,
            name,
            client,
            initialized: false,
            launched: false,
            configured: false,
            over: false,
            halted: None,
            stop: 0,
            alive: Vec::new(),
            placed: BTreeMap::new(),
            failing: None,
            _reader: reader,
        });
    }

    /// Una connessione non è utilizzabile: senza la prima non c'è più una sessione, un
    /// processo figlio invece continua da solo.
    fn lose(&mut self, peer: u32, error: String, cx: &mut Context<Self>) {
        if peer == 0 {
            self.finish(Some(error), cx);
            return;
        }
        let session = self.session.as_mut();
        let Some(name) = session.and_then(|session| Some(session.peer(peer)?.name.clone())) else {
            return;
        };
        self.say(&format!("Processo {name} non seguito. {error}"));
        self.leave(peer, cx);
    }

    /// Un processo è finito. La sessione finisce quando non ne restano.
    fn leave(&mut self, id: u32, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        if id == 0 {
            // Resta in elenco: da lui dipende l'adapter, che serve agli altri.
            session.peers[0].over = true;
            session.peers[0].halted = None;
        } else {
            session.peers.retain(|peer| peer.id != id);
        }
        session.threads.retain(|thread| thread.id.peer != id);
        if session.peers.len() == 1 && session.peers[0].over {
            self.end_after_output(cx);
            return;
        }
        if session.focus == id {
            session.focus = session.peers.last().map_or(0, |peer| peer.id);
            if session.state == State::Stopped {
                session.forget();
                session.state = State::Running;
                cx.emit(DebugEvent::Moved);
            }
            self.show_halted(cx);
        }
        cx.notify();
    }

    /// L'adapter chiede di seguire un altro processo.
    fn follow(&mut self, parent: u32, asked: &Value, cx: &mut Context<Self>) -> Answer {
        let session = self.session.as_mut().ok_or("nessuna sessione")?;
        let configuration = asked["configuration"].clone();
        let request = match asked["request"].as_str() {
            Some("launch") => "launch",
            Some("attach") => "attach",
            _ => return Err("richiesta non valida".into()),
        };
        let parent = session.peer(parent).ok_or("connessione chiusa")?;
        let (mut client, events) = parent.client.join(&configuration)?;
        // Anche i figli di un programma a cui ci si è collegati devono continuare.
        client.start = parent.client.start;
        client.terminal = parent.client.terminal;
        session.last_peer += 1;
        let id = session.last_peer;
        let name = configuration["name"].as_str().unwrap_or_default();
        let name = match name.strip_prefix("Subprocess ") {
            // Così li chiama debugpy.
            Some(number) => format!("processo {number}"),
            None => name.to_owned(),
        };
        self.add_peer(id, name, request, configuration, client, events, cx);
        Ok(Value::Null)
    }

    fn launch(
        &mut self,
        id: u32,
        capabilities: Value,
        request: &'static str,
        arguments: Value,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = &mut self.session {
            if id == 0 {
                session.capabilities = capabilities;
            }
            if let Some(peer) = session.peer(id) {
                peer.launched = true;
            }
        }
        // Molti adapter rispondono solo dopo `configurationDone`: qui non si aspetta.
        self.ask_to(id, request, arguments, move |this, answer, cx| {
            if let Err(error) = answer {
                this.lose(id, this.not_started(id, &error), cx);
            }
        });
        self.configure(id, cx);
    }

    /// Quando l'adapter è pronto manda i breakpoint e lascia partire il programma.
    fn configure(&mut self, id: u32, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        // `initialized` può arrivare prima che si sia chiesto l'avvio, e più di una volta.
        let peer = session.peer(id);
        let Some(peer) = peer.filter(|peer| !peer.configured && peer.initialized && peer.launched)
        else {
            return;
        };
        peer.configured = true;
        let can = &session.capabilities;
        let filters = can["exceptionBreakpointFilters"].as_array();
        let filters = filters
            .filter(|filters| !filters.is_empty())
            .map(|filters| {
                let default = filters.iter().filter(|filter| filter["default"] == true);
                default.map(|filter| filter["filter"].clone()).collect()
            });
        let has_end = can["supportsConfigurationDoneRequest"] == true;

        self.stop_on_wrong_conditions(id);
        let active = self.breakpoints.read(cx).active();
        let paths: Vec<_> = active.map(|(path, _)| path.to_owned()).collect();
        for path in paths {
            self.send_breakpoints(id, path, cx);
        }
        if let Some(filters) = filters {
            let arguments = json!({ "filters": Value::Array(filters) });
            self.ask_to(
                id,
                "setExceptionBreakpoints",
                arguments,
                |this, answer, cx| {
                    if let Err(error) = answer {
                        this.write(&format!("Eccezioni non seguite: {error}\n"));
                        this.flush(cx);
                    }
                },
            );
        }
        if has_end {
            self.ask_to(
                id,
                "configurationDone",
                Value::Null,
                move |this, answer, cx| {
                    // Il motivo vero è nella risposta a `attach`, che arriva subito dopo.
                    if let Err(error) = answer
                        && !this.is_attached()
                    {
                        this.lose(id, this.not_started(id, &error), cx);
                    }
                },
            );
        }
        if let Some(session) = &mut self.session
            && session.state == State::Starting
        {
            session.state = State::Running;
        }
        cx.notify();
    }

    /// Manda tutti quelli del file, che sostituiscono i precedenti.
    fn send_breakpoints(&mut self, id: u32, path: PathBuf, cx: &mut Context<Self>) {
        let found = self.breakpoints.read(cx).of(&path).iter();
        let found: Vec<_> = found.filter(|found| found.enabled).cloned().collect();
        let (found, refused) = self.split_conditions(found, cx);
        let peer = self.session.as_mut().and_then(|session| session.peer(id));
        let Some(peer) = peer else {
            return;
        };
        let placed = peer.placed.entry(path.clone()).or_default();
        placed.version += 1;
        let version = placed.version;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let wanted: Vec<_> = found.iter().map(conditions::request).collect();
        let arguments = json!({
            "source": { "name": name, "path": path },
            "breakpoints": wanted,
        });
        self.ask_to(id, "setBreakpoints", arguments, move |this, answer, cx| {
            let peer = this.session.as_mut().and_then(|session| session.peer(id));
            let placed = peer.and_then(|peer| peer.placed.get_mut(&path));
            let Some(placed) = placed.filter(|placed| placed.version == version) else {
                return;
            };
            let found = found.into_iter().enumerate().map(|(index, breakpoint)| {
                let (id, rejected) = match &answer {
                    Ok(body) => {
                        let body = &body["breakpoints"][index];
                        (body["id"].as_i64(), rejection(body))
                    }
                    Err(error) => (None, Some(error.clone())),
                };
                PlacedBreakpoint {
                    id,
                    line: breakpoint.line,
                    rejected,
                    condition: breakpoint.condition,
                    problem: None,
                }
            });
            placed.found = found.chain(refused).collect();
            placed.found.sort_by_key(|found| found.line);
            this.explain_failures(id, &path, &answer, cx);
            cx.notify();
        });
    }

    // --- Messaggi ---

    /// Chiede al processo in primo piano. `then` riceve la risposta nell'ordine in cui è
    /// arrivata rispetto agli eventi.
    fn ask(
        &mut self,
        command: &str,
        arguments: Value,
        then: impl FnOnce(&mut Self, Answer, &mut Context<Self>) + 'static,
    ) {
        if let Some(focus) = self.session.as_ref().map(|session| session.focus) {
            self.ask_to(focus, command, arguments, then);
        }
    }

    fn ask_to(
        &mut self,
        id: u32,
        command: &str,
        arguments: Value,
        then: impl FnOnce(&mut Self, Answer, &mut Context<Self>) + 'static,
    ) {
        if let Some(session) = &mut self.session
            && let Some(peer) = session.peer(id)
        {
            let answer = peer.client.request(command, arguments);
            // Da una connessione chiusa non arriva più nulla.
            session
                .waiting
                .retain(|(answer, _)| !answer.is_closed() || !answer.is_empty());
            session.waiting.push((answer, Box::new(then)));
        }
    }

    /// Come [`Self::ask`], ma se intanto il programma riparte la risposta si scarta.
    fn ask_stopped(
        &mut self,
        command: &str,
        arguments: Value,
        then: impl FnOnce(&mut Self, Answer, &mut Context<Self>) + 'static,
    ) {
        let Some(stop) = self.session.as_ref().map(|session| session.stop) else {
            return;
        };
        self.ask(command, arguments, move |this, answer, cx| {
            if (this.session.as_ref()).is_some_and(|session| session.stop == stop) {
                then(this, answer, cx);
            }
        });
    }

    /// Falso se quel processo o la sessione sono finiti, o ne è cominciata un'altra.
    fn receive(
        &mut self,
        id: u64,
        from: u32,
        batch: Vec<Incoming>,
        cx: &mut Context<Self>,
    ) -> bool {
        for incoming in batch {
            let session = self.session.as_mut().filter(|session| session.id == id);
            let ending = session.as_ref().is_some_and(|session| session.ending);
            let Some(peer) = session.and_then(|session| session.peer(from)) else {
                self.flush(cx);
                return false;
            };
            let message = match incoming {
                Incoming::Message(message) => message,
                Incoming::Closed(_) if ending => {
                    self.end(cx);
                    return false;
                }
                Incoming::Closed(_) if peer.over => return false,
                // Un figlio può finire senza salutare.
                Incoming::Closed(reason) if from > 0 && (reason.is_empty() || peer.configured) => {
                    self.leave(from, cx);
                    self.flush(cx);
                    return false;
                }
                Incoming::Closed(reason) => {
                    let reason = match reason.trim() {
                        "" => String::new(),
                        reason => format!(": {reason}"),
                    };
                    self.lose(from, format!("Il debugger si è chiuso{reason}"), cx);
                    self.flush(cx);
                    return false;
                }
            };
            match peer.client.received(message) {
                Some(Received::Event { name, body }) => self.event(from, &name, &body, cx),
                Some(Received::Request {
                    seq,
                    command,
                    arguments,
                }) => {
                    let answer = match command.as_str() {
                        "startDebugging" => self.follow(from, &arguments, cx),
                        // Solo se l'utente ha scelto il terminale per questa sessione.
                        "runInTerminal" if peer.client.terminal => {
                            match Program::parse(&arguments) {
                                Ok(program) => {
                                    let job = Job::Program(program);
                                    self.want_terminal(from, Some(seq), job, cx);
                                    continue;
                                }
                                Err(error) => Err(error),
                            }
                        }
                        _ => Err(format!("{command}: non previsto da Fucina")),
                    };
                    let session = self.session.as_mut();
                    if let Some(peer) = session.and_then(|session| session.peer(from)) {
                        peer.client.respond(seq, &command, answer);
                    }
                }
                None => self.deliver(cx),
            }
        }
        self.flush(cx);
        self.session
            .as_ref()
            .is_some_and(|session| session.id == id)
    }

    /// Passa a chi le aspetta le risposte arrivate.
    fn deliver(&mut self, cx: &mut Context<Self>) {
        while let Some(session) = &mut self.session {
            let waiting = session.waiting.iter().enumerate();
            let ready = waiting
                .filter_map(|(index, (answer, _))| Some((index, answer.try_recv().ok()?)))
                .next();
            let Some((index, answer)) = ready else {
                return;
            };
            let (_, then) = session.waiting.remove(index);
            then(self, answer, cx);
        }
    }

    fn event(&mut self, from: u32, name: &str, body: &Value, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let (state, focus) = (session.state, session.focus);
        let Some(peer) = session.peer(from) else {
            return;
        };
        let thread = body["threadId"].as_i64();
        match name {
            "initialized" => {
                peer.initialized = true;
                self.configure(from, cx);
            }
            "output" => {
                let text = body["output"].as_str().unwrap_or_default();
                if !is_chatter(text) {
                    self.write(text);
                }
                if from == 0 {
                    self.check_attach(text, cx);
                }
                self.notice_wrong_condition(from, text, cx);
            }
            "stopped" => {
                // gdb ferma il programma a cui si collega: chi lo ha scelto non lo ha chiesto.
                if body["reason"] == "attach"
                    && let (true, Some(thread)) = (self.is_attached(), thread)
                {
                    self.let_go(from, thread);
                    return;
                }
                let session = self.session.as_mut();
                let Some(peer) = session.and_then(|session| session.peer(from)) else {
                    return;
                };
                let reason = reason(body);
                // Un altro processo o un altro thread, mentre se ne guarda già uno.
                if state == State::Stopped && focus != from {
                    peer.halted = Some((thread, reason));
                    peer.stop += 1;
                    self.load_threads();
                } else if state == State::Stopped && body["preserveFocusHint"] == true {
                    self.load_threads();
                } else {
                    self.halt(from, thread, reason, cx);
                    self.check_hit(from, body);
                }
            }
            "continued" => {
                let all = body["allThreadsContinued"] == true;
                if focus != from {
                    let halted = peer.halted.as_ref();
                    if halted.is_some_and(|(halted, _)| all || *halted == thread) {
                        peer.halted = None;
                        peer.stop += 1;
                        session.threads.retain(|thread| thread.id.peer != from);
                        cx.notify();
                    }
                    return;
                }
                let current = session.thread.map(|thread| thread.number);
                if state == State::Stopped && (all || thread == current) {
                    self.resumed(cx);
                    self.show_halted(cx);
                }
            }
            "thread" => {
                let Some(thread) = thread else {
                    return;
                };
                peer.alive.retain(|alive| *alive != thread);
                if body["reason"] == "started" {
                    peer.alive.push(thread);
                }
            }
            "breakpoint" => {
                let changed = &body["breakpoint"];
                let Some(id) = changed["id"].as_i64() else {
                    return;
                };
                let placed = peer.placed.values_mut();
                let mut placed = placed.flat_map(|placed| &mut placed.found);
                if body["reason"] != "removed"
                    && let Some(placed) = placed.find(|placed| placed.id == Some(id))
                {
                    let was_rejected = placed.rejected.is_some();
                    placed.rejected = rejection(changed);
                    let accepted = was_rejected && placed.rejected.is_none();
                    cx.notify();
                    if accepted {
                        self.check_condition(from, id, cx);
                    }
                    self.notice_failed_condition(from, changed, cx);
                }
            }
            "exited" if from == 0 => session.exit_code = body["exitCode"].as_i64(),
            "terminated" => self.leave(from, cx),
            _ => {}
        }
    }

    /// gdb legge l'output del programma per conto suo: l'ultima parte può arrivare dopo la
    /// notizia che è finito.
    fn end_after_output(&mut self, cx: &mut Context<Self>) {
        let Some(session) = (self.session.as_mut()).filter(|session| session.adapter == "gdb")
        else {
            self.end(cx);
            return;
        };
        if std::mem::replace(&mut session.ending, true) {
            return;
        }
        let id = session.id;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LAST_OUTPUT).await;
            this.update(cx, |this, cx| {
                if this.is_session(id) {
                    this.end(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Il programma è finito da sé.
    fn end(&mut self, cx: &mut Context<Self>) {
        let code = self.session.as_ref().and_then(|session| session.exit_code);
        self.say(&match code {
            Some(code) => format!("Terminato: codice di uscita {code}"),
            None => "Terminato".into(),
        });
        self.finish(None, cx);
    }

    fn write(&mut self, text: &str) {
        if let Some(session) = &mut self.session {
            let text = session.cleaner.clean(text);
            session.text += &text;
        }
    }

    /// Una riga di Fucina tra quelle del programma.
    fn say(&mut self, text: &str) {
        self.write(&format!("\n{text}\n"));
    }

    fn flush(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = &mut self.session
            && !session.text.is_empty()
        {
            cx.emit(DebugEvent::Output(std::mem::take(&mut session.text)));
        }
    }

    /// Chiude la sessione, e con lei l'adapter e il programma.
    fn finish(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        match &error {
            Some(error) if self.session.is_some() => self.say(error),
            Some(error) => cx.emit(DebugEvent::Output(format!("{error}\n"))),
            None => {}
        }
        self.flush(cx);
        self.searching = None;
        self.session = None;
        cx.emit(DebugEvent::Moved);
        cx.emit(DebugEvent::Ended(error));
        cx.notify();
    }

    // --- Comandi ---

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.state() != State::Idle {
            self.say(match self.is_attached() {
                true => "Scollegato: il programma continua",
                false => "Fermato",
            });
            self.finish(None, cx);
        }
    }

    /// `command` è una delle richieste che fanno ripartire il programma.
    pub fn resume(&mut self, command: &'static str, cx: &mut Context<Self>) {
        let session = (self.session.as_ref()).filter(|session| session.state == State::Stopped);
        let Some(session) = session else {
            return;
        };
        let Some(thread) = session.thread else {
            return;
        };
        let reason = session.reason.clone();
        self.resumed(cx);
        let session = self.session.as_mut();
        let Some(resumed) = session.and_then(|session| session.peer(thread.peer)) else {
            return;
        };
        let stop = resumed.stop;
        let arguments = json!({ "threadId": thread.number });
        self.ask_to(thread.peer, command, arguments, move |this, answer, cx| {
            let session = this.session.as_mut();
            let peer = session.and_then(|session| session.peer(thread.peer));
            // Il programma è rimasto dov'era, se intanto non si è fermato di nuovo.
            if let Err(error) = answer
                && peer.is_some_and(|peer| peer.stop == stop)
            {
                cx.emit(DebugEvent::Refused(error));
                this.halt(thread.peer, Some(thread.number), reason, cx);
            }
        });
        if command == "continue" {
            self.show_halted(cx);
            return;
        }
        // Un passo di solito finisce subito: cambiare processo nel mezzo confonderebbe.
        let Some((id, stop)) = (self.session.as_ref()).map(|session| (session.id, session.stop))
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STEP).await;
            this.update(cx, |this, cx| {
                let session = this.session.as_ref();
                if session.is_some_and(|session| session.id == id && session.stop == stop) {
                    this.show_halted(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Se il processo in primo piano gira e un altro è fermo, mostra quello.
    fn show_halted(&mut self, cx: &mut Context<Self>) {
        let session = (self.session.as_mut()).filter(|session| session.state != State::Stopped);
        let halted = session.and_then(|session| {
            let id = session.next_halted()?;
            Some((id, session.peer(id)?.halted.clone()?))
        });
        if let Some((id, (thread, reason))) = halted {
            self.halt(id, thread, reason, cx);
        }
    }

    pub fn pause(&mut self, cx: &mut Context<Self>) {
        let session = (self.session.as_ref()).filter(|session| session.state == State::Running);
        let Some(session) = session else {
            return;
        };
        // Quello guardato per ultimo, se gira ancora. La prima connessione può non avere un
        // programma suo, e allora non annuncia thread.
        let focus = session.peers.iter().filter(|peer| peer.id == session.focus);
        let peers = focus.chain(&session.peers);
        let running = peers.clone().find(|peer| !peer.alive.is_empty());
        let Some(peer) = running.or(peers.clone().next()) else {
            return;
        };
        let last = session.thread.filter(|thread| thread.peer == peer.id);
        let last = last.map(|thread| thread.number);
        let last = last.filter(|thread| peer.alive.contains(thread));
        // Chi non annuncia i thread li ferma tutti, qualunque sia il numero.
        let thread = last.or(peer.alive.first().copied()).unwrap_or(1);
        let arguments = json!({ "threadId": thread });
        self.ask_to(peer.id, "pause", arguments, |_, answer, cx| {
            if let Err(error) = answer {
                cx.emit(DebugEvent::Refused(error));
            }
        });
        cx.notify();
    }

    fn resumed(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = &mut self.session {
            session.forget();
            session.state = State::Running;
            let focus = session.focus;
            session.threads.retain(|thread| thread.id.peer != focus);
            if let Some(peer) = session.peer(focus) {
                peer.halted = None;
                peer.stop += 1;
            }
        }
        cx.emit(DebugEvent::Moved);
        cx.notify();
    }

    // --- Programma fermo ---

    /// Mostra un processo che si è fermato.
    fn halt(&mut self, id: u32, thread: Option<i64>, reason: String, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(peer) = session.peer(id) else {
            return;
        };
        peer.halted = Some((thread, reason.clone()));
        peer.stop += 1;
        let thread = thread.map(|number| ThreadId { peer: id, number });
        session.forget();
        session.focus = id;
        session.state = State::Stopped;
        session.reason = reason;
        session.thread = thread;
        self.load_threads();
        if let Some(thread) = thread {
            self.load_stack(thread);
        }
        cx.emit(DebugEvent::Moved);
        cx.notify();
    }

    fn load_threads(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        let stop = session.stop;
        let halted = session.peers.iter().filter(|peer| peer.halted.is_some());
        let halted: Vec<_> = halted.map(|peer| (peer.id, peer.stop)).collect();
        for (id, own_stop) in halted {
            self.ask_to(id, "threads", Value::Null, move |this, answer, cx| {
                let session = this.session.as_mut();
                let Some(session) = session.filter(|session| session.stop == stop) else {
                    return;
                };
                let peer = session.peer(id).filter(|peer| peer.stop == own_stop);
                let Some(peer) = peer.map(|peer| peer.name.clone()) else {
                    return;
                };
                let answer = answer.unwrap_or_default();
                let threads = answer["threads"].as_array().into_iter().flatten();
                let threads = threads.filter_map(|thread| {
                    let number = thread["id"].as_i64()?;
                    let name = thread["name"].as_str().unwrap_or_default();
                    let name = match name.trim() {
                        "" => format!("Thread {number}"),
                        name => name.to_owned(),
                    };
                    Some(Thread {
                        id: ThreadId { peer: id, number },
                        name: match peer.is_empty() || name.contains(&peer) {
                            true => name,
                            false => format!("{name}, {peer}"),
                        },
                    })
                });
                session.threads.retain(|thread| thread.id.peer != id);
                session.threads.extend(threads);
                session.threads.sort_by_key(|thread| thread.id.peer);
                let first = session.threads.iter().find(|thread| thread.id.peer == id);
                if session.thread.is_none()
                    && session.focus == id
                    && let Some(first) = first
                {
                    let first = first.id;
                    this.select_thread(first, cx);
                }
                cx.notify();
            });
        }
    }

    pub fn select_thread(&mut self, thread: ThreadId, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        if session.state != State::Stopped || session.thread == Some(thread) {
            return;
        }
        session.thread = Some(thread);
        if session.focus != thread.peer {
            session.focus = thread.peer;
            let halted = session
                .peer(thread.peer)
                .and_then(|peer| peer.halted.clone());
            if let Some((_, reason)) = halted {
                session.reason = reason;
            }
        }
        session.frames.clear();
        session.has_more_frames = false;
        session.frame = None;
        session.rows.clear();
        self.load_stack(thread);
        cx.emit(DebugEvent::Moved);
        cx.notify();
    }

    fn load_stack(&mut self, thread: ThreadId) {
        let arguments = json!({
            "threadId": thread.number,
            "startFrame": 0,
            "levels": MOST_FRAMES + 1,
        });
        self.ask_stopped("stackTrace", arguments, move |this, answer, cx| {
            let session = this.session.as_mut();
            // Intanto l'utente può aver scelto un altro thread.
            let Some(session) = session.filter(|session| session.thread == Some(thread)) else {
                return;
            };
            let answer = match answer {
                Ok(answer) => answer,
                Err(error) => {
                    cx.emit(DebugEvent::Refused(format!(
                        "Stack non disponibile: {error}"
                    )));
                    return;
                }
            };
            let frames = answer["stackFrames"].as_array().into_iter().flatten();
            let frames: Vec<_> = frames.filter_map(frame).take(MOST_FRAMES + 1).collect();
            let (id, stop) = (session.id, session.stop);
            // I file si cercano in background: il disco può essere lento, o in rete.
            let spelling = this.breakpoints.read(cx).spelling();
            let found = cx
                .background_executor()
                .spawn(async move { find_files(frames, &spelling) });
            cx.spawn(async move |this, cx| {
                let frames = found.await;
                this.update(cx, |this, cx| {
                    let is_current = this.session.as_ref().is_some_and(|session| {
                        session.id == id && session.stop == stop && session.thread == Some(thread)
                    });
                    if is_current {
                        this.show_stack(frames, cx);
                    }
                })
                .ok();
            })
            .detach();
        });
    }

    fn show_stack(&mut self, frames: Vec<Frame>, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        session.frames = frames;
        session.has_more_frames = session.frames.len() > MOST_FRAMES;
        session.frames.truncate(MOST_FRAMES);
        // Fermandosi dentro una libreria, interessa da dove è stata chiamata.
        let own = session
            .frames
            .iter()
            .position(|frame| frame.place.is_some());
        if !session.frames.is_empty() {
            self.select_frame(own.unwrap_or(0), cx);
        }
        cx.notify();
    }

    /// Mostra la riga e le variabili di un frame.
    pub fn select_frame(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        if index >= session.frames.len() {
            return;
        }
        cx.emit(DebugEvent::Moved);
        if session.frame == Some(index) {
            return;
        }
        session.frame = Some(index);
        self.load_values(cx);
    }

    /// Chiede le variabili del frame scelto e le espressioni osservate, al posto di quelle
    /// che si vedono.
    fn load_values(&mut self, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let frame = session.frame.and_then(|index| session.frames.get(index));
        let Some(frame) = frame.map(|frame| frame.id) else {
            return;
        };
        session.view += 1;
        session.rows.clear();
        let view = session.view;
        cx.notify();
        self.ask_stopped(
            "scopes",
            json!({ "frameId": frame }),
            move |this, answer, cx| {
                let Some(session) = this.session_at(view) else {
                    return;
                };
                let mut wanted = Vec::new();
                match answer {
                    Ok(answer) => {
                        let scopes = answer["scopes"].as_array().into_iter().flatten();
                        for (index, scope) in scopes.enumerate() {
                            let name = scope["name"].as_str().unwrap_or_default();
                            let row = session.row(0, name, "", scope);
                            let hint = scope["presentationHint"].as_str().unwrap_or_default();
                            let cheap = scope["expensive"] != true;
                            let local = matches!(hint, "arguments" | "locals");
                            if cheap && (local || index == 0) {
                                wanted.push(row.id);
                            }
                            session.rows.push(row);
                        }
                    }
                    Err(error) => {
                        let row = session.note(0, &error, true);
                        session.rows.push(row);
                    }
                }
                let kept = (0..session.rows.len()).filter(|&index| {
                    !session.rows[index].evaluated && session.open.contains(&session.path_of(index))
                });
                wanted.extend(kept.map(|index| session.rows[index].id).collect::<Vec<_>>());
                for row in wanted {
                    this.open_row(row, cx);
                }
                cx.notify();
            },
        );
        self.watches_changed(cx);
    }

    /// La sessione, se intanto non si è scelto un altro frame.
    fn session_at(&mut self, view: u64) -> Option<&mut Session> {
        let session = self.session.as_mut();
        session.filter(|session| session.view == view)
    }

    /// Apre o chiude una riga delle variabili.
    pub fn toggle_row(&mut self, row: u64, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(index) = session.position(row) else {
            return;
        };
        let path = session.path_of(index);
        if !session.rows[index].open {
            session.open.insert(path);
            self.open_row(row, cx);
            return;
        }
        session.open.remove(&path);
        let found = &mut session.rows[index];
        found.open = false;
        let depth = found.depth;
        let after = session.rows[index + 1..].iter();
        let inside = after.take_while(|row| row.depth > depth).count();
        session.rows.drain(index + 1..index + 1 + inside);
        cx.notify();
    }

    fn open_row(&mut self, row: u64, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(index) = session.position(row) else {
            return;
        };
        let found = &mut session.rows[index];
        if found.open || !found.has_children() {
            return;
        }
        found.open = true;
        cx.notify();
        // Riaperta prima che arrivasse la risposta: vale quella.
        if std::mem::replace(&mut found.loading, true) {
            return;
        }
        let mut arguments = json!({ "variablesReference": found.reference });
        let count = found.count;
        if count > MOST_CHILDREN {
            arguments["start"] = 0.into();
            arguments["count"] = MOST_CHILDREN.into();
        }
        self.ask_stopped("variables", arguments, move |this, answer, cx| {
            this.fill_row(row, count, answer, cx)
        });
    }

    /// Mette sotto una riga ciò che contiene.
    fn fill_row(&mut self, row: u64, count: usize, answer: Answer, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        // Con un altro frame le righe sono altre.
        let Some(index) = session.position(row) else {
            return;
        };
        session.rows[index].loading = false;
        if !session.rows[index].open {
            return;
        }
        let depth = session.rows[index].depth + 1;
        let mut inside = Vec::new();
        match answer {
            Ok(answer) => {
                let all = answer["variables"]
                    .as_array()
                    .map_or(&[][..], Vec::as_slice);
                for variable in all.iter().take(MOST_CHILDREN) {
                    let text = |name: &str| variable[name].as_str().unwrap_or_default();
                    inside.push(session.row(depth, text("name"), text("value"), variable));
                }
                let total = count.max(all.len());
                if total > inside.len() {
                    let text = format!("Mostrati i primi {} di {total}", inside.len());
                    inside.push(session.note(depth, &text, false));
                } else if inside.is_empty() {
                    inside.push(session.note(depth, "Vuoto", false));
                }
            }
            Err(error) => inside.push(session.note(depth, &error, true)),
        }
        let added = index + 1..index + 1 + inside.len();
        session.rows.splice(index + 1..index + 1, inside);
        if depth == 1 {
            session.refresh_changed(added.clone());
        }
        let again = added.filter(|&index| {
            session.rows[index].has_children() && session.open.contains(&session.path_of(index))
        });
        let again: Vec<_> = again.map(|index| session.rows[index].id).collect();
        for row in again {
            self.open_row(row, cx);
        }
        cx.notify();
    }

    /// Valuta un'espressione nel frame scelto e ne mette il valore sopra le variabili.
    pub fn evaluate(&mut self, expression: &str) {
        let expression = expression.trim().to_owned();
        let Some(session) = self.session.as_ref().filter(|_| !expression.is_empty()) else {
            return;
        };
        let Some(frame) = session.frame.and_then(|index| session.frames.get(index)) else {
            return;
        };
        let view = session.view;
        let arguments = json!({
            "expression": expression,
            "frameId": frame.id,
            // Con `repl` gdb si aspetta un suo comando.
            "context": "watch",
        });
        self.ask_stopped("evaluate", arguments, move |this, answer, cx| {
            let Some(session) = this.session_at(view) else {
                return;
            };
            let (body, failed) = match answer {
                Ok(body) => (body, false),
                Err(error) => (json!({ "result": error }), true),
            };
            let value = body["result"].as_str().unwrap_or_default();
            let row = Row {
                failed,
                evaluated: true,
                ..session.row(0, &expression, value, &body)
            };
            // Il valore di prima, con ciò che conteneva.
            let old = (session.rows.iter())
                .position(|old| old.evaluated && old.depth == 0 && old.name == expression);
            if let Some(old) = old {
                let inside = session.rows[old + 1..].iter();
                let inside = inside.take_while(|row| row.depth > 0).count();
                session.rows.drain(old..=old + inside);
            }
            let watched = |row: &Row| row.watched || row.depth > 0;
            let first = session.rows.iter().take_while(|row| watched(row)).count();
            session.rows.insert(first, row);
            cx.notify();
        });
    }
}

/// Ciò che Node scrive da sé quando ha un debugger.
fn is_chatter(text: &str) -> bool {
    matches!(
        text.trim(),
        "Debugger attached." | "Waiting for the debugger to disconnect..."
    )
}

/// Il programma nel terminale, e quelli già avviati.
impl Debugger {
    /// La sessione in corso è questa.
    pub fn is_session(&self, id: u64) -> bool {
        (self.session.as_ref()).is_some_and(|session| session.id == id)
    }

    /// Il programma c'era già prima della sessione, e continua dopo.
    pub fn is_attached(&self) -> bool {
        matches!(self.beginning(), Some(Start::Attach(_)))
    }

    fn beginning(&self) -> Option<Start> {
        let session = self.session.as_ref()?;
        Some(session.peers.first()?.client.start)
    }

    fn want_terminal(
        &mut self,
        connection: u32,
        request: Option<i64>,
        job: Job,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = &self.session {
            cx.emit(DebugEvent::Terminal(Wanted {
                session: session.id,
                connection,
                request,
                job,
            }));
        }
    }

    /// `answer` è la risposta per l'adapter, che se è un errore chiude la sessione da sé.
    pub fn terminal_opened(&mut self, wanted: &Wanted, answer: Answer, cx: &mut Context<Self>) {
        let session = self.session.as_mut();
        let Some(session) = session.filter(|session| session.id == wanted.session) else {
            return;
        };
        match (wanted.request, answer) {
            (Some(seq), answer) => {
                if let Some(peer) = session.peer(wanted.connection) {
                    peer.client.respond(seq, "runInTerminal", answer);
                }
            }
            (None, Err(error)) => {
                self.finish(Some(format!("Il terminale non si apre: {error}")), cx)
            }
            (None, Ok(_)) => {}
        }
    }

    /// Perché l'adapter ha rifiutato la prima richiesta.
    fn not_started(&self, peer: u32, error: &str) -> String {
        let start = self.beginning().filter(|_| peer == 0);
        let obstacle = match start {
            Some(Start::Attach(Some(id))) => attach::obstacle(id),
            Some(Start::Attach(None)) => None,
            _ => return format!("Il programma non parte: {error}"),
        };
        let error = error.trim().trim_end_matches('.');
        let obstacle = obstacle.map(|text| format!(". {text}")).unwrap_or_default();
        format!("Collegamento non riuscito: {error}{obstacle}")
    }

    fn let_go(&mut self, peer: u32, thread: i64) {
        let arguments = json!({ "threadId": thread });
        self.ask_to(peer, "continue", arguments, move |this, answer, cx| {
            if answer.is_err() {
                this.halt(peer, Some(thread), "Pausa".into(), cx);
            }
        });
    }

    /// Se non riesce a entrare in un processo, debugpy lo scrive tra i messaggi e continua ad
    /// aspettare a lungo.
    fn check_attach(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let first = &session.peers[0];
        let by_number = matches!(first.client.start, Start::Attach(Some(_)));
        if !by_number || first.initialized {
            return;
        }
        // Il messaggio dopo contiene i dettagli.
        if session.rejected_attach {
            let error = self.not_started(0, "debugpy non è riuscito a entrare nel processo");
            self.finish(Some(error), cx);
        } else {
            session.rejected_attach = text.starts_with("Attach to PID failed");
        }
    }
}

/// `None` se il breakpoint è accettato.
fn rejection(breakpoint: &Value) -> Option<String> {
    let message = breakpoint["message"].as_str().unwrap_or_default();
    let message = match message {
        // js-debug manda il nome del messaggio invece del testo.
        "breakpoint.provisionalBreakpoint" => "Il file non è ancora stato caricato",
        message => message,
    };
    (breakpoint["verified"] == false).then(|| message.to_owned())
}

/// Un punto dello stack, con il percorso che dà l'adapter.
fn frame(frame: &Value) -> Option<Frame> {
    let path = frame["source"]["path"].as_str().map(PathBuf::from);
    let line = frame["line"].as_u64().unwrap_or(0).checked_sub(1);
    let place = path.zip(line);
    Some(Frame {
        id: frame["id"].as_i64()?,
        name: frame["name"].as_str().unwrap_or("?").to_owned(),
        place: place.map(|(path, line)| (path, line as usize)),
    })
}

/// Scrive i percorsi come l'editor, e toglie quelli che non sono un file.
fn find_files(mut frames: Vec<Frame>, spelling: &Spelling) -> Vec<Frame> {
    let paths = frames.iter().filter_map(|frame| frame.place.as_ref());
    let paths = paths.map(|(path, _)| path.clone()).collect();
    let found = spelling.resolve(paths);
    for frame in &mut frames {
        let place = frame.place.take();
        frame.place = place.and_then(|(path, line)| Some((found.get(&path)?.clone()?, line)));
    }
    frames
}

/// Perché il programma si è fermato, da mostrare all'utente.
fn reason(body: &Value) -> String {
    let text = |name: &str| body[name].as_str().map(str::trim).unwrap_or_default();
    let kind = match text("reason") {
        "breakpoint" | "function breakpoint" | "instruction breakpoint" => "Breakpoint",
        "step" => "Passo",
        "pause" => "Pausa",
        "entry" => "Inizio",
        "exception" => "Eccezione",
        "" => "Fermo",
        other => other,
    };
    // Per gli altri la descrizione ripete il motivo, in inglese.
    let detail = match (text("reason"), text("text"), text("description")) {
        ("exception", kind, detail) if kind.is_empty() || detail.contains(kind) => detail.into(),
        ("exception", kind, "") => kind.into(),
        // Per debugpy il primo è il tipo e la seconda il messaggio.
        ("exception", kind, detail) => format!("{kind}, {detail}"),
        _ => String::new(),
    };
    match detail.as_str() {
        "" => kind.to_owned(),
        detail => format!("{kind}: {}", one_line(detail)),
    }
}

fn one_line(text: &str) -> String {
    let mut chars = text.chars();
    let short = chars.by_ref().take(LONGEST_VALUE);
    let mut short: String = short
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}
