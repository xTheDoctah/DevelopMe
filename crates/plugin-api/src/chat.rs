//! Una conversazione dentro un pannello, e ciò che serve ai plugin che la offrono.

use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{DocumentSnapshot, PanelButton};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chat {
    pub entries: Vec<ChatEntry>,
    /// Cosa sta succedendo. `None` se tocca all'utente.
    pub busy: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatKind {
    User,
    #[default]
    Assistant,
    /// Qualcosa che l'assistente ha fatto.
    Tool,
    /// Una domanda a cui rispondere con i pulsanti.
    Question,
    Error,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatEntry {
    pub kind: ChatKind,
    /// Una riga sopra il testo. Può essere vuota.
    pub title: String,
    /// Markdown semplice: titoli, elenchi, grassetto e codice.
    pub text: String,
    /// Premuti, arrivano come gli altri pulsanti del pannello.
    pub buttons: Vec<PanelButton>,
}

impl ChatEntry {
    pub fn new(kind: ChatKind, title: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind,
            title: title.into(),
            text: text.into(),
            buttons: Vec::new(),
        }
    }
}

/// Cosa sta guardando l'utente: una riga da mostrargli e la descrizione per il modello.
pub fn context(document: &DocumentSnapshot) -> Option<(String, String)> {
    /// Oltre, bastano i numeri di riga: il file si può leggere.
    const LIMIT: usize = 6000;
    let project = document.project.as_deref();
    let text = &document.text;
    let selection = &document.selection;
    let selected = text.get(selection.clone()).unwrap_or_default();
    let name = match &document.path {
        Some(path) => shown(path, project),
        // Un testo mai salvato si può solo allegare.
        None if selected.is_empty() => return None,
        None => "testo non salvato".into(),
    };
    if selected.is_empty() {
        let line = line_of(text, selection.start);
        let about = format!("Open file: {name}, cursor on line {line}.");
        return Some((name, about));
    }
    // Una selezione che finisce a inizio riga non comprende quella riga.
    let last = selection.start + selected.trim_end_matches('\n').len();
    let (first, last) = (line_of(text, selection.start), line_of(text, last));
    let title = format!("{name}:{first}-{last}");
    let mut about = format!("Open file: {name}. Selected lines {first}-{last}");
    if selected.len() <= LIMIT || document.path.is_none() {
        about += &format!(":\n{}", fenced("", selected));
    }
    Some((title, about))
}

fn line_of(text: &str, offset: usize) -> usize {
    text.get(..offset).unwrap_or(text).matches('\n').count() + 1
}

/// Un percorso come lo legge l'utente: relativo al progetto, se ci sta dentro.
pub fn shown(path: &Path, project: Option<&Path>) -> String {
    let inside = project.and_then(|project| path.strip_prefix(project).ok());
    inside.unwrap_or(path).display().to_string()
}

/// Un blocco di codice Markdown, che può contenerne altri.
pub fn fenced(language: &str, code: &str) -> String {
    let mut fence = "```".to_owned();
    while code.contains(&fence) {
        fence.push('`');
    }
    let code = code.strip_suffix('\n').unwrap_or(code);
    format!("{fence}{language}\n{code}\n{fence}")
}

/// Una modifica da far vedere prima di accettarla.
pub fn change(old: &str, new: &str) -> String {
    let lines = |sign: char, text: &str| -> String {
        text.lines().map(|line| format!("{sign}{line}\n")).collect()
    };
    fenced("diff", &(lines('-', old) + &lines('+', new)))
}

/// Il percorso vero di un file del progetto, che può non esistere ancora. `None` se,
/// seguiti i collegamenti, finisce fuori.
pub fn inside(project: &Path, path: &Path) -> Option<PathBuf> {
    let project = fs::canonicalize(project).ok()?;
    let path = project.join(path);
    let mut existing = path.as_path();
    let mut missing = Vec::new();
    // Un collegamento rotto conta come esistente: scriverci creerebbe un file altrove.
    while fs::symlink_metadata(existing).is_err() {
        match existing.components().next_back()? {
            Component::Normal(name) => missing.push(name.to_owned()),
            _ => return None,
        }
        existing = existing.parent()?;
    }
    let mut real = fs::canonicalize(existing).ok()?;
    real.extend(missing.iter().rev());
    real.starts_with(&project).then_some(real)
}

/// Un file del progetto che si può cambiare senza chiedere ogni volta. Quelli nascosti
/// (`.git`, `.claude`, `.devme`...) no: possono far eseguire comandi.
pub fn is_ordinary(project: &Path, path: &Path) -> bool {
    let Some(real) = inside(project, path) else {
        return false;
    };
    let project = fs::canonicalize(project).unwrap_or_default();
    real.strip_prefix(&project).is_ok_and(|path| {
        path.components()
            .all(|part| !part.as_os_str().to_string_lossy().starts_with('.'))
    })
}
