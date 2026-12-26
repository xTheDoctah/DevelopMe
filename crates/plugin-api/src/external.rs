//! Ciò che si scambiano l'editor e un plugin esterno, compilato in un file `.wasm`.
//!
//! Il modulo riceve una [`Call`] e restituisce una [`Reply`], entrambe in JSON. Il testo del
//! documento, che può essere lungo, segue il JSON così com'è. Gli autori non se ne occupano:
//! lo fa `export_plugin!` nel crate `developme-plugin-sdk`.

use std::{borrow::Cow, collections::BTreeMap};

use serde::{Deserialize, Serialize};

use crate::{Action, DocumentSnapshot, Event, Manifest, PanelEvent, Response};

/// Ciò che un plugin esterno può fare solo se l'utente lo accetta. I plugin inclusi non ne
/// hanno bisogno.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Permission {
    /// `read_file` del crate SDK e [`Action::OpenFile`].
    ReadProject,
    /// [`Action::Edit`].
    EditDocument,
    /// [`Action::WriteFile`], [`Action::CompareFile`], [`Action::MergeFile`] e
    /// [`Action::RecordHistory`].
    WriteProject,
    /// [`Action::Assign`].
    Assign,
    /// [`Action::RunProcess`], [`Action::StartProcess`], [`Action::WriteProcess`],
    /// [`Action::StopProcess`] e [`Action::RunInConsole`].
    RunPrograms,
}

impl Permission {
    pub fn title(self) -> &'static str {
        match self {
            Self::ReadProject => "Leggere i file del progetto",
            Self::EditDocument => "Modificare il documento aperto",
            Self::WriteProject => "Scrivere i file del progetto",
            Self::Assign => "Affidare compiti agli assistenti",
            Self::RunPrograms => "Eseguire programmi",
        }
    }

    /// Cosa comporta, per chi deve decidere se accettarlo.
    pub fn explanation(self) -> &'static str {
        match self {
            Self::ReadProject => "Tutti, anche quelli nascosti come .env. Non quelli fuori.",
            Self::EditDocument => {
                "Anche mentre lo salvi, e anche se il file sta fuori dal progetto."
            }
            Self::WriteProject => {
                "Può crearli e sostituirli senza chiedere, tranne quelli nascosti come .git. \
                 Prima, se è attiva, ne va una copia nella cronologia locale. Uno script che poi \
                 esegui può fare qualsiasi cosa."
            }
            Self::Assign => {
                "Scrive a Claude o al modello locale al posto tuo, e può consumare il tuo \
                 abbonamento."
            }
            Self::RunPrograms => {
                "Equivale a poter fare qualsiasi cosa al posto tuo: leggere, cambiare o \
                 cancellare ogni tuo file e usare la rete. Gli altri limiti non valgono più. \
                 Accetta solo se ti fidi dell'autore."
            }
        }
    }

    /// Il permesso che serve per un'azione, se ne serve uno. Senza un caso generico: chi
    /// aggiunge un'azione deve decidere.
    pub fn for_action(action: &Action) -> Option<Self> {
        match action {
            Action::Edit { .. } => Some(Self::EditDocument),
            // Il testo del file aperto arriva poi al plugin.
            Action::OpenFile(_) => Some(Self::ReadProject),
            // Ciò che propone il plugin può finire nel file.
            Action::CompareFile { .. }
            | Action::MergeFile { .. }
            | Action::WriteFile { .. }
            | Action::RecordHistory { .. } => Some(Self::WriteProject),
            Action::RunProcess(_)
            | Action::StartProcess(_)
            | Action::WriteProcess { .. }
            | Action::StopProcess(_)
            | Action::RunInConsole { .. } => Some(Self::RunPrograms),
            Action::Assign { .. } => Some(Self::Assign),
            Action::ShowMessage(_)
            | Action::ShowError(_)
            | Action::SetStatus(_)
            | Action::SetFileMarks(_)
            | Action::OpenText { .. }
            | Action::SetPanel { .. }
            | Action::ShowPanel(_)
            | Action::ClearPanelInput(_)
            | Action::ReloadFiles
            | Action::Suggest(_)
            | Action::Remember { .. }
            | Action::RefreshProject
            | Action::AskText { .. }
            | Action::Choose { .. } => None,
        }
    }
}

/// Una chiamata a un metodo di [`crate::Plugin`]. Nel JSON il testo del documento è vuoto.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Call<'a> {
    /// La prima: chi è il plugin e quali permessi vuole.
    Describe,
    Restore(Cow<'a, BTreeMap<String, String>>),
    Typing(DocumentSnapshot),
    Command {
        command: Cow<'a, str>,
        document: DocumentSnapshot,
    },
    Event {
        event: Event,
        document: DocumentSnapshot,
    },
    Response {
        callback: Cow<'a, str>,
        response: Response,
        document: DocumentSnapshot,
    },
    Task {
        text: Cow<'a, str>,
        document: DocumentSnapshot,
    },
    Panel {
        panel: Cow<'a, str>,
        event: PanelEvent,
        document: DocumentSnapshot,
    },
}

impl Call<'_> {
    pub fn document_mut(&mut self) -> Option<&mut DocumentSnapshot> {
        match self {
            Self::Describe | Self::Restore(_) => None,
            Self::Typing(document)
            | Self::Command { document, .. }
            | Self::Event { document, .. }
            | Self::Response { document, .. }
            | Self::Task { document, .. }
            | Self::Panel { document, .. } => Some(document),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reply {
    /// Presente solo dopo [`Call::Describe`].
    pub description: Option<Description>,
    pub result: Result<Vec<Action>, String>,
    /// [`crate::Plugin::wants_typing`] dopo la chiamata.
    pub wants_typing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Description {
    pub manifest: Manifest,
    pub permissions: Vec<Permission>,
}
