//! Un assistente nel progetto con un modello che gira su questo computer, tramite Ollama
//! o LM Studio.
//!
//! Al contrario del plugin Claude, il ciclo dell'agente è qui: il modello chiede uno
//! strumento alla volta, il plugin lo esegue e gli rimanda il risultato. Istruzioni e
//! strumenti sono pochi e brevi, perché i modelli locali hanno poco spazio.

mod server;
mod tools;

use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
};

use developme_plugin_api::{
    API_VERSION, Action, Chat, ChatEntry, ChatKind, Choice, Command, DockSide, DocumentSnapshot,
    Event, Manifest, Panel, PanelButton, PanelContent, PanelEvent, Plugin, Process, ProcessOutput,
    Response, chat,
};

use server::{Answer, Model, SERVERS};
use tools::{Call, Step};

const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"><path d="M4 4h8v8H4z"/><path d="M6.5 6.5h3v3h-3zM6 4V1.8M10 4V1.8M6 14.2V12M10 14.2V12M4 6H1.8M4 10H1.8M14.2 6H12M14.2 10H12"/></svg>"#;
const PANEL: &str = "chat";
/// La richiesta al modello.
const ANSWER: &str = "answer";
/// Un comando chiesto dal modello.
const COMMAND: &str = "command";
const WRITE: &str = "write";
const CHOICE: &str = "choice";
const FILL_CHOICE: &str = "fill-choice";
/// Il testo da proporre mentre l'utente scrive.
const FILL: &str = "fill";
/// Quanto codice prima e dopo il cursore vede chi completa, in byte.
const BEFORE: usize = 6_000;
const AFTER: usize = 2_000;
/// I valori conservati tra un avvio e l'altro.
const MODEL_KEY: &str = "model";
const FILL_KEY: &str = "completion";
const OLLAMA_KEY: &str = "ollama";
/// Seguito dal numero del server.
const MODELS: &str = "models:";
/// Un modello confuso può continuare a chiedere strumenti all'infinito.
const MAX_STEPS: usize = 40;

#[derive(Clone, Copy)]
enum Purpose {
    Chat,
    Fill,
}

type Actions = Result<Vec<Action>, String>;

/// La conversazione come la vede il modello.
#[derive(Debug, Clone, PartialEq)]
enum Message {
    User(String),
    Assistant { text: String, calls: Vec<Call> },
    Tool { call: Call, result: String },
}

#[derive(Default)]
pub struct LocalModel {
    project: Option<PathBuf>,
    models: Vec<Model>,
    model: Option<Model>,
    /// [`Model::key`] dell'ultimo scelto, anche se ora non si trova.
    preferred: Option<String>,
    /// Il modello di Ollama che completa il codice. Lo sceglie l'utente: altrimenti si
    /// occuperebbe la scheda grafica senza che l'abbia chiesto.
    fill: Option<String>,
    /// Il codice dopo il cursore dell'ultima richiesta.
    after: String,
    /// Quanti server non hanno ancora detto quali modelli hanno.
    searching: usize,
    /// Mostrare la scelta quando hanno risposto tutti.
    choosing: Option<Purpose>,
    entries: Vec<ChatEntry>,
    messages: Vec<Message>,
    answer: Option<Answer>,
    /// Gli strumenti chiesti e non ancora eseguiti. Il primo può aspettare un permesso.
    calls: VecDeque<Call>,
    question: Option<ChatEntry>,
    /// Ciò che ha scritto il comando in corso.
    output: String,
    busy: bool,
    steps: usize,
    trust_edits: bool,
    /// Un compito arrivato prima di sapere quali modelli ci sono.
    task: Option<String>,
    /// Il modello scelto non sa usare gli strumenti: può solo rispondere.
    without_tools: bool,
}

