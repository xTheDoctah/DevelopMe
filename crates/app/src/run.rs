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
