//! Cronologia locale: copie dei file di testo, indipendenti da git.
//!
//! Ogni file ha una cartella con un indice e una copia per versione. Sta fuori dal
//! progetto e la può leggere solo l'utente, perché può contenere segreti.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use developme_core::{Document, write_file};
use serde::{Deserialize, Serialize};

/// I file più grandi non si conservano.
pub const MAX_FILE: usize = 2 * 1024 * 1024;
const MAX_TOTAL: usize = 20 * 1024 * 1024;
const MAX_VERSIONS: usize = 100;
const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// I salvataggi automatici ravvicinati formano una versione sola.
const BURST: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Version {
    /// Millisecondi dal 1970. Unico nel file, dà il nome alla copia.
    pub id: u64,
    pub label: String,
    size: usize,
    /// Un salvataggio normale, che il prossimo può sostituire.
    #[serde(default)]
    routine: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    path: PathBuf,
    versions: Vec<Version>,
}

#[derive(Clone)]
pub struct LocalHistory {
    directory: PathBuf,
}

fn now() -> u64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.unwrap_or_default().as_millis() as u64
}

/// Impronta FNV-1a: deve restare la stessa tra una versione e l'altra dell'editor.
fn key(path: &Path) -> String {
    // Su Windows lo stesso percorso si può scrivere con `/` o con `\`.
    let path: PathBuf = path.components().collect();
    let hash = path
        .to_string_lossy()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("{hash:016x}")
}

impl LocalHistory {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    fn folder(&self, path: &Path) -> PathBuf {
        self.directory.join(key(path))
    }

    fn index(folder: &Path) -> Option<Index> {
        let json = fs::read_to_string(folder.join("index.json")).ok()?;
        serde_json::from_str(&json).ok()
    }

    fn write_index(folder: &Path, index: &Index) -> io::Result<()> {
        write_file(&folder.join("index.json"), &serde_json::to_string(index)?)
    }

    fn copy(folder: &Path, id: u64) -> PathBuf {
        folder.join(format!("{id}.txt"))
    }

    /// Le versioni di un file, dalla più recente.
    pub fn versions(&self, path: &Path) -> Vec<Version> {
        let index = Self::index(&self.folder(path)).filter(|index| index.path == path);
        let mut versions = index.unwrap_or_default().versions;
        versions.reverse();
        versions
    }

    pub fn read(&self, path: &Path, id: u64) -> io::Result<String> {
        fs::read_to_string(Self::copy(&self.folder(path), id))
    }

    /// Un salvataggio normale.
    pub fn saved(&self, path: &Path, text: &str) -> io::Result<()> {
        self.record_at(path, text, "Salvato", true, now()).map(drop)
    }

    /// Un momento da ritrovare: resta una versione a sé.
    pub fn record(&self, path: &Path, text: &str, label: &str) -> io::Result<()> {
        self.record_at(path, text, label, false, now()).map(drop)
    }

    /// Come [`Self::record`], leggendo il file dal disco. Falso se lo salta perché non è testo o è
    /// troppo grande. Se non c'è, non c'è nemmeno nulla da perdere.
    pub fn record_file(&self, path: &Path, label: &str) -> io::Result<bool> {
        match Self::text_of(path) {
            Ok(Some(text)) => self.record_at(path, &text, label, false, now()),
            Ok(None) => Ok(false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error),
        }
    }

    /// Se [`Self::record_file`] ora conserverebbe il file.
    pub fn can_record(path: &Path) -> bool {
        matches!(Self::text_of(path), Ok(Some(_)))
    }