impl Plugin for LocalModel {
    fn manifest(&self) -> Manifest {
        let modifier = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "alt"
        };
        let command = |id: &str, title: &str| Command {
            id: id.into(),
            title: title.into(),
            default_keys: None,
            for_files: false,
        };
        Manifest {
            api_version: API_VERSION,
            id: "local-model".into(),
            name: "Modello locale".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            menu: false,
            panels: vec![Panel {
                id: PANEL.into(),
                title: "Modello locale".into(),
                icon: ICON.into(),
                side: DockSide::Right,
                default_keys: Some(format!("{modifier}-7")),
            }],
            commands: vec![
                command(
                    "ask",
                    "Modello locale: chiedi sul file aperto o sulla selezione",
                ),
                command("new", "Modello locale: nuova conversazione"),
                command("model", "Modello locale: scegli il modello…"),
                command(
                    "completion",
                    "Modello locale: scegli chi completa il codice…",
                ),
            ],
        }
    }

    fn restore(&mut self, memory: &BTreeMap<String, String>) {
        self.preferred = memory.get(MODEL_KEY).cloned();
        self.fill = memory.get(FILL_KEY).cloned();
        if let Some(address) = memory.get(OLLAMA_KEY) {
            server::set_ollama_address(address);
        }
    }

    fn wants_typing(&self) -> bool {
        self.fill.is_some()
    }

    fn on_typing(&mut self, document: &DocumentSnapshot) -> Actions {
        let Some(model) = &self.fill else {
            return Ok(Vec::new());
        };
        let text = &document.text;
        let cursor = document.selection.end;
        let line_end = text[cursor..].lines().next().unwrap_or_default();
        let from = text.ceil_char_boundary(cursor.saturating_sub(BEFORE));
        let to = text.floor_char_boundary((cursor + AFTER).min(text.len()));
        let before = &text[from..cursor];
        // L'editor propone solo in fondo alla riga.
        if !document.selection.is_empty() || !line_end.trim().is_empty() || before.trim().is_empty()
        {
            return Ok(vec![Action::StopProcess(FILL.into())]);
        }
        self.after = text[cursor..to].to_owned();
        let chat = self.model.as_ref().map(Model::key);
        let chats = chat.or_else(|| self.preferred.clone()) == Some(server::ollama_key(model));
        let mut process = server::fill_in(model, before, &self.after, chats);
        process.callback = FILL.into();
        // Sostituisce la richiesta precedente, che il server smette di elaborare.
        Ok(vec![Action::StartProcess(process)])
    }

    fn on_event(&mut self, event: Event, document: &DocumentSnapshot) -> Actions {
        if event != Event::ProjectChanged || self.project == document.project {
            return Ok(Vec::new());
        }
        self.project = document.project.clone();
        Ok(self.restart())
    }

    fn run_command(&mut self, command: &str, _: &DocumentSnapshot) -> Actions {
        Ok(match command {
            "model" => self.choose_model(Purpose::Chat),
            "completion" => self.choose_model(Purpose::Fill),
            "new" => {
                let mut actions = self.restart();
                actions.push(Action::ShowPanel(PANEL.into()));
                actions
            }
            _ => vec![self.panel(), Action::ShowPanel(PANEL.into())],
        })
    }

    fn on_panel(&mut self, _: &str, event: PanelEvent, document: &DocumentSnapshot) -> Actions {
        self.project = document.project.clone();
        let PanelEvent::ButtonPressed { button, input, .. } = event else {
            let mut actions = vec![self.panel()];
            if self.model.is_none() {
                actions.extend(self.search());
            }
            return Ok(actions);
        };
        match button.as_str() {
            "send" => self.send(&input, document),
            "stop" => Ok(self.stop()),
            "new" => Ok(self.restart()),
            "model" => Ok(self.choose_model(Purpose::Chat)),
            "allow" | "allow-edits" | "deny" => Ok(self.permission(&button)),
            _ => Ok(Vec::new()),
        }
    }

    fn on_task(&mut self, text: &str, document: &DocumentSnapshot) -> Actions {
        self.project = document.project.clone();
        if self.project.is_none() {
            return Err("apri prima un progetto".into());
        }
        if self.busy || self.task.is_some() {
            return Err("sta già lavorando: aspetta che finisca o fermalo".into());
        }
        let mut actions = if self.model.is_none() {
            self.task = Some(text.to_owned());
            self.search()
        } else {
            // Il file aperto non c'entra con il compito.
            self.start(String::new(), text, text.to_owned())
        };
        actions.push(Action::ShowPanel(PANEL.into()));
        Ok(actions)
    }

    fn on_response(&mut self, callback: &str, response: Response, _: &DocumentSnapshot) -> Actions {
        Ok(match (callback, response) {
            (ANSWER, Response::Lines(lines)) => {
                if let Some(answer) = &mut self.answer {
                    lines.iter().for_each(|line| answer.receive(line));
                }
                vec![self.panel()]
            }
            (ANSWER, Response::Process(output)) => self.answered(&output),
            (COMMAND, Response::Lines(lines)) => {
                for line in lines {
                    self.output += &line;
                    self.output.push('\n');
                }
                Vec::new()
            }
            (COMMAND, Response::Process(output)) => {
                let printed = std::mem::take(&mut self.output);
                let status = if output.success { "ok" } else { "failed" };
                let result = format!("Exit status: {status}\n{printed}\n{}", output.stderr);
                let mut actions = self.done(result.trim().to_owned(), output.success);
                actions.push(Action::ReloadFiles);
                actions
            }
            (WRITE, Response::Process(output)) => match output.success {
                true => self.done("Done.".into(), true),
                false => self.done(format!("Error: {}", output.stderr), false),
            },
            (FILL, Response::Lines(lines)) => {
                match server::filled_in(&lines.concat(), &self.after) {
                    Ok(text) => vec![Action::Suggest(text)],
                    Err(error) => {
                        // Non ripete l'errore a ogni parola.
                        self.fill = None;
                        let text = format!("Completamento sospeso fino al riavvio: {error}");
                        vec![Action::ShowError(text)]
                    }
                }
            }
            (CHOICE, Response::Text(key)) => {
                let chosen = self.models.iter().find(|model| model.key() == key);
                self.use_model(chosen.cloned());
                self.preferred = Some(key.clone());
                let (key, value) = (MODEL_KEY.into(), Some(key));
                vec![Action::Remember { key, value }, self.panel()]
            }
            (FILL_CHOICE, Response::Text(name)) => {
                self.fill = Some(name).filter(|name| !name.is_empty());
                let (key, value) = (FILL_KEY.into(), self.fill.clone());
                vec![
                    Action::StopProcess(FILL.into()),
                    Action::Remember { key, value },
                ]
            }
            (_, Response::Process(output)) => match callback.strip_prefix(MODELS) {
                Some(server) => self.found(server.parse().unwrap_or_default(), &output),
                None => Vec::new(),
            },
            _ => Vec::new(),
        })
    }
}

