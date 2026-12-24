//! Configurazioni di esecuzione del progetto, salvate in `.devme`.

use std::{collections::BTreeMap, path::Path};

use developme_plugin_api::Process;
use serde::{Deserialize, Serialize};

use crate::{
    console::ConsoleSpec,
    process,
    project::{self, ProjectFile},
};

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

pub fn load(project: &Path) -> Result<Vec<RunConfiguration>, String> {
    ProjectFile::load(project).map(|file| file.configurations)
}

pub fn save(project: &Path, configurations: Vec<RunConfiguration>) -> Result<(), String> {
    let mut file = ProjectFile::load(project)?;
    if !project::exists(project) {
        file.detect(project);
    }
    file.configurations = configurations;
    file.save(project)
}

impl RunConfiguration {
    /// `tools` sono le variabili che scelgono le versioni di Node e Java.
    pub fn console(&self, project: &Path, tools: Vec<(String, String)>) -> ConsoleSpec {
        let (program, arguments) = process::shell(&with_tools(&self.command, &tools));
        // Molti programmi, senza un terminale, trattengono l'output fino alla fine.
        let mut environment = vec![("PYTHONUNBUFFERED".to_owned(), "1".to_owned())];
        environment.extend(tools);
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

/// Su macOS la shell di login riscrive `PATH`: le variabili vanno ripetute al suo interno.
fn with_tools(command: &str, tools: &[(String, String)]) -> String {
    if !cfg!(target_os = "macos") {
        return command.to_owned();
    }
    let quote = |value: &str| format!("'{}'", value.replace('\'', r"'\''"));
    let exports = tools
        .iter()
        .map(|(name, value)| format!("export {name}={}; ", quote(value)));
    exports.collect::<String>() + command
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
