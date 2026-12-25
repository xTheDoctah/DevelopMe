//! Gli strumenti del modello. Lavorano solo dentro il progetto.
//!
//! Quelli che leggono si eseguono subito; gli altri dicono solo cosa farebbero, così si
//! può chiedere prima all'utente. Gli errori sono per il modello, che spesso si corregge.

use std::{fs, path::Path, path::PathBuf};

use developme_plugin_api::chat;
use ignore::WalkBuilder;
use serde_json::{Value, json};

/// In caratteri. Un risultato più lungo toglierebbe spazio a tutto il resto.
const MAX_RESULT: usize = 12_000;
const MAX_LINES: usize = 300;
const MAX_FILES: usize = 200;
const MAX_MATCHES: usize = 60;
/// Il plugin lavora mentre l'editor aspetta: su progetti enormi la ricerca si ferma.
const MAX_SEARCHED: usize = 20_000;
const MAX_SEARCHED_SIZE: u64 = 1 << 20;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    /// JSON, come l'ha scritto il modello.
    pub arguments: String,
}

pub enum Step {
    /// Già fatto, oppure sbagliato: il testo comincia con `Error:`.
    Done(String),
    Write {
        path: PathBuf,
        text: String,
        /// Da mostrare all'utente.
        change: String,
    },
    Run(String),
}

pub fn definitions() -> Value {
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({"type": "function", "function": {"name": name, "description": description,
            "parameters": {"type": "object", "properties": properties, "required": required}}})
    };
    let text = |description: &str| json!({"type": "string", "description": description});
    let number = |description: &str| json!({"type": "integer", "description": description});
    json!([
        tool(
            "list_files",
            "List the project files, or those in a folder.",
            json!({"path": text("Folder. Omit for the whole project.")}),
            &[]
        ),
        tool(
            "read_file",
            "Read a text file. At most 300 lines per call.",
            json!({"path": text("File path"), "from_line": number("First line, from 1")}),
            &["path"]
        ),
        tool(
            "search",
            "Find the lines that contain a text, ignoring case.",
            json!({"text": text("Exact text to find, not a regular expression"),
                "path": text("Folder or file. Omit for the whole project.")}),
            &["text"]
        ),
        tool(
            "edit_file",
            "Replace a piece of an existing file. Read the file first.",
            json!({"path": text("File path"),
                "old": text("Exact text to replace, with its indentation. Must occur once."),
                "new": text("Replacement")}),
            &["path", "old", "new"]
        ),
        tool(
            "write_file",
            "Create a file, or replace all of its contents.",
            json!({"path": text("File path"), "content": text("The whole file")}),
            &["path", "content"]
        ),
        tool(
            "run_command",
            "Run a shell command in the project folder, for example to build or test.",
            json!({"command": text("Command line")}),
            &["command"]
        ),
    ])
}

/// Certi modelli, come qwen2.5-coder, scrivono gli strumenti che vogliono usare nel testo
/// della risposta. Li restituisce con il testo che li precede.
pub fn written_in(text: &str) -> (String, Vec<Call>) {
    let definitions = definitions();
    let exists = |name: &str| {
        let mut tools = definitions.as_array().into_iter().flatten();
        tools.any(|tool| tool["function"]["name"] == name)
    };
    let mut calls = Vec::new();
    let mut before = text;
    let mut position = 0;
    while let Some(next) = text[position..].find('{') {
        let start = position + next;
        let mut values = serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
        let Some(Ok(value)) = values.next() else {
            position = start + 1;
            continue;
        };
        position = start + values.byte_offset();
        let name = value["name"].as_str().filter(|name| exists(name));
        if let (Some(name), true) = (name, value["arguments"].is_object()) {
            if calls.is_empty() {
                before = &text[..start];
            }
            calls.push(Call {
                id: format!("call_{}", calls.len()),
                name: name.to_owned(),
                arguments: value["arguments"].to_string(),
            });
        }
    }
    if !calls.is_empty() {
        for opening in ["<tool_call>", "```json", "```"] {
            before = before.trim_end();
            before = before.strip_suffix(opening).unwrap_or(before);
        }
    }
    (before.trim().to_owned(), calls)
}

