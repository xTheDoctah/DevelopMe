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
pub const API_VERSION: u32 = 1;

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
}

/// Il documento al momento della chiamata. Gli offset sono in byte UTF-8.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentSnapshot {
    pub path: Option<PathBuf>,
    pub text: String,
    pub selection: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    DocumentOpened,
    /// Le modifiche restituite finiscono nel file salvato.
    DocumentWillSave,
    DocumentSaved,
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
}
