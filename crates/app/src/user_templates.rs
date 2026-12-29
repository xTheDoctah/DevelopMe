//! I modelli dell'utente: copie di cartelle, tenute accanto alle impostazioni.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};

use crate::{creation::Control, project, templates::package_name};

/// Descrive il modello; i suoi file stanno accanto, in [`FILES`].
const ABOUT: &str = "modello.json";
const FILES: &str = "files";
/// Si ricreano da sé, e possono essere enormi.
const SKIPPED: [&str; 7] = [
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".gradle",
];
const MOST_FILES: usize = 5000;
const MOST_BYTES: u64 = 100 * 1024 * 1024;
/// Oltre, un file si copia com'è.
const MOST_TEXT: u64 = 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserTemplate {
    pub title: String,
    /// Il nome che nel progetto nuovo diventa il suo. Può essere vuoto.
    pub replace: String,
    /// La cartella del modello. Non si scrive: è quella in cui lo si trova.
    #[serde(skip)]
    pub folder: PathBuf,
}

/// Dove stanno, data la cartella delle impostazioni.
pub fn directory(settings: &Path) -> PathBuf {
    settings.join("templates")
}

/// In ordine alfabetico. Una cartella che non è un modello si salta.
pub fn list(directory: &Path) -> Vec<UserTemplate> {
    let entries = fs::read_dir(directory).into_iter().flatten().flatten();
    let mut found: Vec<_> = entries
        .filter_map(|entry| {
            let folder = entry.path();
            // Quelle di lavoro cominciano con un punto.
            if entry.file_name().to_string_lossy().starts_with('.') {
                return None;
            }
            let about = fs::read_to_string(folder.join(ABOUT)).ok()?;
            let about: UserTemplate = serde_json::from_str(&about).ok()?;
            (!about.title.is_empty()).then_some(UserTemplate { folder, ..about })
        })
        .collect();
    found.sort_by_key(|template| template.title.to_lowercase());
    found
}

/// Copia `source` tra i modelli. Rispetta `.gitignore`.
pub fn save(
    control: &Control,
    directory: &Path,
    source: &Path,
    title: &str,
    replace: &str,
) -> Result<UserTemplate, String> {
    let explain = |error: io::Error| format!("Modello non salvato: {error}");
    if !source.is_dir() {
        return Err(format!("{} non è una cartella", source.display()));
    }
    let target = directory.join(package_name(title));
    if target.exists() || list(directory).iter().any(|one| one.title == title) {
        return Err(format!("C'è già un modello con un nome simile a «{title}»"));
    }
    fs::create_dir_all(directory).map_err(explain)?;
    let work = control.folder(directory).map_err(explain)?;
    let ready = work.path.join("pronto");
    fs::create_dir(&ready).map_err(explain)?;
    copy(control, source, &ready.join(FILES), true, None)?;
    let about = UserTemplate {
        title: title.into(),
        replace: replace.into(),
        folder: PathBuf::new(),
    };
    let json = serde_json::to_string_pretty(&about).map_err(|error| error.to_string())?;
    fs::write(ready.join(ABOUT), format!("{json}\n")).map_err(explain)?;
    control.check()?;
    fs::rename(&ready, &target).map_err(explain)?;
    Ok(UserTemplate {
        folder: target,
        ..about
    })
}

impl UserTemplate {
    /// Mette i file in `folder`, che non esiste ancora.
    pub fn write(&self, control: &Control, folder: &Path, name: &str) -> Result<(), String> {
        let name = package_name(name);
        let change = (!self.replace.is_empty()).then_some((self.replace.as_str(), name.as_str()));
        copy(control, &self.folder.join(FILES), folder, false, change)
    }

    pub fn remove(&self) -> io::Result<()> {
        fs::remove_dir_all(&self.folder)
    }
}

