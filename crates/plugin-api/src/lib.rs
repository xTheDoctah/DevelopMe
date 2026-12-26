//! Contratto tra l'editor e i plugin.
//!
//! Un plugin riceve dati e restituisce [`Action`]: non tocca mai lo stato dell'editor.
//! Tutto ciò che attraversa il confine è serializzabile: lo stesso codice può essere
//! compilato con l'editor oppure in un file `.wasm`, da installare a parte (vedi [`external`]).

pub mod chat;
pub mod external;
mod host;

use std::{collections::BTreeMap, ops::Range, path::PathBuf};

use serde::{Deserialize, Serialize};

pub use chat::{Chat, ChatEntry, ChatKind};
pub use host::{PluginHost, RegisterError};

/// Aumenta a ogni modifica incompatibile di questo crate.
pub const API_VERSION: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub api_version: u32,
    /// Identificatore stabile, per esempio `text-tools`.
    pub id: String,
    pub name: String,
    pub version: String,
    /// Il plugin ha un menu suo nella barra, con il suo nome. Senza, i comandi si trovano
    /// nella palette.
    pub menu: bool,
    pub commands: Vec<Command>,
    pub panels: Vec<Panel>,
}

/// Un pannello agganciato a un lato della finestra.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Panel {
    /// Unico dentro il plugin.
    pub id: String,
    pub title: String,
    /// Sorgente SVG. Conta solo la forma: il colore lo dà il tema.
    pub icon: String,
    /// Posizione iniziale. L'utente può spostarlo.
    pub side: DockSide,
    /// Scorciatoia che lo mostra o lo nasconde.
    pub default_keys: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DockSide {
    Left,
    Right,
    Bottom,
}

/// Cosa mostra un pannello. Lo disegna l'editor, con il tema dell'utente.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelContent {
    /// Un riepilogo sopra le righe.
    pub summary: Option<Summary>,
    pub rows: Vec<PanelRow>,
    /// Testo mostrato se non ci sono righe.
    pub empty: String,
    /// Etichetta del campo di testo, se serve.
    pub input: Option<String>,
    /// Ctrl+Invio nel campo di testo equivale al primo.
    pub buttons: Vec<PanelButton>,
    /// Una conversazione al posto delle righe. Invio nel campo di testo equivale al primo
    /// pulsante, Maiusc+Invio va a capo.
    pub chat: Option<Chat>,
}

