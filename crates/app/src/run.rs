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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug: Option<DebugConfiguration>,
}

/// I valori di [`DebugConfiguration::adapter`], usati in `.devme`: non vanno cambiati.
pub const PYTHON: &str = "python";
pub const NATIVE: &str = "native";
pub const JAVA: &str = "java";
pub const NODE: &str = "node";
pub const BROWSER: &str = "browser";

/// Cosa eseguire con il debugger, che non passa dalla shell e non può usare `command`.
/// Cartella e variabili sono quelle della configurazione.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DebugConfiguration {
    /// Una stringa, perché un tipo che questa versione non conosce resti nel file.
    #[serde(rename = "type")]
    pub adapter: String,
    /// Relativo alla cartella della configurazione. Con `module` è il nome di un modulo, con
    /// `attach` l'indirizzo a cui collegarsi, e per un browser quello della pagina. Per Java può
    /// essere il nome di una classe.
    pub program: String,
    pub arguments: Vec<String>,
    /// Come `python -m`.
    #[serde(skip_serializing_if = "is_false")]
    pub module: bool,
    /// Nel terminale, dove può leggere la tastiera, invece che nel pannello Debug.
    #[serde(skip_serializing_if = "is_false")]
    pub terminal: bool,
    /// Il programma è già avviato e aspetta un debugger.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attach: Option<Attach>,
    /// Solo per Java: cartelle e jar, relativi alla cartella della configurazione. Vuoto se
    /// deve pensarci Fucina.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub classpath: Vec<String>,
    /// Per un browser, la cartella da cui partono i percorsi delle source map, relativa a quella
    /// della configurazione.
    #[serde(rename = "webRoot", skip_serializing_if = "String::is_empty")]
    pub web_root: String,
}

/// Dove stanno gli stessi sorgenti qui e sul computer del programma.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Attach {
    /// Relativa alla cartella della configurazione.
    pub local: String,
    /// Vuota se i percorsi sono gli stessi.
    pub remote: String,
}

fn is_false(value: &bool) -> bool {
    !value
}

/// Se il debugger è js-debug.
pub fn needs_js_debug(adapter: &str) -> bool {
    matches!(adapter, NODE | BROWSER)
}

/// Se il programma può stare nel terminale integrato.
pub fn has_terminal(adapter: &str) -> bool {
    match adapter {
        PYTHON | NODE => true,
        // Su Windows gdb non lo prevede, e lldb-dap solo da poco.
        NATIVE => cfg!(unix),
        _ => false,
    }
}

/// Il computer e la porta di `host:porta`. Senza computer è questo.
pub fn parse_address(address: &str) -> Result<(String, u16), String> {
    let address = address.trim();
    let (host, port) = address.rsplit_once(':').unwrap_or(("", address));
    let bracketed = (host.strip_prefix('[')).and_then(|host| host.strip_suffix(']'));
    let valid = bracketed.is_some() || !host.contains([':', '/', ' ']);
    match port.parse() {
        Ok(port) if port > 0 && valid => {
            let host = match bracketed.unwrap_or(host) {
                "" => "localhost",
                host => host,
            };
            Ok((host.to_owned(), port))
        }
        _ => Err(format!(
            "indirizzo non valido: «{address}», usa host:porta, per esempio localhost:5678"
        )),
    }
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

/// Un argomento per riga, senza virgolette. Le righe vuote si ignorano.
pub fn parse_arguments(text: &str) -> Vec<String> {
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    lines.map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        for (text, host, port) in [
            ("localhost:5678", "localhost", 5678),
            (" 5678 ", "localhost", 5678),
            (":80", "localhost", 80),
            ("10.0.0.2:1", "10.0.0.2", 1),
            ("[::1]:5678", "::1", 5678),
        ] {
            assert_eq!(parse_address(text), Ok((host.to_owned(), port)));
        }
        for wrong in ["", "a", "a:", "a:0", "a:99999", "::1:5678", "http://a:80"] {
            assert!(parse_address(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn new_debug_fields_are_written_only_when_used() {
        let old = r#"{"type":"python","program":"main.py","arguments":[]}"#;
        let new = r#"{"type":"python","program":"pytest","arguments":["-x"],"module":true,"terminal":true}"#;
        let remote = r#"{"type":"python","program":"a:1","arguments":[],"attach":{"local":"src","remote":"/app"}}"#;
        let page = r#"{"type":"browser","program":"","arguments":[],"webRoot":"web"}"#;
        for text in [old, new, remote, page] {
            let debug: DebugConfiguration = serde_json::from_str(text).unwrap();
            assert_eq!(serde_json::to_string(&debug).unwrap(), text);
        }
    }
}
