//! Le cose da fare del progetto, lette dal `TODO.md` che scrive l'assistente. Un clic su
//! una voce gliela affida.
//!
//! Lo stato sta tutto nel file: `[ ]` da fare, `[~]` in corso, `[x]` fatta. Il plugin segna
//! "in corso" quando affida una voce, l'assistente "fatta" quando l'ha finita.
//!
//! È incluso nell'editor, ma si può compilare anche come plugin esterno.

mod todo;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use developme_plugin_sdk::{
    API_VERSION, Action, Choice, Command, DockSide, DocumentSnapshot, Event, Manifest, MarkKind,
    Panel, PanelButton, PanelContent, PanelEvent, PanelRow, Plugin, ProcessOutput, Response,
    Summary, SummaryPart, export_plugin, is_macos, read_file,
};

use todo::{Item, State};

const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"><path d="M1.8 4l1.300 1.300L5.500 2.800M1.800 11l1.300 1.300 2.400-2.500M8 4.200h6.200M8 11.200h6.200"/></svg>"#;
const PANEL: &str = "todo";
const FILE: &str = "TODO.md";
/// Il plugin a cui affidare le voci, conservato tra un avvio e l'altro.
const ASSISTANT: &str = "assistant";
/// Seguito dalla voce affidata.
const ASSIGNED: &str = "assigned:";
/// Seguito da una voce già fatta, da affidare di nuovo se l'utente conferma.
const AGAIN: &str = "again:";
const GENERATED: &str = "generated";
const MARKED: &str = "marked";
/// Identificatore e nome dei plugin che accettano compiti.
const ASSISTANTS: [(&str, &str); 2] = [("claude", "Claude"), ("local-model", "Modello locale")];

type Actions = Result<Vec<Action>, String>;

#[derive(Default)]
pub struct NeverLostAgain {
    project: Option<PathBuf>,
    /// `None` è il primo di [`ASSISTANTS`].
    assistant: Option<String>,
}

export_plugin!(
    NeverLostAgain::default(),
    [ReadProject, WriteProject, Assign]
);

impl Plugin for NeverLostAgain {
    fn manifest(&self) -> Manifest {
        let modifier = if is_macos() { "cmd" } else { "alt" };
        let command = |id: &str, title: &str| Command {
            id: id.into(),
            title: title.into(),
            default_keys: None,
            for_files: false,
        };
        Manifest {
            api_version: API_VERSION,
            id: "never-lost-again".into(),
            name: "NeverLostAgain".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            menu: false,
            panels: vec![Panel {
                id: PANEL.into(),
                title: "NeverLostAgain".into(),
                icon: ICON.into(),
                // Gli assistenti stanno a destra: così si vedono insieme.
                side: DockSide::Left,
                default_keys: Some(format!("{modifier}-5")),
            }],
            commands: vec![
                command("generate", "TODO: fai scrivere o aggiornare TODO.md all'AI"),
                command("open", "TODO: apri TODO.md"),
                command("assistant", "TODO: scegli a chi affidare le voci…"),
            ],
        }
    }

    fn restore(&mut self, memory: &BTreeMap<String, String>) {
        self.assistant = memory.get(ASSISTANT).cloned();
    }

    fn on_event(&mut self, event: Event, document: &DocumentSnapshot) -> Actions {
        self.project = document.project.clone();
        Ok(match event {
            // Anche alla fine di ogni risposta di un assistente arriva `WindowActivated`.
            Event::ProjectChanged | Event::WindowActivated => self.refresh(),
            Event::DocumentSaved if document.path.is_some() && document.path == self.file() => {
                self.refresh()
            }
            _ => Vec::new(),
        })
    }

    fn run_command(&mut self, command: &str, document: &DocumentSnapshot) -> Actions {
        self.project = document.project.clone();
        self.command(command, "")
    }

    fn on_panel(&mut self, _: &str, event: PanelEvent, document: &DocumentSnapshot) -> Actions {
        self.project = document.project.clone();
        match event {
            PanelEvent::Shown => Ok(self.refresh()),
            PanelEvent::ButtonPressed { button, input, .. } => self.command(&button, &input),
            PanelEvent::RowActivated(key) => self.activate(&key),
        }
    }