impl LocalModel {
    // --- Modelli ---

    fn search(&mut self) -> Vec<Action> {
        if self.searching > 0 {
            return Vec::new();
        }
        self.models.clear();
        self.searching = SERVERS.len();
        let searches = SERVERS.iter().enumerate();
        searches
            .map(|(index, server)| {
                let mut process = server.list_models();
                process.callback = format!("{MODELS}{index}");
                Action::RunProcess(process)
            })
            .collect()
    }

    fn found(&mut self, server: usize, output: &ProcessOutput) -> Vec<Action> {
        self.searching = self.searching.saturating_sub(1);
        if let Some(server) = SERVERS.get(server) {
            self.models.extend(server.models(&output.stdout));
        }
        if self.searching > 0 {
            return Vec::new();
        }
        if self.model.is_none() {
            let mut models = self.models.iter();
            let preferred = models.find(|model| Some(model.key()) == self.preferred);
            let able = self.models.iter().find(|model| model.tools);
            let chosen = preferred.or(able).or(self.models.first());
            self.use_model(chosen.cloned());
        }
        let mut actions = match self.task.take() {
            Some(text) if self.model.is_some() => self.start(String::new(), &text, text.clone()),
            Some(_) => self.fail("Il compito non è partito", NO_MODELS),
            None => vec![self.panel()],
        };
        if let Some(purpose) = self.choosing.take() {
            actions.push(self.choice(purpose));
        }
        actions
    }

    fn use_model(&mut self, model: Option<Model>) {
        self.without_tools = model.as_ref().is_some_and(|model| !model.tools);
        self.model = model;
    }

