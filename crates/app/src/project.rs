//! Il file `.devme`: nome, strumenti e configurazioni di esecuzione di un progetto.

use std::{fs, io, path::Path};

use developme_core::write_file;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{detect, run::RunConfiguration};

pub const FILE: &str = ".devme";
/// Dove stavano le configurazioni prima di `.devme`.
const OLD_FILE: &str = ".developme/run.json";

/// Uno strumento e la cartella in cui lavora, relativa al progetto.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Module {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub directory: String,
    /// Raccoglie altri moduli, come un workspace di Cargo o un padre di Maven.
    #[serde(default)]
    pub workspace: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectFile {
    pub name: String,
    /// Vuoto: si riconoscono ogni volta dai file.
    pub modules: Vec<Module>,
    pub configurations: Vec<RunConfiguration>,
    /// Le versioni da usare, per esempio `24` o `21.0.2`. `system` è quella del sistema.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub java: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npm: Option<String>,
    /// Ciò che questa versione non conosce resta nel file.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

pub fn exists(root: &Path) -> bool {
    root.join(FILE).is_file()
}

fn read(root: &Path, file: &str) -> Result<Option<ProjectFile>, String> {
    match fs::read_to_string(root.join(file)) {
        Ok(json) => serde_json::from_str(&json)
            .map(Some)
            .map_err(|error| format!("{file}: {error}")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{file}: {error}")),
    }
}

impl ProjectFile {
    /// Un progetto senza file vale come vuoto.
    pub fn load(root: &Path) -> Result<Self, String> {
        let found = match read(root, FILE)? {
            Some(file) => Some(file),
            None => read(root, OLD_FILE)?,
        };
        Ok(found.unwrap_or_default())
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        write_file(&root.join(FILE), &format!("{json}\n"))
            .map_err(|error| format!("{FILE}: {error}"))
    }

    /// Mette il nome, se manca, e gli strumenti trovati nei file.
    pub fn detect(&mut self, root: &Path) {
        if self.name.is_empty() {
            let name = root.file_name().unwrap_or_default();
            self.name = name.to_string_lossy().into_owned();
        }
        self.modules = detect::modules(root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_unknown_fields_and_reads_the_old_file() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        assert_eq!(ProjectFile::load(root), Ok(ProjectFile::default()));

        fs::create_dir(root.join(".developme")).unwrap();
        let old = r#"{"configurations": [{"name": "Avvia", "command": "make"}]}"#;
        fs::write(root.join(OLD_FILE), old).unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        let mut file = ProjectFile::load(root).unwrap();
        assert_eq!(file.configurations[0].name, "Avvia");
        file.detect(root);
        file.other.insert("futuro".into(), 1.into());
        file.save(root).unwrap();
        assert!(exists(root));

        let read = ProjectFile::load(root).unwrap();
        assert_eq!(read, file);
        assert_eq!(read.modules[0].kind, "cargo");
        assert!(read.modules[0].workspace);

        fs::write(root.join(FILE), "{").unwrap();
        assert!(ProjectFile::load(root).is_err());
    }

    #[test]
    fn debug_is_written_only_when_configured() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let old = r#"{
  "name": "prova",
  "modules": [],
  "configurations": [
    {
      "name": "Avvia",
      "command": "make",
      "directory": "",
      "environment": {}
    }
  ]
}
"#;
        fs::write(root.join(FILE), old).unwrap();
        let mut file = ProjectFile::load(root).unwrap();
        assert_eq!(file.configurations[0].debug, None);
        file.save(root).unwrap();
        assert_eq!(fs::read_to_string(root.join(FILE)).unwrap(), old);

        // Anche un tipo sconosciuto si legge e resta.
        let debug = r#"{"type": "futuro", "program": "a b", "arguments": ["--x", ""]}"#;
        file.configurations[0].debug = serde_json::from_str(debug).unwrap();
        file.save(root).unwrap();
        assert_eq!(ProjectFile::load(root).unwrap(), file);
        let text = fs::read_to_string(root.join(FILE)).unwrap();
        assert!(text.contains(r#""type": "futuro""#), "{text}");
    }
}