/// Una risposta ancora a metà che sembra uno strumento scritto nel testo.
pub fn may_be_written(text: &str) -> bool {
    let mut text = text.trim_start();
    for opening in ["<tool_call>", "```json"] {
        text = text.strip_prefix(opening).unwrap_or(text).trim_start();
    }
    let text: String = (text.chars().filter(|c| !c.is_whitespace()).take(7)).collect();
    text.starts_with('{') && "{\"name\"".starts_with(&text)
}

impl Call {
    pub fn values(&self) -> Value {
        let values = serde_json::from_str(&self.arguments);
        let values = values.ok().filter(Value::is_object);
        values.unwrap_or_else(|| json!({}))
    }

    pub fn describe(&self) -> String {
        let values = self.values();
        let text = |name: &str| {
            let text = values[name].as_str().unwrap_or_default();
            text.lines().next().unwrap_or_default().to_owned()
        };
        match self.name.as_str() {
            "list_files" => format!("Elenca i file {}", text("path")).trim_end().into(),
            "read_file" => format!("Legge {}", text("path")),
            "search" => format!("Cerca {}", text("text")),
            "edit_file" => format!("Modifica {}", text("path")),
            "write_file" => format!("Scrive {}", text("path")),
            "run_command" => format!("Esegue {}", text("command")),
            name => format!("Chiede uno strumento che non esiste: {name}"),
        }
    }
}

pub fn step(call: &Call, project: &Path) -> Step {
    prepare(call, project).unwrap_or_else(|error| Step::Done(format!("Error: {error}")))
}

fn prepare(call: &Call, project: &Path) -> Result<Step, String> {
    let values: Value = match call.arguments.trim() {
        "" => json!({}),
        text => serde_json::from_str(text).map_err(|e| format!("arguments are not JSON: {e}"))?,
    };
    let text = |name: &str| {
        (values[name].as_str()).ok_or_else(|| format!("missing the text argument \"{name}\""))
    };
    let locate = |path: &str| {
        chat::inside(project, Path::new(path)).ok_or_else(|| format!("outside the project: {path}"))
    };
    let optional = |name: &str| locate(values[name].as_str().unwrap_or("."));
    Ok(match call.name.as_str() {
        "list_files" => Step::Done(list(project, &optional("path")?)?),
        "read_file" => {
            // Certi modelli scrivono i numeri tra virgolette.
            let from = &values["from_line"];
            let from = (from.as_u64()).or_else(|| from.as_str()?.parse().ok());
            Step::Done(read(&locate(text("path")?)?, from.unwrap_or(1) as usize)?)
        }
        "search" => Step::Done(search(project, &optional("path")?, text("text")?)?),
        "edit_file" => {
            let path = locate(text("path")?)?;
            let (old, new) = (text("old")?, text("new")?);
            let contents = contents(&path)?;
            // I modelli scrivono sempre `\n`.
            let crlf = contents.contains("\r\n") && !old.contains("\r\n");
            let adapt = |text: &str| match crlf {
                true => text.replace("\r\n", "\n").replace('\n', "\r\n"),
                false => text.to_owned(),
            };
            let (wanted, replacement) = (adapt(old), adapt(new));
            let count = match old {
                "" => return Err("\"old\" is empty".into()),
                _ => contents.matches(&wanted).count(),
            };
            match count {
                0 => return Err("\"old\" was not found. Read the file and copy it exactly.".into()),
                1 => {}
                _ => {
                    return Err(format!(
                        "\"old\" occurs {count} times. Include more lines around it."
                    ));
                }
            }
            Step::Write {
                text: contents.replacen(&wanted, &replacement, 1),
                change: chat::change(old, new),
                path,
            }
        }
        "write_file" => {
            let path = locate(text("path")?)?;
            if path.is_dir() {
                return Err("this is a folder".into());
            }
            let text = text("content")?;
            let old = fs::read_to_string(&path).unwrap_or_default();
            Step::Write {
                change: chat::change(&old, text),
                text: text.to_owned(),
                path,
            }
        }
        "run_command" => Step::Run(text("command")?.to_owned()),
        name => return Err(format!("there is no tool named {name}")),
    })
}