    fn choose_model(&mut self, purpose: Purpose) -> Vec<Action> {
        if self.busy && matches!(purpose, Purpose::Chat) {
            let text = "Modello locale: aspetta la fine della risposta o fermala";
            return vec![Action::ShowError(text.into())];
        }
        self.choosing = Some(purpose);
        self.search()
    }

    fn choice(&self, purpose: Purpose) -> Action {
        let choice = |value: String, title: &str, detail: &str| Choice {
            value,
            title: title.into(),
            detail: detail.into(),
        };
        let models = self.models.iter();
        let (title, choices, callback): (_, Vec<_>, _) = match purpose {
            Purpose::Chat => {
                let choices = models.map(|m| choice(m.key(), &m.name, m.server.name));
                ("Modello locale", choices.collect(), CHOICE)
            }
            Purpose::Fill => {
                let models = models.filter(|model| model.insert);
                let choices = models.map(|m| choice(m.name.clone(), &m.name, m.server.name));
                let mut choices: Vec<_> = choices.collect();
                if !choices.is_empty() || self.fill.is_some() {
                    choices.insert(0, choice(String::new(), "Disattivato", ""));
                }
                let title = "Chi completa il codice (resta caricato mentre scrivi)";
                (title, choices, FILL_CHOICE)
            }
        };
        if choices.is_empty() {
            return Action::ShowError(match purpose {
                Purpose::Chat => NO_MODELS.into(),
                Purpose::Fill => NO_FILL_MODELS.into(),
            });
        }
        Action::Choose {
            title: title.into(),
            choices,
            callback: callback.into(),
        }
    }

    // --- Conversazione ---

    fn restart(&mut self) -> Vec<Action> {
        *self = Self {
            project: self.project.take(),
            models: std::mem::take(&mut self.models),
            model: self.model.take(),
            preferred: self.preferred.take(),
            fill: self.fill.take(),
            choosing: self.choosing,
            searching: self.searching,
            without_tools: self.without_tools,
            ..Self::default()
        };
        vec![
            Action::StopProcess(ANSWER.into()),
            Action::StopProcess(COMMAND.into()),
            self.panel(),
        ]
    }

    fn send(&mut self, text: &str, document: &DocumentSnapshot) -> Actions {
        let text = text.trim();
        if text.is_empty() || self.busy {
            return Ok(Vec::new());
        }
        if self.project.is_none() {
            return Err("apri prima un progetto".into());
        }
        if self.model.is_none() {
            let mut actions = self.search();
            actions.push(Action::ShowError(NO_MODELS.into()));
            return Ok(actions);
        }
        let (title, content) = match chat::context(document) {
            Some((title, about)) => (title, format!("{text}\n\n<editor>\n{about}\n</editor>")),
            None => (String::new(), text.to_owned()),
        };
        let mut actions = vec![Action::ClearPanelInput(PANEL.into())];
        actions.extend(self.start(title, text, content));
        Ok(actions)
    }

    /// Mostra `text` nella conversazione e manda `content` al modello.
    fn start(&mut self, title: String, text: &str, content: String) -> Vec<Action> {
        self.entries
            .push(ChatEntry::new(ChatKind::User, title, text));
        self.messages.push(Message::User(content));
        self.steps = 0;
        self.ask()
    }

    fn ask(&mut self) -> Vec<Action> {
        let (Some(model), Some(project)) = (&self.model, &self.project) else {
            return Vec::new();
        };
        self.busy = true;
        self.steps += 1;
        self.answer = Some(Answer::default());
        let mut process = model.ask(&self.messages, project, !self.without_tools);
        process.callback = ANSWER.into();
        vec![Action::StartProcess(process), self.panel()]
    }