    /// Il testo di un file sul disco, se si può conservare.
    fn text_of(path: &Path) -> io::Result<Option<String>> {
        if fs::metadata(path)?.len() > MAX_FILE as u64 {
            return Ok(None);
        }
        match Document::open(path) {
            Ok(document) => Ok(Some(document.text())),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Falso se il testo è troppo grande.
    fn record_at(
        &self,
        path: &Path,
        text: &str,
        label: &str,
        routine: bool,
        time: u64,
    ) -> io::Result<bool> {
        if text.len() > MAX_FILE {
            return Ok(false);
        }
        let folder = self.folder(path);
        // Due percorsi con la stessa impronta: vince l'ultimo.
        let mut index = Self::index(&folder)
            .filter(|index| index.path == path)
            .unwrap_or_default();
        index.path = path.to_owned();
        let last = index.versions.last().cloned();
        if let Some(last) = &last
            && fs::read_to_string(Self::copy(&folder, last.id)).is_ok_and(|old| old == text)
        {
            return Ok(true);
        }
        self.create_folder(&folder)?;
        let mut removed = Vec::new();
        if let Some(last) = &last
            && routine
            && last.routine
            && time.saturating_sub(last.id) < BURST.as_millis() as u64
        {
            // Tiene l'ora d'inizio: altrimenti scrivendo di continuo non resterebbe nulla.
            write_file(&Self::copy(&folder, last.id), text)?;
            index.versions.last_mut().expect("c'è `last`").size = text.len();
        } else {
            let id = last.map_or(time, |last| time.max(last.id + 1));
            write_file(&Self::copy(&folder, id), text)?;
            index.versions.push(Version {
                id,
                label: label.to_owned(),
                size: text.len(),
                routine,
            });
        }
        let oldest = time.saturating_sub(MAX_AGE.as_millis() as u64);
        let mut total: usize = index.versions.iter().map(|version| version.size).sum();
        while index.versions.len() > 1
            && (index.versions.len() > MAX_VERSIONS
                || total > MAX_TOTAL
                || index.versions[0].id < oldest)
        {
            let version = index.versions.remove(0);
            total -= version.size;
            removed.push(version.id);
        }
        Self::write_index(&folder, &index)?;
        for id in removed {
            fs::remove_file(Self::copy(&folder, id)).ok();
        }
        Ok(true)
    }

    fn create_folder(&self, folder: &Path) -> io::Result<()> {
        fs::create_dir_all(folder)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.directory, fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    fn all(&self) -> Vec<(PathBuf, Index)> {
        let folders = fs::read_dir(&self.directory).into_iter().flatten();
        folders
            .filter_map(Result::ok)
            .filter_map(|entry| Some((entry.path(), Self::index(&entry.path())?)))
            .collect()
    }

    /// La cronologia segue un file, o i file di una cartella, che cambia nome.
    pub fn renamed(&self, from: &Path, to: &Path) -> io::Result<()> {
        for (folder, mut index) in self.all() {
            let Ok(rest) = index.path.strip_prefix(from) else {
                continue;
            };
            index.path = to.join(rest).components().collect();
            let target = self.folder(&index.path);
            // Quella di un vecchio file con lo stesso nome lascia il posto.
            if target.exists() {
                fs::remove_dir_all(&target)?;
            }
            fs::rename(&folder, &target)?;
            Self::write_index(&target, &index)?;
        }
        Ok(())
    }

    /// I file di una cartella che non esistono più, dal più recente.
    pub fn deleted(&self, folder: &Path) -> Vec<(PathBuf, Version)> {
        let mut found: Vec<_> = self
            .all()
            .into_iter()
            .filter(|(_, index)| index.path.starts_with(folder) && !index.path.exists())
            .filter_map(|(_, mut index)| Some((index.path, index.versions.pop()?)))
            .collect();
        found.sort_by_key(|(_, version)| std::cmp::Reverse(version.id));
        found
    }

    /// Toglie le cronologie ferme da troppo tempo.
    pub fn prune(&self) {
        let oldest = now().saturating_sub(MAX_AGE.as_millis() as u64);
        for (folder, index) in self.all() {
            if index.versions.last().is_none_or(|last| last.id < oldest) {
                fs::remove_dir_all(folder).ok();
            }
        }
    }
}

/// Data e ora locali di una versione.
pub fn date(id: u64) -> String {
    let time = jiff::Timestamp::from_millisecond(id as i64).unwrap_or_default();
    let time = time.to_zoned(jiff::tz::TimeZone::system());
    time.strftime("%d/%m/%Y %H:%M").to_string()
}

/// Per esempio "3 minuti fa".
pub fn age(id: u64) -> String {
    let seconds = now().saturating_sub(id) / 1000;
    let (count, one, many) = match seconds {
        0..60 => return "adesso".into(),
        60..3600 => (seconds / 60, "un minuto", "minuti"),
        3600..86400 => (seconds / 3600, "un'ora", "ore"),
        _ => (seconds / 86400, "un giorno", "giorni"),
    };
    match count {
        1 => format!("{one} fa"),
        _ => format!("{count} {many} fa"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history() -> (tempfile::TempDir, LocalHistory) {
        let directory = tempfile::tempdir().unwrap();
        let history = LocalHistory::new(directory.path().join("history"));
        (directory, history)
    }

    fn texts(history: &LocalHistory, path: &Path) -> Vec<String> {
        let versions = history.versions(path).into_iter();
        versions
            .map(|version| history.read(path, version.id).unwrap())
            .collect()
    }

    #[test]
    fn close_saves_merge_but_marked_moments_stay() {
        let (_directory, history) = history();
        let path = Path::new("/p/a.rs");
        let save = |text, time| {
            history
                .record_at(path, text, "Salvato", true, time)
                .unwrap()
        };
        history
            .record_at(path, "0", "Aperto", false, 1_000)
            .unwrap();
        save("1", 2_000);
        save("2", 30_000);
        // Oltre un minuto dall'inizio della serie, anche se l'ultimo è vicino.
        save("3", 70_000);
        history
            .record_at(path, "4", "Prima", false, 71_000)
            .unwrap();
        history
            .record_at(path, "4", "Uguale", false, 72_000)
            .unwrap();
        save("5", 73_000);
        assert_eq!(texts(&history, path), ["5", "4", "3", "2", "0"]);
    }

    #[test]
    fn it_says_which_files_it_keeps() {
        let (directory, history) = history();
        let path = directory.path().join("a");
        let largest = vec![b'x'; MAX_FILE];
        for (bytes, kept) in [
            (&b"testo"[..], true),
            (&b"\xff\xfe"[..], false),
            (&largest, true),
            (&[&largest[..], b"x"].concat(), false),
        ] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(LocalHistory::can_record(&path), kept);
            assert_eq!(history.record_file(&path, "x").unwrap(), kept);
        }
        assert_eq!(history.versions(&path).len(), 2);
        // Un file sparito non perde nulla; uno che non si legge è un errore.
        fs::remove_file(&path).unwrap();
        assert!(history.record_file(&path, "x").unwrap());
        assert!(history.record_file(directory.path(), "x").is_err());
    }

    #[test]
    fn old_and_excess_versions_go_away_with_their_copies() {
        let (_directory, history) = history();
        let path = Path::new("/p/a.rs");
        for time in 0..150 {
            let text = time.to_string();
            history.record_at(path, &text, "x", false, time).unwrap();
        }
        assert_eq!(history.versions(path).len(), MAX_VERSIONS);
        let late = MAX_AGE.as_millis() as u64 * 2;
        history.record_at(path, "nuovo", "x", false, late).unwrap();
        assert_eq!(texts(&history, path), ["nuovo"]);
        assert_eq!(fs::read_dir(history.folder(path)).unwrap().count(), 2);
        history.prune();
        assert!(history.versions(path).is_empty());
    }

    #[test]
    fn follows_renames_and_finds_deleted_files() {
        let (_directory, history) = history();
        history.record(Path::new("/p/src/a.rs"), "a", "x").unwrap();
        history.record(Path::new("/p/srcs/b.rs"), "b", "x").unwrap();
        history
            .renamed(Path::new("/p/src"), Path::new("/p/lib"))
            .unwrap();
        assert!(history.versions(Path::new("/p/src/a.rs")).is_empty());
        assert_eq!(texts(&history, Path::new("/p/lib/a.rs")), ["a"]);
        let deleted = history.deleted(Path::new("/p/lib"));
        assert_eq!(deleted.len(), 1);
        assert_eq!(deleted[0].0, Path::new("/p/lib/a.rs"));
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_it() {
        use std::os::unix::fs::PermissionsExt;
        let (_directory, history) = history();
        history.record(Path::new("/p/.env"), "a", "x").unwrap();
        let mode = fs::metadata(&history.directory)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}