    fn on_response(&mut self, callback: &str, response: Response, _: &DocumentSnapshot) -> Actions {
        match response {
            Response::Text(id) if callback == ASSISTANT => {
                self.assistant = Some(id.clone());
                let mut actions = self.refresh();
                actions.push(Action::Remember {
                    key: ASSISTANT.into(),
                    value: Some(id),
                });
                Ok(actions)
            }
            Response::Text(_) => match callback.strip_prefix(AGAIN) {
                Some(key) => {
                    let text = self.read()?;
                    self.assign(&text, &find(&text, key)?)
                }
                None => Ok(Vec::new()),
            },
            Response::Process(output) => self.finished(callback, output),
            Response::Lines(_) => Ok(Vec::new()),
        }
    }
}

impl NeverLostAgain {
    fn file(&self) -> Option<PathBuf> {
        self.project.as_deref().map(|project| project.join(FILE))
    }

    fn read(&self) -> Result<String, String> {
        let file = self.file().ok_or("apri prima un progetto")?;
        read(&file)?.ok_or_else(|| format!("{FILE} non c'è più"))
    }

    fn assistant(&self) -> (&'static str, &'static str) {
        let mut assistants = ASSISTANTS.into_iter();
        let chosen = assistants.find(|(id, _)| Some(*id) == self.assistant.as_deref());
        chosen.unwrap_or(ASSISTANTS[0])
    }

    fn command(&self, command: &str, input: &str) -> Actions {
        match command {
            "generate" => {
                let file = self.file().ok_or("apri prima un progetto")?;
                let text = generation(input.trim(), read(&file)?.is_some());
                Ok(vec![self.delegate(text, GENERATED.into())])
            }
            "open" => {
                self.read()?;
                Ok(self.file().map(Action::OpenFile).into_iter().collect())
            }
            "assistant" => Ok(vec![Action::Choose {
                title: "A chi affidare le voci di TODO.md".into(),
                choices: (ASSISTANTS.iter())
                    .map(|(id, name)| Choice {
                        value: (*id).into(),
                        title: (*name).into(),
                        detail: String::new(),
                    })
                    .collect(),
                callback: ASSISTANT.into(),
            }]),
            _ => Err(format!("comando sconosciuto: {command}")),
        }
    }

    fn delegate(&self, text: String, callback: String) -> Action {
        Action::Assign {
            assistant: self.assistant().0.into(),
            text,
            callback,
        }
    }

    fn activate(&self, key: &str) -> Actions {
        let text = self.read()?;
        let item = find(&text, key)?;
        if item.state != State::Done {
            return self.assign(&text, &item);
        }
        Ok(vec![Action::Choose {
            title: format!("«{}» è già fatta", item.title),
            choices: vec![Choice {
                value: "again".into(),
                title: format!("Affidala di nuovo a {}", self.assistant().1),
                detail: "Invio conferma, Esc annulla".into(),
            }],
            callback: format!("{AGAIN}{key}"),
        }])
    }

    fn assign(&self, text: &str, item: &Item) -> Actions {
        let callback = format!("{ASSIGNED}{}", item.key);
        Ok(vec![self.delegate(assignment(text, item), callback)])
    }

    fn finished(&self, callback: &str, output: ProcessOutput) -> Actions {
        if !output.success {
            return Err(output.stderr);
        }
        if callback == GENERATED {
            return Ok(vec![Action::ClearPanelInput(PANEL.into())]);
        }
        let Some(key) = callback.strip_prefix(ASSIGNED) else {
            return Ok(self.refresh());
        };
        let text = self.read()?;
        let item = find(&text, key)?;
        let Some(path) = self.file().filter(|_| item.state != State::Doing) else {
            return Ok(self.refresh());
        };
        Ok(vec![Action::WriteFile {
            path,
            text: todo::mark(&text, &item, State::Doing),
            label: "Prima di NeverLostAgain".into(),
            callback: MARKED.into(),
        }])
    }

    /// Rilegge il file e aggiorna pannello e barra di stato.
    fn refresh(&self) -> Vec<Action> {
        let (items, problem) = match self.file().map(|file| read(&file)) {
            None => (
                Vec::new(),
                Some("Apri un progetto per vedere le cose da fare.".into()),
            ),
            Some(Err(error)) => (Vec::new(), Some(error)),
            Some(Ok(None)) => {
                let text = format!(
                    "Il progetto non ha ancora un {FILE}. Scrivi cosa vuoi ottenere, oppure \
                     lascia vuoto, e fallo generare all'AI."
                );
                (Vec::new(), Some(text))
            }
            Some(Ok(Some(text))) => (todo::parse(&text), None),
        };
        let done = count(&items, State::Done);
        let status = (!items.is_empty()).then(|| format!("TODO {done}/{}", items.len()));
        vec![
            Action::SetStatus(status),
            Action::SetPanel {
                panel: PANEL.into(),
                content: self.content(&items, problem),
            },
        ]
    }