fn contents(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| error.to_string())
}

fn read(path: &Path, from: usize) -> Result<String, String> {
    let contents = contents(path)?;
    let from = from.max(1);
    let total = contents.lines().count();
    let lines: Vec<_> = (contents.lines().skip(from - 1).take(MAX_LINES)).collect();
    if lines.is_empty() {
        return Ok(match total {
            0 => "(empty file)".into(),
            _ => format!("Error: the file has only {total} lines"),
        });
    }
    // Senza numeri accanto: finirebbero copiati nelle modifiche.
    let last = from + lines.len() - 1;
    let mut text = format!("Lines {from}-{last} of {total}:\n{}", lines.join("\n"));
    if last < total {
        text += &format!("\n[continues: read again from line {}]", last + 1);
    }
    Ok(text)
}

/// I file che git non ignora, in ordine.
fn files(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let mut walk = WalkBuilder::new(folder);
    walk.hidden(false)
        .require_git(false)
        .sort_by_file_name(Ord::cmp)
        .filter_entry(|entry| entry.file_name() != ".git");
    let entries = walk.build().filter_map(Result::ok);
    let files = entries.filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()));
    files.map(|entry| entry.into_path()).take(MAX_SEARCHED)
}

/// `files` restituisce percorsi veri, `project` può passare da un collegamento.
fn relative(path: &Path, project: &Path) -> String {
    let project = fs::canonicalize(project).unwrap_or_default();
    chat::shown(path, Some(&project)).replace('\\', "/")
}

fn list(project: &Path, folder: &Path) -> Result<String, String> {
    if !folder.is_dir() {
        return Err("there is no such folder".into());
    }
    let mut files = files(folder);
    let mut names: Vec<_> = (files.by_ref().take(MAX_FILES))
        .map(|path| relative(&path, project))
        .collect();
    if files.next().is_some() {
        names.push("[more files: list a single folder]".into());
    }
    Ok(match names.is_empty() {
        true => "(no files)".into(),
        false => names.join("\n"),
    })
}

fn search(project: &Path, folder: &Path, text: &str) -> Result<String, String> {
    if text.trim().is_empty() {
        return Err("nothing to search for".into());
    }
    let wanted = text.to_lowercase();
    let mut found = Vec::new();
    'files: for path in files(folder) {
        if fs::metadata(&path).is_ok_and(|data| data.len() > MAX_SEARCHED_SIZE) {
            continue;
        }
        let Ok(contents) = fs::read_to_string(&path) else {
            continue;
        };
        for (index, line) in contents.lines().enumerate() {
            if line.to_lowercase().contains(&wanted) {
                if found.len() == MAX_MATCHES {
                    found.push("[more matches: search for something more specific]".into());
                    break 'files;
                }
                let line: String = line.trim().chars().take(200).collect();
                let name = relative(&path, project);
                found.push(format!("{name}:{}: {line}", index + 1));
            }
        }
    }
    Ok(match found.is_empty() {
        true => "(no matches)".into(),
        false => found.join("\n"),
    })
}

/// Toglie il centro: di un comando contano l'inizio e, di più, la fine.
pub fn shorten(text: &str) -> String {
    if text.len() <= MAX_RESULT {
        return text.to_owned();
    }
    let start = text.floor_char_boundary(MAX_RESULT / 3);
    let end = text.ceil_char_boundary(text.len() - MAX_RESULT * 2 / 3);
    format!("{}\n[… cut …]\n{}", &text[..start], &text[end..])
}