/// Copia i file, senza collegamenti. `saving` salta ciò che non serve in un modello; `change`
/// sostituisce un nome con un altro, nei percorsi e nei file di testo.
fn copy(
    control: &Control,
    from: &Path,
    to: &Path,
    saving: bool,
    change: Option<(&str, &str)>,
) -> Result<(), String> {
    let explain = |path: &Path, error: io::Error| format!("{}: {error}", path.display());
    let mut walk = WalkBuilder::new(from);
    walk.hidden(false)
        .standard_filters(false)
        .git_ignore(saving)
        .parents(saving)
        .require_git(false)
        .filter_entry(move |entry| {
            !saving
                || entry.depth() == 0
                || !entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| SKIPPED.contains(&name))
        });
    let (mut files, mut bytes) = (0, 0);
    for entry in walk.build() {
        control.check()?;
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        let relative = path.strip_prefix(from).unwrap_or(path);
        let mut target = to.to_owned();
        for part in relative {
            match (part.to_str(), change) {
                (Some(part), Some((old, new))) => target.push(replace_word(part, old, new)),
                _ => target.push(part),
            }
        }
        let Some(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            fs::create_dir_all(&target).map_err(|error| explain(&target, error))?;
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let size = entry.metadata().map_or(0, |found| found.len());
        files += 1;
        bytes += size;
        if files > MOST_FILES || bytes > MOST_BYTES {
            return Err(format!(
                "la cartella ha più di {MOST_FILES} file o di {} MB: togli ciò che non serve, o \
                 aggiungilo a .gitignore",
                MOST_BYTES / 1024 / 1024
            ));
        }
        if target.exists() {
            return Err(format!(
                "con questo nome due file avrebbero lo stesso percorso: {}",
                relative.display()
            ));
        }
        // Anche i permessi, come quello di esecuzione.
        fs::copy(path, &target).map_err(|error| explain(path, error))?;
        let Some((old, new)) = change.filter(|_| size <= MOST_TEXT) else {
            continue;
        };
        let content = fs::read(&target).map_err(|error| explain(&target, error))?;
        if let Ok(text) = String::from_utf8(content) {
            let changed = replace_word(&text, old, new);
            if changed != text {
                fs::write(&target, changed).map_err(|error| explain(&target, error))?;
            }
        }
    }
    Ok(())
}

/// Sostituisce `old` dove non fa parte di una parola più lunga.
fn replace_word(text: &str, old: &str, new: &str) -> String {
    let inside = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut result = String::with_capacity(text.len());
    let mut last = 0;
    for (start, _) in text.match_indices(old) {
        let end = start + old.len();
        let before = text[..start].chars().next_back();
        let after = text[end..].chars().next();
        if !before.is_some_and(inside) && !after.is_some_and(inside) {
            result += &text[last..start];
            result += new;
            last = end;
        }
    }
    result + &text[last..]
}

/// Il titolo e il nome da sostituire proposti per una cartella.
pub fn suggestions(source: &Path) -> (String, String) {
    let folder = source.file_name().unwrap_or_default().to_string_lossy();
    let saved = project::ProjectFile::load(source).unwrap_or_default().name;
    let title = if saved.is_empty() {
        folder.clone().into_owned()
    } else {
        saved
    };
    (title, folder.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (name, text) in files {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    #[test]
    fn a_folder_becomes_a_template() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("negozio");
        write(
            &source,
            &[
                ("package.json", r#"{"name": "negozio", "x": "negozioso"}"#),
                ("src/negozio.config.js", "// negozio-web, Negozio\n"),
                (".gitignore", "segreti/\n"),
                ("segreti/chiave", "x"),
                ("node_modules/a/index.js", "x"),
                (".git/HEAD", "x"),
                (".editorconfig", "root = true\n"),
            ],
        );
        fs::write(source.join("immagine"), [0xff, 0xfe, b'n']).unwrap();
        let control = Control::detached();
        let directory = folder.path().join("impostazioni/templates");
        let save = |title| save(&control, &directory, &source, title, "negozio");
        let template = save("Il mio negozio").unwrap();
        assert!(save("Il mio negozio").is_err());
        assert_eq!(list(&directory), std::slice::from_ref(&template));

        let new = folder.path().join("nuovo");
        template.write(&control, &new, "Mio Bar").unwrap();
        let text = |name: &str| fs::read_to_string(new.join(name)).unwrap();
        assert_eq!(
            text("package.json"),
            r#"{"name": "mio-bar", "x": "negozioso"}"#
        );
        assert_eq!(text("src/mio-bar.config.js"), "// mio-bar-web, Negozio\n");
        assert_eq!(fs::read(new.join("immagine")).unwrap(), [0xff, 0xfe, b'n']);
        assert!(new.join(".editorconfig").is_file());
        for skipped in ["segreti", "node_modules", ".git"] {
            assert!(!new.join(skipped).exists(), "{skipped}");
        }
        template.remove().unwrap();
        assert!(list(&directory).is_empty());
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
        assert!(source.join("segreti/chiave").is_file(), "l'originale resta");
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed_and_permissions_stay() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("a");
        write(&source, &[("gradlew", "#!/bin/sh\n")]);
        fs::set_permissions(source.join("gradlew"), fs::Permissions::from_mode(0o755)).unwrap();
        symlink("/etc", source.join("fuori")).unwrap();
        let control = Control::detached();
        let template = save(&control, &folder.path().join("m"), &source, "A", "").unwrap();
        let new = folder.path().join("b");
        template.write(&control, &new, "x").unwrap();
        assert!(fs::symlink_metadata(new.join("fuori")).is_err());
        let mode = fs::metadata(new.join("gradlew"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o100, 0o100);
    }
}
