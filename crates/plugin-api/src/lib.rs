//! Contratto tra l'editor e i plugin.
//!
//! Un plugin riceve dati e restituisce [`Action`]: non tocca mai lo stato dell'editor.
//! Tutto ciò che attraversa il confine è serializzabile, quindi un futuro caricatore
//! WASM potrà implementare [`Plugin`] senza cambiare il resto.

mod host;

use std::{ops::Range, path::PathBuf};

use serde::{Deserialize, Serialize};

pub use host::{PluginHost, RegisterError};

/// Aumenta a ogni modifica incompatibile di questo crate.
pub const API_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub api_version: u32,
    /// Identificatore stabile, per esempio `text-tools`.
    pub id: String,
    pub name: String,
    pub version: String,
    pub commands: Vec<Command>,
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
    /// Testo fisso del plugin nella barra di stato. `None` lo toglie.
    SetStatus(Option<String>),
    /// Sostituisce i contrassegni del plugin nell'albero dei file.
    SetFileMarks(Vec<FileMark>),
    /// Apre un testo in una scheda non legata a un file.
    OpenText {
        title: String,
        text: String,
    },
    /// Rilegge dal disco i file aperti che non hanno modifiche.
    ReloadFiles,
    /// Esegue un programma in background, poi chiama `on_response` con
    /// [`Response::Process`].
    RunProcess(Process),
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
}
