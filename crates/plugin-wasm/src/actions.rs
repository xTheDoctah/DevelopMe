//! Il controllo di ciò che un plugin esterno chiede all'editor.
//!
//! Se una sola azione non va bene si rifiuta l'intera risposta: applicarne metà lascerebbe
//! il lavoro del plugin in uno stato che non ha previsto.

use std::path::{Path, PathBuf};

use developme_plugin_api::{Action, DocumentSnapshot, chat, external::Permission};

use crate::WasmPlugin;

/// Le azioni di una risposta, senza contare le modifiche al testo.
const MAX_ACTIONS: usize = 100;
/// Quanto può far ricordare un plugin, in byte.
const MAX_MEMORY: usize = 256 << 10;
/// Oltre, un pannello rallenterebbe l'editor.
const MAX_ROWS: usize = 10_000;
/// I caratteri di un messaggio o di una riga nella barra di stato.
const MAX_LINE: usize = 500;

/// Se, applicata, l'azione può richiamare subito il plugin.
pub fn calls_back(action: &Action) -> bool {
    matches!(
        action,
        Action::RefreshProject
            | Action::ShowPanel(_)
            | Action::OpenFile(_)
            | Action::WriteFile { .. }
            | Action::StartProcess(_)
            | Action::Assign { .. }
    )
}

