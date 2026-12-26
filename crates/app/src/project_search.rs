//! Cerca e sostituisce nei file del progetto. Qui non c'è interfaccia: tutto gira in
//! background.

use std::{
    collections::{BTreeSet, HashMap},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    path::{Path, PathBuf},
};

use async_channel::Sender;
use developme_core::{Document, Query, Replacement, TextEdit, read_file};

use crate::{
    file_tree::walk,
    local_history::{LocalHistory, MAX_FILE},
};

/// Risultati mostrati. Oltre, si invita a restringere la ricerca.
pub const MAX_RESULTS: usize = 5_000;
pub const LABEL: &str = "Prima di una sostituzione";

/// I file in cui cercare.
pub struct Scope {
    pub root: PathBuf,
    /// Un solo file, invece di tutto il progetto.
    pub only: Option<PathBuf>,
    /// I file aperti con modifiche non salvate, per percorso vero, con il testo dell'editor.
    pub unsaved: HashMap<PathBuf, String>,
}

/// Il percorso senza collegamenti, anche di un file non ancora salvato.
pub fn real_path(path: &Path) -> PathBuf {
    let folder = |path: &Path| {
        Some(
            fs::canonicalize(path.parent()?)
                .ok()?
                .join(path.file_name()?),
        )
    };
    (fs::canonicalize(path).ok())
        .or_else(|| folder(path))
        .unwrap_or_else(|| path.to_owned())
}

