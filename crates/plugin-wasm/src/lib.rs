//! Esegue i plugin esterni: file `.wasm` installati dall'utente, scritti da terzi.
//!
//! [`WasmPlugin`] implementa [`Plugin`], quindi il resto dell'editor non distingue un plugin
//! esterno da uno incluso. Il modulo non può fare nulla da solo: riceve messaggi e
//! restituisce [`Action`], che qui si controllano una per una (vedi [`actions`]).

mod actions;
mod identity;
mod instance;

use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use developme_plugin_api::{
    Action, DocumentSnapshot, Event, Manifest, PanelEvent, Plugin, Response,
    external::{Call, Permission},
};

pub use identity::check_reserved;
use instance::Instance;
pub use instance::MAX_MODULE;

type Actions = Result<Vec<Action>, String>;

/// Oltre, il documento non si manda ai plugin esterni.
pub const MAX_DOCUMENT: usize = 4 << 20;
/// Il periodo su cui si misura quanto un plugin occupa l'editor.
const PERIOD: Duration = Duration::from_secs(10);
/// Quanto può lavorare in un [`PERIOD`], sommando tutte le chiamate.
const MAX_BUSY: Duration = Duration::from_secs(5);
/// Quante risposte in un [`PERIOD`] possono provocare subito un'altra chiamata.
const MAX_CHAINED: usize = 50;

/// Perché un plugin si è fermato. `None` finché funziona.
pub type Health = Rc<RefCell<Option<String>>>;

pub struct WasmPlugin {
    instance: Instance,
    manifest: Manifest,
    /// Quelli che il plugin dichiara.
    permissions: Vec<Permission>,
    /// Quelli che l'utente ha accettato.
    granted: BTreeSet<Permission>,
    /// La cartella di configurazione dell'editor: vietata anche se sta nel progetto.
    configuration: PathBuf,
    wants_typing: bool,
    health: Health,
    /// Ciò che resta da dire e da fermare dopo un errore.
    pending: Vec<Action>,
    /// I programmi avviati con [`Action::StartProcess`].
    started: BTreeSet<String>,
    /// Ciò che il plugin ha chiesto di ricordare, per limitarne la dimensione.
    memory: BTreeMap<String, String>,
    /// Inizio e durata delle chiamate recenti, e se la risposta ne provoca altre.
    recent: VecDeque<(Instant, Duration, bool)>,
}

impl WasmPlugin {
    /// Carica un modulo e gli chiede chi è. Finché non si chiama [`WasmPlugin::grant`] non
    /// ha alcun permesso.
    pub fn load(module: &[u8], configuration: PathBuf) -> Result<Self, String> {
        let mut instance = Instance::new(module)?;
        let reply = instance.exchange(&Call::Describe, "")?;
        let mut description = reply
            .description
            .ok_or("il plugin non dice come si chiama")?;
        let version = description.manifest.api_version;
        if version != developme_plugin_api::API_VERSION {
            return Err(instance::incompatible(version));
        }
        identity::check(&description.manifest)?;
        description.permissions.sort();
        description.permissions.dedup();
        Ok(Self {
            instance,
            manifest: description.manifest,
            permissions: description.permissions,
            granted: BTreeSet::new(),
            configuration,
            wants_typing: reply.wants_typing,
            health: Health::default(),
            pending: Vec::new(),
            started: BTreeSet::new(),
            memory: BTreeMap::new(),
            recent: VecDeque::new(),
        })
    }

    pub fn permissions(&self) -> &[Permission] {
        &self.permissions
    }

    /// Concede i permessi accettati dall'utente. Un errore se il plugin ne chiede altri.
    pub fn grant(&mut self, accepted: &[Permission]) -> Result<(), String> {
        let missing = self
            .permissions
            .iter()
            .find(|wanted| !accepted.contains(wanted));
        if let Some(missing) = missing {
            return Err(format!(
                "chiede un permesso mai accettato: «{}»",
                missing.title()
            ));
        }
        self.granted = self.permissions.iter().copied().collect();
        Ok(())
    }

    /// Resta valido anche quando il plugin è in mano a [`developme_plugin_api::PluginHost`].
    pub fn health(&self) -> Health {
        self.health.clone()
    }

    fn call(&mut self, call: &Call, text: &str, project: Option<PathBuf>) -> Actions {
        let reading = self.granted.contains(&Permission::ReadProject);
        let readable = project.clone().filter(|_| reading);
        (self.instance).allow_reading(readable, self.configuration.clone());
        let start = Instant::now();
        let reply = self.instance.exchange(call, text);
        // Una chiamata successiva senza documento non deve leggere questo progetto.
        self.instance.allow_reading(None, PathBuf::new());
        let reply = match reply {
            Ok(reply) => reply,
            Err(reason) => return Ok(self.fail(reason)),
        };
        self.wants_typing = reply.wants_typing;
        let chained = (reply.result.iter().flatten()).any(actions::calls_back);
        self.recent.push_back((start, start.elapsed(), chained));
        if let Some(reason) = self.excess() {
            return Ok(self.fail(reason));
        }
        match reply.result {
            Ok(actions) => self.checked(actions, project.as_deref()),
            Err(error) => Err(actions::shorten(&error)),
        }
    }