    fn answered(&mut self, output: &ProcessOutput) -> Vec<Action> {
        let answer = self.answer.take().unwrap_or_default();
        if !self.busy {
            return Vec::new();
        }
        if let Some(error) = answer.error(output) {
            if !self.without_tools && error.contains("does not support tools") {
                self.without_tools = true;
                self.entries.push(ChatEntry::new(
                    ChatKind::Tool,
                    "Questo modello non sa usare gli strumenti: risponde, ma non può leggere \
                     né modificare i file",
                    "",
                ));
                return self.ask();
            }
            return self.fail("Il modello non ha risposto", &error);
        }
        let (mut text, mut calls) = answer.finish();
        if calls.is_empty() && !self.without_tools {
            (text, calls) = tools::written_in(&text);
        }
        if text.is_empty() && calls.is_empty() {
            return self.fail(
                "Risposta vuota",
                "Forse la conversazione è troppo lunga per questo modello. Aumenta il suo \
                 contesto in Ollama o LM Studio, oppure cominciane una nuova.",
            );
        }
        if !text.is_empty() {
            self.entries
                .push(ChatEntry::new(ChatKind::Assistant, "", text.clone()));
        }
        self.calls = calls.iter().cloned().collect();
        self.messages.push(Message::Assistant { text, calls });
        self.next()
    }

    /// Il prossimo strumento, oppure di nuovo la parola al modello.
    fn next(&mut self) -> Vec<Action> {
        let Some(call) = self.calls.front().cloned() else {
            let last = self.messages.last();
            if !matches!(last, Some(Message::Tool { .. })) {
                self.busy = false;
                return vec![self.panel(), Action::RefreshProject];
            }
            if self.steps >= MAX_STEPS {
                let text = "Scrivi \"continua\" se stava andando nella direzione giusta.";
                return self.fail("Si è fermato dopo molti passaggi", text);
            }
            return self.ask();
        };
        let Some(project) = self.project.clone() else {
            return Vec::new();
        };
        self.entries
            .push(ChatEntry::new(ChatKind::Tool, call.describe(), ""));
        match tools::step(&call, &project) {
            Step::Done(result) => {
                let success = !result.starts_with("Error:");
                self.done(result, success)
            }
            Step::Write { path, .. } if self.trust_edits && chat::is_ordinary(&project, &path) => {
                self.perform()
            }
            Step::Write { path, change, .. } => {
                let mut buttons = vec![button("allow", "Permetti")];
                if chat::is_ordinary(&project, &path) {
                    buttons.push(button("allow-edits", "Permetti tutte le modifiche"));
                }
                self.wait(&call, change, buttons)
            }
            Step::Run(command) => {
                let command = chat::fenced("", &command);
                self.wait(&call, command, vec![button("allow", "Permetti")])
            }
        }
    }

    fn wait(&mut self, call: &Call, details: String, mut buttons: Vec<PanelButton>) -> Vec<Action> {
        // La domanda dice già cosa vuole fare.
        self.entries.pop();
        let title = format!("Permetti? {}", call.describe());
        buttons.push(button("deny", "Rifiuta"));
        self.question = Some(ChatEntry {
            buttons,
            ..ChatEntry::new(ChatKind::Question, title, details)
        });
        vec![self.panel()]
    }

    fn permission(&mut self, button: &str) -> Vec<Action> {
        let (Some(_), Some(call)) = (self.question.take(), self.calls.front()) else {
            return Vec::new();
        };
        self.entries
            .push(ChatEntry::new(ChatKind::Tool, call.describe(), ""));
        if button == "deny" {
            let result = "Error: the user declined this action. Do not retry it.";
            return self.done(result.into(), false);
        }
        self.trust_edits |= button == "allow-edits";
        self.perform()
    }

    /// Esegue il primo strumento in coda. Si ricontrolla tutto: mentre si aspettava il
    /// permesso il file può essere cambiato.
    fn perform(&mut self) -> Vec<Action> {
        let (Some(call), Some(project)) = (self.calls.front(), self.project.clone()) else {
            return Vec::new();
        };
        match tools::step(call, &project) {
            Step::Done(result) => self.done(result, false),
            Step::Write { path, text, .. } => vec![
                Action::WriteFile {
                    path,
                    text,
                    label: "Prima del modello locale".into(),
                    callback: WRITE.into(),
                },
                self.panel(),
            ],
            Step::Run(command) => {
                self.output.clear();
                let (program, arguments) = match cfg!(windows) {
                    true => ("cmd", vec!["/C".into(), command]),
                    false => ("sh", vec!["-c".into(), command]),
                };
                let process = Process {
                    program: program.into(),
                    arguments,
                    directory: project,
                    // Così un comando che legge l'ingresso non aspetta per sempre.
                    input: "\n".into(),
                    callback: COMMAND.into(),
                    ..Process::default()
                };
                vec![Action::StartProcess(process), self.panel()]
            }
        }
    }