    fn content(&self, items: &[Item], problem: Option<String>) -> PanelContent {
        let button = |value: &str, title: String| PanelButton {
            value: value.into(),
            title,
        };
        let mut buttons = Vec::new();
        if self.project.is_some() {
            let exists = problem.is_none();
            let verb = if exists { "Aggiorna" } else { "Genera" };
            buttons.push(button("generate", format!("{verb} con l'AI")));
            if exists {
                buttons.push(button("open", format!("Apri {FILE}")));
            }
            buttons.push(button(
                "assistant",
                format!("Affida a: {}", self.assistant().1),
            ));
        }
        let rows = [State::Doing, State::Todo, State::Done]
            .into_iter()
            .flat_map(|state| items.iter().filter(move |item| item.state == state));
        PanelContent {
            summary: (!items.is_empty()).then(|| summary(items)),
            rows: rows.map(row).collect(),
            empty: problem.unwrap_or_else(|| {
                format!("{FILE} non contiene voci. Si scrivono così: - [ ] cosa fare")
            }),
            input: (self.project.is_some()).then(|| "Cosa vuoi ottenere? (facoltativo)".into()),
            buttons,
            ..PanelContent::default()
        }
    }
}

/// `None` se il file non esiste.
fn read(file: &Path) -> Result<Option<String>, String> {
    read_file(file).map_err(|error| format!("{FILE} non si può leggere: {error}"))
}

/// Il file può essere cambiato da quando il pannello lo ha mostrato.
fn find(text: &str, key: &str) -> Result<Item, String> {
    let mut items = todo::parse(text).into_iter();
    items
        .find(|item| item.key == key)
        .ok_or_else(|| format!("la voce non è più in {FILE}"))
}

fn count(items: &[Item], state: State) -> usize {
    items.iter().filter(|item| item.state == state).count()
}

fn look(state: State) -> (&'static str, Option<MarkKind>) {
    match state {
        State::Todo => ("da fare", None),
        State::Doing => ("in corso", Some(MarkKind::Modified)),
        State::Done => ("fatta", Some(MarkKind::Added)),
    }
}

fn row(item: &Item) -> PanelRow {
    let (label, mark) = look(item.state);
    PanelRow {
        value: item.key.clone(),
        title: item.title.clone(),
        detail: match item.section.as_str() {
            "" => label.into(),
            section => format!("{label} · {section}"),
        },
        mark,
        ..PanelRow::default()
    }
}

fn summary(items: &[Item]) -> Summary {
    let part = |label: &str, state| SummaryPart {
        label: label.into(),
        count: count(items, state),
        mark: look(state).1,
    };
    let (done, total) = (count(items, State::Done), items.len());
    Summary {
        title: format!(
            "Completato {}% · {done} di {total}",
            done * 100 / total.max(1)
        ),
        parts: vec![
            part("Fatte", State::Done),
            part("In corso", State::Doing),
            part("Da fare", State::Todo),
        ],
    }
}

/// Il messaggio per l'assistente. Si vede anche nella conversazione.
fn assignment(text: &str, item: &Item) -> String {
    let section = match item.section.as_str() {
        "" => String::new(),
        section => format!(", sezione «{section}»"),
    };
    format!(
        "Porta a termine questa voce di `{FILE}`{section}:\n\n{}\n\n\
         Occupati solo di questa. Quando è finita e verificata, segnala in `{FILE}` con `[x]` \
         senza cambiare il resto del file. Se non riesci a finirla lascia `[~]` e spiega cosa \
         manca.",
        text[item.block.clone()].trim_end()
    )
}

fn generation(goal: &str, exists: bool) -> String {
    let start = match exists {
        true => format!(
            "Aggiorna `{FILE}`, nella cartella principale del progetto: aggiungi ciò che manca e \
             conserva le voci esistenti con il loro stato."
        ),
        false => format!(
            "Esamina il progetto e crea `{FILE}` nella sua cartella principale, con le cose da \
             fare."
        ),
    };
    let goal = match goal {
        "" => String::new(),
        goal => format!("\n\nObiettivo:\n{goal}"),
    };
    format!(
        "{start}{goal}\n\nScrivi una voce per riga come `- [ ] cosa fare`, raggruppate sotto \
         titoli `##`. Ogni voce deve potersi svolgere da sola; i dettagli vanno nelle righe \
         sotto, rientrate. Gli stati sono `[ ]` da fare, `[~]` in corso, `[x]` fatta. Per ora \
         scrivi solo il file, senza svolgere le voci."
    )
}

#[cfg(test)]
mod tests;