    /// Anche se ogni chiamata è breve, troppe insieme bloccherebbero l'editor.
    fn excess(&mut self) -> Option<String> {
        while (self.recent.front()).is_some_and(|(start, ..)| start.elapsed() > PERIOD) {
            self.recent.pop_front();
        }
        let busy: Duration = self.recent.iter().map(|(_, duration, _)| *duration).sum();
        if busy > MAX_BUSY {
            return Some("rallenta troppo l'editor".into());
        }
        let chained = self.recent.iter().filter(|(.., chained)| *chained).count();
        (chained > MAX_CHAINED).then(|| "continua a chiamare sé stesso senza fermarsi".into())
    }

    /// Disattiva il plugin. Restituisce ciò che serve a fermare i suoi programmi e ad
    /// avvisare l'utente.
    fn fail(&mut self, reason: String) -> Vec<Action> {
        let reason = actions::shorten(&reason);
        self.wants_typing = false;
        let started = std::mem::take(&mut self.started);
        let mut actions: Vec<_> = started.into_iter().map(Action::StopProcess).collect();
        actions.push(Action::SetStatus(None));
        actions.push(Action::SetFileMarks(Vec::new()));
        actions.push(Action::ShowError(format!(
            "{} si è fermato: {reason}. Si riattiva da Impostazioni, Plugin",
            self.manifest.name
        )));
        *self.health.borrow_mut() = Some(reason);
        actions
    }

    fn stopped(&self) -> bool {
        self.health.borrow().is_some()
    }

    /// Una chiamata di cui l'utente si aspetta l'esito.
    fn requested<'a>(
        &mut self,
        document: &DocumentSnapshot,
        call: impl FnOnce(DocumentSnapshot) -> Call<'a>,
    ) -> Actions {
        if self.stopped() {
            let pending = std::mem::take(&mut self.pending);
            return match pending.is_empty() {
                true => Err("si è fermato per un errore: si riattiva da Impostazioni".into()),
                false => Ok(pending),
            };
        }
        if document.text.len() > MAX_DOCUMENT {
            let limit = MAX_DOCUMENT >> 20;
            return Err(format!("il documento aperto supera i {limit} MB"));
        }
        let sent = actions::portable_document(document)
            .ok_or("il percorso contiene caratteri che i plugin esterni non leggono")?;
        self.call(&call(sent), &document.text, document.project.clone())
    }

    /// Una chiamata che l'utente non ha chiesto: se non si può fare, non lo si disturba.
    fn unrequested<'a>(
        &mut self,
        document: &DocumentSnapshot,
        call: impl FnOnce(DocumentSnapshot) -> Call<'a>,
    ) -> Actions {
        if self.stopped() {
            return Ok(std::mem::take(&mut self.pending));
        }
        if document.text.len() > MAX_DOCUMENT || actions::portable_document(document).is_none() {
            return Ok(Vec::new());
        }
        self.requested(document, call)
    }
}

impl Plugin for WasmPlugin {
    fn manifest(&self) -> Manifest {
        self.manifest.clone()
    }

    fn restore(&mut self, memory: &BTreeMap<String, String>) {
        self.memory = memory.clone();
        // Qui non si può rispondere: ciò che c'è da dire aspetta la prossima chiamata.
        self.pending = match self.call(&Call::Restore(Cow::Borrowed(memory)), "", None) {
            Ok(actions) => actions,
            Err(error) => vec![Action::ShowError(format!(
                "{}: {error}",
                self.manifest.name
            ))],
        };
    }

    fn wants_typing(&self) -> bool {
        self.wants_typing
    }

    fn on_typing(&mut self, document: &DocumentSnapshot) -> Actions {
        self.unrequested(document, Call::Typing)
    }

    fn run_command(&mut self, command: &str, document: &DocumentSnapshot) -> Actions {
        let command = Cow::Owned(command.to_owned());
        self.requested(document, |document| Call::Command { command, document })
    }

    fn on_event(&mut self, event: Event, document: &DocumentSnapshot) -> Actions {
        self.unrequested(document, |document| Call::Event { event, document })
    }

    fn on_response(
        &mut self,
        callback: &str,
        response: Response,
        document: &DocumentSnapshot,
    ) -> Actions {
        if matches!(response, Response::Process(_)) {
            self.started.remove(callback);
        }
        if self.stopped() {
            // Arrivano anche dopo che il plugin si è fermato.
            return Ok(std::mem::take(&mut self.pending));
        }
        let callback = Cow::Owned(callback.to_owned());
        self.requested(document, |document| Call::Response {
            callback,
            response,
            document,
        })
    }

    fn on_task(&mut self, text: &str, document: &DocumentSnapshot) -> Actions {
        let stopped = self.stopped();
        let text = Cow::Owned(text.to_owned());
        let result = self.requested(document, |document| Call::Task { text, document });
        if !self.stopped() || result.is_err() {
            return result;
        }
        // Chi ha affidato il compito deve sapere che non è stato accettato.
        self.pending = result.unwrap_or_default();
        let when = if stopped { "era già" } else { "è" };
        Err(format!("il plugin si {when} fermato per un errore"))
    }

    fn on_panel(&mut self, panel: &str, event: PanelEvent, document: &DocumentSnapshot) -> Actions {
        let panel = Cow::Owned(panel.to_owned());
        // Aprire il pannello di un plugin fermo non è una richiesta a cui rispondere.
        if self.stopped() && event == PanelEvent::Shown {
            return Ok(std::mem::take(&mut self.pending));
        }
        self.requested(document, |document| Call::Panel {
            panel,
            event,
            document,
        })
    }
}
