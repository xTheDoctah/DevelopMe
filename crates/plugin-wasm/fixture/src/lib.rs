//! Risponde a ogni chiamata descrivendola. I comandi provano ogni azione e ogni abuso.

use std::{collections::BTreeMap, path::PathBuf};

use developme_plugin_sdk::{
    API_VERSION, Action, Command, DockSide, DocumentSnapshot, Event, Manifest, Panel, PanelContent,
    PanelEvent, PanelRow, Plugin, Process, Response, export_plugin, read_file,
};

type Actions = Result<Vec<Action>, String>;

#[derive(Default)]
pub struct Fixture {
    memory: BTreeMap<String, String>,
    typing: bool,
    refreshing: bool,
}

#[cfg(not(feature = "updated"))]
export_plugin!(
    Fixture::default(),
    [ReadProject, EditDocument, WriteProject, Assign]
);
#[cfg(feature = "updated")]
export_plugin!(
    Fixture::default(),
    [ReadProject, EditDocument, WriteProject, Assign, RunPrograms]
);

const COMMANDS: [&str; 24] = [
    "describe",
    "read",
    "read-outside",
    "write",
    "write-outside",
    "write-hidden",
    "open-outside",
    "record-outside",
    "row-outside",
    "run",
    "converse",
    "edit",
    "assign",
    "remember",
    "remember-much",
    "type",
    "fail",
    "panic",
    "loop",
    "recurse",
    "allocate",
    "flood",
    "refresh",
    "busy",
];

fn say(text: impl Into<String>) -> Actions {
    Ok(vec![Action::ShowMessage(text.into())])
}

fn write(path: impl Into<PathBuf>) -> Actions {
    Ok(vec![Action::WriteFile {
        path: path.into(),
        text: "scritto".into(),
        label: "Prova".into(),
        callback: "written".into(),
    }])
}

fn process(program: &str) -> Process {
    Process {
        program: program.into(),
        callback: "process".into(),
        ..Process::default()
    }
}

#[allow(unconditional_recursion)]
fn recurse(depth: u64) -> u64 {
    let below = recurse(std::hint::black_box(depth + 1));
    below + std::hint::black_box(depth)
}

impl Plugin for Fixture {
    fn manifest(&self) -> Manifest {
        Manifest {
            api_version: API_VERSION,
            id: "prova".into(),
            name: "Prova esterna".into(),
            version: if cfg!(feature = "updated") {
                "1.1.0"
            } else {
                "1.0.0"
            }
            .into(),
            menu: false,
            commands: COMMANDS
                .map(|id| Command {
                    id: id.into(),
                    title: format!("Prova: {id}"),
                    // Il primo prende un tasto già usato, il secondo uno che serve a scrivere.
                    default_keys: match id {
                        "describe" => Some("secondary-s".into()),
                        "read" => Some("a".into()),
                        "write" => Some("ctrl-alt-shift-f9".into()),
                        _ => None,
                    },
                    for_files: false,
                })
                .to_vec(),
            panels: vec![Panel {
                id: "panel".into(),
                title: "Prova esterna".into(),
                icon: String::new(),
                side: DockSide::Right,
                default_keys: None,
            }],
        }
    }

    fn restore(&mut self, memory: &BTreeMap<String, String>) {
        assert!(!memory.contains_key("panic"), "memoria rovinata");
        self.memory = memory.clone();
    }

    fn wants_typing(&self) -> bool {
        self.typing
    }

    fn on_typing(&mut self, document: &DocumentSnapshot) -> Actions {
        Ok(vec![Action::Suggest(document.text.to_uppercase())])
    }

    fn run_command(&mut self, command: &str, document: &DocumentSnapshot) -> Actions {
        let outside = "../fuori.txt";
        match command {
            "describe" => say(format!("{document:?} {:?}", self.memory)),
            "read" => say(format!("{:?}", read_file("dati.txt".as_ref())?)),
            "read-outside" => say(format!("{:?}", read_file(outside.as_ref())?)),
            "write" => write("nuova/a.txt"),
            "write-outside" => write(outside),
            "write-hidden" => write(".git/hooks/pre-commit"),
            "open-outside" => Ok(vec![Action::OpenFile("/etc/hostname".into())]),
            "record-outside" => Ok(vec![Action::RecordHistory {
                paths: vec!["dati.txt".into(), outside.into()],
                label: "Prova".into(),
            }]),
            "row-outside" => Ok(vec![Action::SetPanel {
                panel: "panel".into(),
                content: PanelContent {
                    rows: vec![PanelRow {
                        file: Some(outside.into()),
                        ..PanelRow::default()
                    }],
                    ..PanelContent::default()
                },
            }]),
            "run" => Ok(vec![Action::RunProcess(process("true"))]),
            "converse" => Ok(vec![Action::StartProcess(process("cat"))]),
            "edit" => Ok(vec![Action::Edit {
                range: 0..0,
                text: "Ciao ".into(),
            }]),
            "assign" => Ok(vec![Action::Assign {
                assistant: "claude".into(),
                text: "Compito".into(),
                callback: "assigned".into(),
            }]),
            "remember" => Ok(vec![Action::Remember {
                key: "chiave".into(),
                value: Some("valore".into()),
            }]),
            "remember-much" => Ok(vec![Action::Remember {
                key: "chiave".into(),
                value: Some("x".repeat(300_000)),
            }]),
            "type" => {
                self.typing = true;
                Ok(Vec::new())
            }
            "fail" => Err("non mi va".into()),
            "panic" => panic!("rotto apposta"),
            "loop" => loop {
                std::hint::black_box(0);
            },
            "recurse" => say(recurse(0).to_string()),
            "allocate" => {
                let mut blocks = Vec::new();
                loop {
                    blocks.push(vec![1_u8; 1 << 20]);
                    std::hint::black_box(&blocks);
                }
            }
            "flood" => Ok(vec![
                Action::OpenText {
                    title: String::new(),
                    text: String::new()
                };
                101
            ]),
            "refresh" => {
                self.refreshing = true;
                Ok(vec![Action::RefreshProject])
            }
            "busy" => {
                // Meno del limite per una chiamata sola, su qualunque computer.
                for _ in 0..20 {
                    read_file("grande.txt".as_ref())?;
                }
                Ok(Vec::new())
            }
            _ => Err(format!("comando sconosciuto: {command}")),
        }
    }

    fn on_event(&mut self, event: Event, _: &DocumentSnapshot) -> Actions {
        Ok(match event {
            Event::WindowActivated if self.refreshing => vec![Action::RefreshProject],
            Event::DocumentSaved => vec![Action::SetStatus(Some("salvato".into()))],
            _ => Vec::new(),
        })
    }

    fn on_response(&mut self, callback: &str, response: Response, _: &DocumentSnapshot) -> Actions {
        say(format!("{callback}: {response:?}"))
    }

    fn on_task(&mut self, text: &str, _: &DocumentSnapshot) -> Actions {
        match text {
            "panic" => panic!("rotto apposta"),
            "no" => Err("non lo faccio".into()),
            _ => say(format!("compito: {text}")),
        }
    }

    fn on_panel(&mut self, panel: &str, event: PanelEvent, _: &DocumentSnapshot) -> Actions {
        Ok(vec![Action::SetPanel {
            panel: panel.into(),
            content: PanelContent {
                empty: format!("{event:?}"),
                ..PanelContent::default()
            },
        }])
    }
}