    fn done(&mut self, result: String, success: bool) -> Vec<Action> {
        let Some(call) = self.calls.pop_front() else {
            return Vec::new();
        };
        if !success && let Some(entry) = self.entries.last_mut() {
            entry.title += " — non riuscito";
        }
        let result = tools::shorten(&result);
        self.messages.push(Message::Tool { call, result });
        self.next()
    }

    fn stop(&mut self) -> Vec<Action> {
        if !self.busy {
            return Vec::new();
        }
        if let Some(answer) = self.answer.take() {
            let (text, _) = answer.finish();
            if !text.is_empty() {
                self.entries
                    .push(ChatEntry::new(ChatKind::Assistant, "", text.clone()));
                self.messages.push(Message::Assistant {
                    text,
                    calls: Vec::new(),
                });
            }
        }
        // Ogni strumento chiesto deve avere un risultato.
        for call in std::mem::take(&mut self.calls) {
            let result = "Error: stopped by the user.".into();
            self.messages.push(Message::Tool { call, result });
        }
        self.question = None;
        self.busy = false;
        vec![
            Action::StopProcess(ANSWER.into()),
            Action::StopProcess(COMMAND.into()),
            self.panel(),
            Action::RefreshProject,
        ]
    }

    fn fail(&mut self, title: &str, text: &str) -> Vec<Action> {
        self.entries
            .push(ChatEntry::new(ChatKind::Error, title, text));
        self.busy = false;
        self.calls.clear();
        vec![self.panel(), Action::RefreshProject]
    }

    fn panel(&self) -> Action {
        let mut entries = self.entries.clone();
        if let Some(answer) = self
            .answer
            .as_ref()
            .filter(|answer| !answer.text.is_empty() && !tools::may_be_written(&answer.text))
        {
            entries.push(ChatEntry::new(ChatKind::Assistant, "", answer.text.clone()));
        }
        entries.extend(self.question.clone());
        let busy = match &self.answer {
            _ if !self.busy => None,
            _ if self.question.is_some() => Some("Aspetta una tua risposta"),
            Some(answer) if answer.thinking => Some("Sta ragionando…"),
            // La prima volta il modello va caricato in memoria.
            Some(answer) if answer.text.is_empty() => Some("Aspetto il modello…"),
            _ => Some("Al lavoro…"),
        };
        let model = match &self.model {
            Some(model) => model.name.as_str(),
            None if self.searching > 0 => "cerco…",
            None => "nessuno",
        };
        let local = (self.model.as_ref()).is_none_or(|model| model.server.is_on_this_computer());
        let place = match local {
            true => "Tutto resta su questo computer.",
            false => "Il codice va al computer indicato in OLLAMA_HOST.",
        };
        let empty = match self.model.is_none() && self.searching == 0 {
            true => NO_MODELS.to_owned(),
            false => format!(
                "Chiedi al modello di spiegare, correggere o scrivere codice. {place} Vede il \
                 file aperto e la selezione, e chiede prima di cambiare qualcosa."
            ),
        };
        Action::SetPanel {
            panel: PANEL.into(),
            content: PanelContent {
                empty,
                input: Some("Messaggio (Invio per spedire, Maiusc+Invio per andare a capo)".into()),
                buttons: vec![
                    match self.busy {
                        true => button("stop", "Ferma"),
                        false => button("send", "Invia"),
                    },
                    button("new", "Nuova"),
                    button("model", &format!("Modello: {model}")),
                ],
                chat: Some(Chat {
                    entries,
                    busy: busy.map(str::to_owned),
                }),
                ..PanelContent::default()
            },
        }
    }
}

const NO_MODELS: &str = "Nessun modello trovato. Avvia Ollama, oppure il server locale di LM \
    Studio, scarica un modello e premi Modello.";

const NO_FILL_MODELS: &str = "Per completare il codice serve Ollama con un modello adatto, per \
    esempio qwen2.5-coder";

fn button(value: &str, title: &str) -> PanelButton {
    PanelButton {
        value: value.into(),
        title: title.into(),
    }
}

#[cfg(test)]
mod tests;