/// Quanti elementi ci sono in ogni stato: un numero per parte e una barra in proporzione.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub title: String,
    pub parts: Vec<SummaryPart>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SummaryPart {
    pub label: String,
    pub count: usize,
    pub mark: Option<MarkKind>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelRow {
    /// Identifica la riga negli eventi.
    pub value: String,
    pub title: String,
    pub detail: String,
    pub mark: Option<MarkKind>,
    /// Se presente la riga ha una casella, con questo valore iniziale.
    pub checked: Option<bool>,
    /// Il file che rappresenta, per il menu del clic destro.
    pub file: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelButton {
    pub value: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PanelEvent {
    /// Il pannello è appena diventato visibile.
    Shown,
    RowActivated(String),
    ButtonPressed {
        button: String,
        /// Contenuto del campo di testo.
        input: String,
        /// Valori delle righe con la casella attiva.
        checked: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    /// Unico dentro il plugin.
    pub id: String,
    /// Testo mostrato nella palette.
    pub title: String,
    /// Per esempio `secondary-k`, dove `secondary` vale cmd su macOS e ctrl altrove.
    /// L'utente può cambiarla.
    pub default_keys: Option<String>,
    /// Compare nel menu del clic destro di file e cartelle, se il plugin ha un testo
    /// nella barra di stato. `path` è allora il file scelto, e `text` può essere vuoto.
    pub for_files: bool,
}

/// Il documento al momento della chiamata. Gli offset sono in byte UTF-8.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentSnapshot {
    pub path: Option<PathBuf>,
    pub text: String,
    pub selection: Range<usize>,
    /// Cartella del progetto aperto.
    pub project: Option<PathBuf>,
    /// File aperti con modifiche non ancora salvate.
    pub unsaved_files: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    DocumentOpened,
    /// Le modifiche restituite finiscono nel file salvato.
    DocumentWillSave,
    DocumentSaved,
    /// È stata aperta o chiusa una cartella.
    ProjectChanged,
    /// L'utente è tornato sull'editor: i file possono essere cambiati da fuori.
    WindowActivated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    /// Tutte le `Edit` di una risposta formano un solo passo di annullamento e si
    /// riferiscono al testo dello snapshot. Non possono sovrapporsi.
    Edit {
        range: Range<usize>,
        text: String,
    },
    ShowMessage(String),
    /// Come un errore restituito dal plugin, ma insieme ad altre azioni.
    ShowError(String),
    /// Testo fisso del plugin nella barra di stato. `None` lo toglie.
    SetStatus(Option<String>),
    /// Sostituisce i contrassegni del plugin nell'albero dei file.
    SetFileMarks(Vec<FileMark>),
    /// Apre un testo in una scheda non legata a un file.
    OpenText {
        title: String,
        text: String,
    },
    OpenFile(PathBuf),
    /// Affianca una versione precedente al file com'è ora. Da lì l'utente può riportare
    /// indietro le singole modifiche.
    CompareFile {
        path: PathBuf,
        old_title: String,
        old: String,
    },
    /// Fa risolvere un conflitto. Salvato il risultato nel file, chiama `on_response`
    /// con [`Response::Text`] vuoto.
    MergeFile {
        path: PathBuf,
        base: String,
        ours: String,
        ours_title: String,
        theirs: String,
        theirs_title: String,
        callback: String,
    },
    SetPanel {
        panel: String,
        content: PanelContent,
    },
    /// Apre un pannello e porta il cursore nel suo campo di testo.
    ShowPanel(String),
    ClearPanelInput(String),
    /// Conserva i file nella cronologia locale, prima di un'azione che li cambierà.
    RecordHistory {
        paths: Vec<PathBuf>,
        label: String,
    },
    /// Rilegge dal disco i file aperti che non hanno modifiche.
    ReloadFiles,
    /// Esegue un programma in background, poi chiama `on_response` con
    /// [`Response::Process`].
    RunProcess(Process),
    /// Avvia un programma con cui dialogare. Ciò che scrive arriva a `on_response` come
    /// [`Response::Lines`], la fine come [`Response::Process`] con `stdout` vuoto.
    /// `callback` lo identifica: se ce n'è già uno uguale, lo sostituisce. Se `input` non
    /// è vuoto il programma riceve quello e poi l'ingresso si chiude.
    StartProcess(Process),
    /// Scrive nell'ingresso di un programma avviato con [`Action::StartProcess`].
    WriteProcess {
        callback: String,
        text: String,
    },
    /// Ferma un programma avviato con [`Action::StartProcess`]. Non arrivano altre risposte.
    StopProcess(String),
    /// Scrive un file, dopo averne messo la versione attuale nella cronologia locale. Poi
    /// chiama `on_response` con [`Response::Process`].
    WriteFile {
        path: PathBuf,
        text: String,
        label: String,
        callback: String,
    },
    /// Affida un compito a un altro plugin, che lo riceve in [`Plugin::on_task`]. Poi chiama
    /// `on_response` con [`Response::Process`], che dice solo se il compito è stato
    /// accettato: se no, il motivo è in `stderr`.
    Assign {
        /// L'identificatore del plugin.
        assistant: String,
        text: String,
        callback: String,
    },
    /// Propone un testo da inserire dove l'utente sta scrivendo. Risponde all'ultimo
    /// [`Plugin::on_typing`]: se intanto il testo è cambiato, si ignora.
    Suggest(String),
    /// Conserva un valore tra un avvio e l'altro. `None` lo toglie.
    Remember {
        key: String,
        value: Option<String>,
    },
    /// Il plugin ha cambiato i file del progetto: li rilegge e avvisa gli altri plugin con
    /// [`Event::WindowActivated`].
    RefreshProject,
    /// Esegue un programma mostrandone l'output nel pannello Esecuzione. Alla fine, se
    /// `callback` non è vuoto, chiama `on_response`: l'output resta solo nel pannello.
    RunInConsole {
        title: String,
        process: Process,
    },
    /// Chiede un testo. Se l'utente conferma, chiama `on_response` con [`Response::Text`].
    AskText {
        title: String,
        multiline: bool,
        callback: String,
    },
    /// Chiede di scegliere. Se l'utente sceglie, `on_response` riceve il `value`.
    Choose {
        title: String,
        choices: Vec<Choice>,
        callback: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMark {
    pub path: PathBuf,
    pub kind: MarkKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MarkKind {
    Added,
    Modified,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub value: String,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Process {
    pub program: String,
    pub arguments: Vec<String>,
    pub directory: PathBuf,
    pub environment: Vec<(String, String)>,
    pub input: String,
    /// Ripassato a `on_response` per riconoscere la risposta.
    pub callback: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Process(ProcessOutput),
    Text(String),
    /// Le righe arrivate dall'ultima volta, da un programma avviato con
    /// [`Action::StartProcess`].
    Lines(Vec<String>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessOutput {
    /// Falso anche se il programma non si è potuto avviare: il motivo è in `stderr`.
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

pub trait Plugin {
    fn manifest(&self) -> Manifest;

    /// Ciò che il plugin aveva conservato con [`Action::Remember`]. Si chiama all'avvio.
    fn restore(&mut self, _memory: &BTreeMap<String, String>) {}

    /// Se chiamare [`Plugin::on_typing`]. Copiare il documento ha un costo.
    fn wants_typing(&self) -> bool {
        false
    }

    /// L'utente ha scritto nel codice e poi si è fermato un attimo.
    fn on_typing(&mut self, _document: &DocumentSnapshot) -> Result<Vec<Action>, String> {
        Ok(Vec::new())
    }

    fn run_command(
        &mut self,
        command: &str,
        document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String>;

    fn on_event(
        &mut self,
        _event: Event,
        _document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        Ok(Vec::new())
    }

    /// Risposta a un'azione che aveva un `callback`.
    fn on_response(
        &mut self,
        _callback: &str,
        _response: Response,
        _document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        Ok(Vec::new())
    }

    /// Un compito affidato da un altro plugin con [`Action::Assign`]. Un errore lo rifiuta.
    fn on_task(
        &mut self,
        _text: &str,
        _document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        Err("non accetta compiti".into())
    }

    fn on_panel(
        &mut self,
        _panel: &str,
        _event: PanelEvent,
        _document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        Ok(Vec::new())
    }
}