pub fn shorten(text: &str) -> String {
    match text.char_indices().nth(MAX_LINE) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

impl WasmPlugin {
    pub(crate) fn checked(
        &mut self,
        actions: Vec<Action>,
        project: Option<&Path>,
    ) -> Result<Vec<Action>, String> {
        let others = actions
            .iter()
            .filter(|action| !matches!(action, Action::Edit { .. }));
        if others.count() > MAX_ACTIONS {
            return Err(format!("ha chiesto più di {MAX_ACTIONS} azioni insieme"));
        }
        let mut memory = self.memory.clone();
        let mut started = self.started.clone();
        let mut accepted = Vec::with_capacity(actions.len());
        for mut action in actions {
            if let Some(needed) = Permission::for_action(&action)
                && !self.granted.contains(&needed)
            {
                return Err(format!(
                    "azione rifiutata, il plugin non ha dichiarato il permesso «{}»",
                    needed.title()
                ));
            }
            self.check_paths(&mut action, project)?;
            match &mut action {
                // Senza il nome sembrerebbero scritti dall'editor.
                Action::ShowMessage(text) | Action::ShowError(text) => {
                    *text = shorten(&format!("{}: {text}", self.manifest.name));
                }
                Action::AskText { title, .. } | Action::Choose { title, .. } => {
                    *title = shorten(&format!("{}: {title}", self.manifest.name));
                }
                Action::SetStatus(Some(text)) => *text = shorten(&text.replace('\n', " ")),
                Action::SetPanel { content, .. } => {
                    if content.rows.len() > MAX_ROWS {
                        return Err(format!("un pannello può avere {MAX_ROWS} righe"));
                    }
                    let parts = content.summary.iter_mut().flat_map(|s| &mut s.parts);
                    // La loro somma deve restare un numero rappresentabile.
                    parts.for_each(|part| part.count = part.count.min(1_000_000_000));
                }
                Action::Remember { key, value } => {
                    match value {
                        Some(value) => memory.insert(key.clone(), value.clone()),
                        None => memory.remove(key),
                    };
                }
                Action::StartProcess(process) => {
                    started.insert(process.callback.clone());
                }
                Action::StopProcess(callback) => {
                    started.remove(callback);
                }
                _ => {}
            }
            accepted.push(action);
        }
        let size: usize = memory
            .iter()
            .map(|(key, value)| key.len() + value.len())
            .sum();
        if size > MAX_MEMORY {
            return Err(format!("vuole ricordare più di {} KB", MAX_MEMORY >> 10));
        }
        (self.memory, self.started) = (memory, started);
        Ok(accepted)
    }

    /// I percorsi devono stare nel progetto. Diventano assoluti.
    fn check_paths(&self, action: &mut Action, project: Option<&Path>) -> Result<(), String> {
        let inside = |path: &mut PathBuf| {
            let project = project.ok_or("serve un progetto aperto")?;
            *path = resolve(project, path, &self.configuration)?;
            Ok::<_, String>(())
        };
        // Cambiare un file nascosto può far eseguire programmi: gli hook di git, le
        // configurazioni di `.devme`...
        let ordinary = |path: &mut PathBuf| {
            inside(path)?;
            let hidden = !chat::is_ordinary(project.unwrap_or(Path::new("")), path);
            if hidden && !self.granted.contains(&Permission::RunPrograms) {
                let path = chat::shown(path, project);
                return Err(format!("azione rifiutata, il file è nascosto: {path}"));
            }
            Ok(())
        };
        match action {
            // Aperto un file, il plugin potrebbe cambiarlo con `Action::Edit`.
            Action::OpenFile(path)
            | Action::WriteFile { path, .. }
            | Action::CompareFile { path, .. }
            | Action::MergeFile { path, .. } => ordinary(path),
            Action::RecordHistory { paths, .. } => paths.iter_mut().try_for_each(inside),
            // Dal menu di una riga si rinominano ed eliminano file.
            Action::SetPanel { content, .. } => {
                let files = content.rows.iter_mut().filter_map(|row| row.file.as_mut());
                files.into_iter().try_for_each(inside)
            }
            // I contrassegni colorano solo ciò che è già nell'albero.
            _ => Ok(()),
        }
    }
}

/// Il percorso di un file del progetto, scritto a partire dalla cartella com'è aperta
/// nell'editor. Un errore se, seguiti i collegamenti, sta fuori o in `forbidden`.
pub fn resolve(project: &Path, path: &Path, forbidden: &Path) -> Result<PathBuf, String> {
    let refused = || format!("percorso fuori dal progetto: {}", path.display());
    let sent = PathBuf::from(portable(&project.to_string_lossy(), cfg!(windows)));
    let relative = path
        .strip_prefix(project)
        .or_else(|_| path.strip_prefix(&sent))
        .unwrap_or(path);
    let full = project.join(relative);
    let real = chat::inside(project, &full).ok_or_else(refused)?;
    if let Ok(forbidden) = std::fs::canonicalize(forbidden)
        && real.starts_with(forbidden)
    {
        return Err("la configurazione di Fucina non è accessibile ai plugin".into());
    }
    Ok(full)
}

/// Il documento da mandare al modulo, senza il testo. I percorsi si dividono sempre con `/`,
/// anche se l'editor è su Windows. `None` se il modulo non li potrebbe leggere.
pub fn portable_document(document: &DocumentSnapshot) -> Option<DocumentSnapshot> {
    let path = |path: &Option<PathBuf>| match path {
        Some(path) => Some(Some(portable(path.to_str()?, cfg!(windows)).into())),
        None => Some(None),
    };
    Some(DocumentSnapshot {
        path: path(&document.path)?,
        text: String::new(),
        selection: document.selection.clone(),
        project: path(&document.project)?,
        unsaved_files: document.unsaved_files,
    })
}

/// `\\?\C:\a\b` diventa `C:/a/b`.
fn portable(path: &str, windows: bool) -> String {
    if !windows {
        return path.to_owned();
    }
    let path = match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_owned(),
    };
    path.replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_paths_become_portable() {
        assert_eq!(portable(r"\\?\C:\a\b.txt", true), "C:/a/b.txt");
        assert_eq!(portable(r"\\?\UNC\server\x", true), "//server/x");
        assert_eq!(portable(r"C:\a", true), "C:/a");
        assert_eq!(portable(r"/strano\nome", false), r"/strano\nome");
    }
}
