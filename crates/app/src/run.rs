//! Configurazioni di esecuzione del progetto, salvate in `.developme/run.json`.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use developme_core::write_file;
use developme_plugin_api::Process;
use serde::{Deserialize, Serialize};

use crate::{console::ConsoleSpec, process};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunConfiguration {
    pub name: String,
    /// Eseguito dalla shell del sistema.
    pub command: String,
    /// Relativa alla cartella del progetto.
    pub directory: String,
    pub environment: BTreeMap<String, String>,
}

#[derive(Default, Serialize, Deserialize)]
struct RunFile {
    #[serde(default)]
    configurations: Vec<RunConfiguration>,
}

pub fn path(project: &Path) -> PathBuf {
    project.join(".developme").join("run.json")
}

pub fn load(project: &Path) -> Result<Vec<RunConfiguration>, String> {
    match fs::read_to_string(path(project)) {
        Ok(json) => serde_json::from_str::<RunFile>(&json)
            .map(|file| file.configurations)
            .map_err(|error| format!(".developme/run.json: {error}")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!(".developme/run.json: {error}")),
    }
}

pub fn save(project: &Path, configurations: Vec<RunConfiguration>) -> Result<(), String> {
    let path = path(project);
    let json = serde_json::to_string_pretty(&RunFile { configurations })
        .map_err(|error| error.to_string())?;
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    write_file(&path, &format!("{json}\n")).map_err(|error| error.to_string())
}

/// Comandi tipici riconosciuti dai file del progetto.
pub fn detect(project: &Path) -> Vec<RunConfiguration> {
    let simple = |command: String| RunConfiguration {
        name: command.clone(),
        command,
        ..RunConfiguration::default()
    };
    let mut found = Vec::new();
    if project.join("Cargo.toml").is_file() {
        found.extend(["cargo run", "cargo test"].map(|command| simple(command.into())));
    }
    let scripts = fs::read_to_string(project.join("package.json"))
        .ok()
        .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
        .and_then(|package| package.get("scripts")?.as_object().cloned());
    for name in scripts.iter().flat_map(|scripts| scripts.keys()) {
        // Il nome finisce in una riga di shell.
        let safe = |ch: char| ch.is_ascii_alphanumeric() || "-_:.".contains(ch);
        if name.chars().all(safe) && !name.starts_with('-') {
            found.push(simple(format!("npm run {name}")));
        }
    }
    found
}

impl RunConfiguration {
    pub fn console(&self, project: &Path) -> ConsoleSpec {
        let (program, arguments) = process::shell(&self.command);
        // Molti programmi, senza un terminale, trattengono l'output fino alla fine.
        let mut environment = vec![("PYTHONUNBUFFERED".to_owned(), "1".to_owned())];
        environment.extend(self.environment.clone());
        ConsoleSpec {
            title: self.name.clone(),
            description: self.command.clone(),
            process: Process {
                program,
                arguments,
                directory: project.join(&self.directory),
                environment,
                ..Process::default()
            },
            plugin: None,
        }
    }
}

/// Una variabile per riga, `NOME=valore`. Righe vuote e `#` si ignorano.
pub fn parse_environment(text: &str) -> Result<BTreeMap<String, String>, String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| match line.split_once('=') {
            Some((name, value)) if !name.trim().is_empty() => {
                Ok((name.trim().to_owned(), value.to_owned()))
            }
            _ => Err(format!("variabile non valida: «{line}», usa NOME=valore")),
        })
        .collect()
}