impl Scope {
    /// Passa a `visit` ogni file di testo finché risponde vero. Restituisce quanti ne ha
    /// saltati perché troppo grandi.
    fn visit(self, mut visit: impl FnMut(&Path, String) -> bool) -> usize {
        let real_root = real_path(&self.root);
        let mut large = 0;
        let mut unsaved = self.unsaved;
        let mut read = |path: &Path| {
            // I collegamenti non si seguono: basta il percorso vero della radice.
            let real = match path.strip_prefix(&self.root) {
                Ok(relative) => real_root.join(relative),
                Err(_) => real_path(path),
            };
            let open = unsaved.remove(&real);
            let size = match &open {
                Some(text) => text.len() as u64,
                None => fs::metadata(path).map_or(0, |found| found.len()),
            };
            if size > MAX_FILE as u64 {
                large += 1;
                return None;
            }
            open.or_else(|| read_file(path).ok().flatten())
        };
        let files: Box<dyn Iterator<Item = PathBuf>> = match self.only {
            Some(path) => Box::new(std::iter::once(path)),
            None => Box::new(walk(&self.root)),
        };
        let mut stopped = false;
        for path in files {
            if let Some(text) = read(&path)
                && !visit(&path, text)
            {
                stopped = true;
                break;
            }
        }
        // I file nuovi, mai salvati, non sono ancora nella cartella. Gli altri rimasti sono
        // ignorati da git.
        let mut new: Vec<_> = unsaved
            .into_iter()
            .filter_map(|(path, text)| {
                let path = self.root.join(path.strip_prefix(&real_root).ok()?);
                (!path.exists()).then_some((path, text))
            })
            .collect();
        new.sort();
        for (path, text) in new {
            if stopped || !visit(&path, text) {
                break;
            }
        }
        large
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub range: Range<usize>,
    /// A partire da 1.
    pub line: usize,
    /// Il testo trovato, per riconoscerlo se il file cambia.
    pub text: String,
    /// Parte della riga, con la posizione del testo trovato.
    pub preview: String,
    pub highlight: Range<usize>,
}

pub enum Progress {
    File(PathBuf, Vec<Hit>),
    Finished { truncated: bool, large: usize },
}

/// Manda i risultati un file alla volta. Smette se nessuno li ascolta più.
pub fn search(query: &Query, scope: Scope, sender: &Sender<Progress>) {
    let mut left = MAX_RESULTS;
    let mut truncated = false;
    let cancelled = || sender.is_closed();
    let large = scope.visit(|path, text| {
        let found = query.find(&text, left, &cancelled);
        left -= found.ranges.len();
        truncated = found.truncated;
        if !found.ranges.is_empty() {
            let hits = hits(&text, found.ranges);
            sender.try_send(Progress::File(path.to_owned(), hits)).ok();
        }
        !truncated && !cancelled()
    });
    (sender.try_send(Progress::Finished { truncated, large })).ok();
}

fn hits(text: &str, ranges: Vec<Range<usize>>) -> Vec<Hit> {
    let (mut line, mut counted) = (1, 0);
    ranges
        .into_iter()
        .map(|range| {
            line += text[counted..range.start].matches('\n').count();
            counted = range.start;
            let (preview, highlight) = preview(text, &range);
            Hit {
                line,
                text: text[range.clone()].to_owned(),
                range,
                preview,
                highlight,
            }
        })
        .collect()
}

/// La riga intorno a un'occorrenza. Di una riga lunghissima, solo il tratto vicino.
fn preview(text: &str, range: &Range<usize>) -> (String, Range<usize>) {
    const BEFORE: usize = 60;
    const AFTER: usize = 240;
    let mut from = text.floor_char_boundary(range.start.saturating_sub(BEFORE));
    let before = &text[from..range.start];
    let line = before.rfind('\n').map(|at| from + at + 1);
    let cut = line.is_none() && from > 0;
    if !cut {
        from = line.unwrap_or(from);
        let before = &text[from..range.start];
        from += before.len() - before.trim_start().len();
    }
    let mut to = text.floor_char_boundary(range.start.saturating_add(AFTER));
    if let Some(end) = text[range.start..to].find('\n') {
        to = range.start + end;
    }
    let mut shown = String::from(if cut { "…" } else { "" });
    let start = shown.len() + range.start - from;
    // Tab e altri controlli occupano un byte come lo spazio.
    let part = text[from..to].chars();
    shown.extend(part.map(|ch| if ch.is_ascii_control() { ' ' } else { ch }));
    let end = start + range.end.min(to) - range.start;
    (shown, start..end)
}

// --- Sostituzione ---

fn fingerprint(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Cosa sostituire in un file.
#[derive(Debug, Clone)]
pub enum Target {
    /// Tutto, se il testo è quello su cui l'utente ha deciso.
    Whole {
        fingerprint: u64,
    },
    One {
        range: Range<usize>,
        text: String,
    },
}

/// Cosa cambierebbe sostituendo tutto. Comprende anche ciò che la ricerca non ha mostrato
/// perché oltre il limite.
#[derive(Default)]
pub struct Plan {
    pub files: Vec<(PathBuf, Target)>,
    pub count: usize,
    /// I testi diversi tra loro che verrebbero sostituiti.
    pub texts: BTreeSet<String>,
    pub large: usize,
}

pub fn plan(
    query: &Query,
    replacement: &Replacement,
    scope: Scope,
    cancelled: &dyn Fn() -> bool,
) -> Plan {
    let mut plan = Plan::default();
    let large = scope.visit(|path, text| {
        let edits = edits(query, replacement, &text);
        if !edits.is_empty() {
            plan.count += edits.len();
            let texts = edits.into_iter().map(|edit| text[edit.range].to_owned());
            plan.texts.extend(texts);
            let fingerprint = fingerprint(&text);
            let target = Target::Whole { fingerprint };
            plan.files.push((path.to_owned(), target));
        }
        !cancelled()
    });
    Plan { large, ..plan }
}

/// Senza quelle che lascerebbero il testo com'è.
fn edits(query: &Query, replacement: &Replacement, text: &str) -> Vec<TextEdit> {
    let mut edits = query.edits(text, replacement);
    edits.retain(|edit| text[edit.range.clone()] != edit.text);
    edits
}

impl Target {
    /// Le modifiche al testo di adesso, mai a posizioni vecchie.
    pub fn edits(
        &self,
        query: &Query,
        replacement: &Replacement,
        text: &str,
    ) -> Result<Vec<TextEdit>, String> {
        let edits = match self {
            Self::Whole { fingerprint: known } => {
                (*known == fingerprint(text)).then(|| edits(query, replacement, text))
            }
            Self::One { range, text: found } => (text.get(range.clone()) == Some(found))
                .then(|| query.edit(text, range.clone(), replacement))
                .flatten()
                .map(|edit| vec![edit]),
        };
        edits.ok_or_else(|| "è cambiato dopo la ricerca, saltato".into())
    }
}

/// Com'è andata, file per file.
#[derive(Debug, Default)]
pub struct Outcome {
    pub count: usize,
    pub files: usize,
    pub problems: Vec<(PathBuf, String)>,
}

impl Outcome {
    /// Un errore su un file non ferma gli altri.
    pub fn add(&mut self, path: &Path, result: Result<usize, String>) {
        match result {
            Ok(count) => {
                self.count += count;
                self.files += 1;
            }
            Err(error) => self.problems.push((path.to_owned(), error)),
        }
    }
}

/// Sostituisce in un file non aperto. Fine riga e permessi restano gli stessi. Se la
/// versione di prima non si riesce a conservare, il file non si tocca.
pub fn replace_on_disk(
    path: &Path,
    target: &Target,
    query: &Query,
    replacement: &Replacement,
    history: Option<&LocalHistory>,
) -> Result<usize, String> {
    let mut document = Document::open(path).map_err(|error| error.to_string())?;
    let text = document.text();
    let edits = target.edits(query, replacement, &text)?;
    let count = edits.len();
    if let Some(history) = history {
        (history.record(path, &text, LABEL))
            .map_err(|error| format!("cronologia locale: {error}"))?;
    }
    (document.apply_edits(edits)).map_err(|error| error.to_string())?;
    // Tra la lettura e la scrittura un altro programma può averlo cambiato.
    if document.changed_on_disk() {
        return Err("è cambiato dopo la ricerca, saltato".into());
    }
    document.save_to(path).map_err(|error| error.to_string())?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_show_the_line_around_the_match() {
        let show = |text: &str, range: Range<usize>| {
            let (shown, highlight) = preview(text, &range);
            assert!(shown.get(highlight.clone()).is_some());
            (shown[highlight].to_owned(), shown)
        };
        let (found, line) = show("uno\n\t\tè\tdue\ntre", 6..13);
        assert_eq!((found.as_str(), line.as_str()), ("è due", "è due"));
        // Su più righe si vede la prima; in una riga lunga, il tratto vicino.
        assert_eq!(show("a\nb", 0..3).1, "a");
        let long = "è".repeat(5_000);
        let (found, line) = show(&long, 6_000..6_002);
        assert_eq!(found, "è");
        assert!(line.starts_with('…') && line.len() < 400);
    }

    #[test]
    fn lines_are_counted_from_one() {
        let found = hits("a\nb a\r\na", vec![0..1, 4..5, 7..8]);
        let lines: Vec<_> = found.iter().map(|hit| hit.line).collect();
        assert_eq!(lines, [1, 2, 3]);
    }
}
