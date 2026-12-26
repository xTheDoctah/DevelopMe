//! Claude come assistente nel progetto, usando il comando `claude` (Claude Code)
//! installato e il suo accesso.
//!
//! Il programma parte con il primo messaggio e resta in ascolto: messaggi, permessi e
//! risposte sono righe JSON. Prima di cambiare file o eseguire comandi chiede qui.

use std::{
    collections::{HashMap, VecDeque},
    env,
    path::{Path, PathBuf},
};

use developme_plugin_api::{
    API_VERSION, Action, Chat, ChatEntry, ChatKind, Choice, Command, DockSide, DocumentSnapshot,
    Event, Manifest, Panel, PanelButton, PanelContent, PanelEvent, Plugin, Process, ProcessOutput,
    Response, chat,
};
use serde_json::{Value, json};

const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.4" stroke-linecap="round"><path d="M8 1.8v12.4M1.8 8h12.4M3.6 3.6l8.8 8.8M12.4 3.6l-8.8 8.8"/></svg>"#;
const PANEL: &str = "chat";
const PROCESS: &str = "claude";
const MODEL: &str = "model";
/// Gli strumenti che cambiano un file indicato per nome.
const EDITS: [&str; 3] = ["Edit", "Write", "NotebookEdit"];
const INSTRUCTIONS: &str = "You are running in a side panel of the Fucina code editor. An \
    <editor> block in a message says what the user is looking at; it is context, not a request. \
    The panel is narrow and renders headings, lists, bold and code, but not tables.";

type Actions = Result<Vec<Action>, String>;

#[derive(Default)]
pub struct Claude {
    project: Option<PathBuf>,
    entries: Vec<ChatEntry>,
    /// Il programma è avviato.
    running: bool,
    /// Sta rispondendo.
    busy: bool,
    /// Gli è stato chiesto di fermarsi. La seconda volta si chiude il programma.
    interrupting: bool,
    /// La conversazione da riprendere se il programma si chiude.
    session: Option<String>,
    /// `None` è quello scelto in Claude Code.
    model: Option<String>,
    /// Se caricare hook e server MCP del progetto. `None` finché non si è deciso.
    trusted: Option<bool>,
    /// Il messaggio da mandare dopo quella decisione.
    waiting: Option<Value>,
    /// I permessi chiesti. Si mostra il primo.
    requests: VecDeque<Request>,
    /// Le modifiche ai file del progetto non si chiedono più.
    trust_edits: bool,
    /// Il messaggio che sta arrivando a pezzi.
    streamed: String,
    streaming: bool,
    /// Dove si vede ogni strumento usato.
    tools: HashMap<String, usize>,
}

struct Request {
    id: String,
    tool: String,
    input: Value,
}

impl Plugin for Claude {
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
            id: "claude".into(),
            name: "Claude".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            menu: false,
            panels: vec![Panel {
                id: PANEL.into(),
                title: "Claude".into(),
                icon: ICON.into(),
                side: DockSide::Right,
                default_keys: Some(format!("{modifier}-6")),
            }],
            commands: vec![
                command("ask", "Claude: chiedi sul file aperto o sulla selezione"),
                command("new", "Claude: nuova conversazione"),
                command("model", "Claude: scegli il modello…"),
            ],
        }
    }

    fn on_event(&mut self, event: Event, document: &DocumentSnapshot) -> Actions {
        if event != Event::ProjectChanged || self.project == document.project {
            return Ok(Vec::new());
        }
        let model = self.model.take();
        *self = Self {
            project: document.project.clone(),
            model,
            ..Self::default()
        };
        Ok(vec![Action::StopProcess(PROCESS.into()), self.panel()])
    }

    fn run_command(&mut self, command: &str, _: &DocumentSnapshot) -> Actions {
        Ok(match command {
            "new" => self.restart(),
            "model" => vec![self.choose_model()],
            _ => vec![self.panel(), Action::ShowPanel(PANEL.into())],
        })
    }

    fn on_panel(&mut self, _: &str, event: PanelEvent, document: &DocumentSnapshot) -> Actions {
        self.project = document.project.clone();
        let PanelEvent::ButtonPressed { button, input, .. } = event else {
            return Ok(vec![self.panel()]);
        };
        match button.as_str() {
            "send" => self.send(&input, document),
            "stop" => Ok(self.stop()),
            "new" => Ok(self.restart()),
            "model" => Ok(vec![self.choose_model()]),
            "trust" | "distrust" => {
                self.trusted = Some(button == "trust");
                self.entries.pop();
                match self.waiting.take() {
                    Some(message) => self.deliver(message),
                    None => Ok(vec![self.panel()]),
                }
            }
            "allow" | "allow-edits" | "deny" => Ok(self.answer(&button)),
            _ => Ok(Vec::new()),
        }
    }

    fn on_task(&mut self, text: &str, document: &DocumentSnapshot) -> Actions {
        self.project = document.project.clone();
        if self.busy || self.waiting.is_some() {
            return Err("sta già lavorando: aspetta che finisca o fermalo".into());
        }
        // Il file aperto non c'entra con il compito.
        let mut actions = self.start(String::new(), text, text.to_owned())?;
        actions.push(Action::ShowPanel(PANEL.into()));
        Ok(actions)
    }

    fn on_response(&mut self, callback: &str, response: Response, _: &DocumentSnapshot) -> Actions {
        Ok(match (callback, response) {
            (PROCESS, Response::Lines(lines)) => {
                let mut actions = Vec::new();
                for line in lines {
                    // Le righe che non sono JSON sono avvisi per chi usa il terminale.
                    if let Ok(message) = serde_json::from_str(&line) {
                        self.receive(&message, &mut actions);
                    }
                }
                actions.push(self.panel());
                actions
            }
            (PROCESS, Response::Process(output)) => self.ended(&output),
            (MODEL, Response::Text(model)) => {
                self.model = (!model.is_empty()).then_some(model);
                // Riparte con il nuovo modello al prossimo messaggio, dalla stessa conversazione.
                self.running = false;
                vec![Action::StopProcess(PROCESS.into()), self.panel()]
            }
            _ => Vec::new(),
        })
    }
}

impl Claude {
    fn send(&mut self, text: &str, document: &DocumentSnapshot) -> Actions {
        let text = text.trim();
        if text.is_empty() || self.busy || self.waiting.is_some() {
            return Ok(Vec::new());
        }
        let (title, content) = match chat::context(document) {
            Some((title, about)) => (title, format!("<editor>\n{about}\n</editor>\n\n{text}")),
            None => (String::new(), text.to_owned()),
        };
        let mut actions = self.start(title, text, content)?;
        actions.insert(0, Action::ClearPanelInput(PANEL.into()));
        Ok(actions)
    }

    /// Mostra `text` nella conversazione e manda `content` a Claude.
    fn start(&mut self, title: String, text: &str, content: String) -> Actions {
        let Some(project) = &self.project else {
            return Err("apri prima un progetto".into());
        };
        let message = json!({"type": "user", "message": {"role": "user", "content": content}});
        let configured = has_configuration(project);
        self.entries
            .push(ChatEntry::new(ChatKind::User, title, text));
        if self.trusted.is_none() && configured {
            let mut question = ChatEntry::new(
                ChatKind::Question,
                "Ti fidi di questo progetto?",
                "Contiene una configurazione di Claude Code, che può eseguire comandi da sola \
                 (hook e server MCP). Senza, Claude non legge nemmeno il `CLAUDE.md` del progetto.",
            );
            question.buttons = vec![
                button("trust", "Mi fido"),
                button("distrust", "Continua senza"),
            ];
            self.entries.push(question);
            self.waiting = Some(message);
            return Ok(vec![self.panel()]);
        }
        self.deliver(message)
    }

    fn deliver(&mut self, message: Value) -> Actions {
        let mut actions = Vec::new();
        if !self.running {
            match self.process() {
                Ok(process) => actions.push(Action::StartProcess(process)),
                Err(error) => {
                    self.fail("Claude non è partito", error);
                    return Ok(vec![self.panel()]);
                }
            }
            self.running = true;
        }
        self.busy = true;
        self.interrupting = false;
        actions.push(write(&message));
        actions.push(self.panel());
        Ok(actions)
    }

    fn process(&self) -> Result<Process, String> {
        let program = find_program().ok_or(
            "Claude Code non è installato. Le istruzioni sono su claude.com/claude-code; poi \
             esegui `claude` una volta in un terminale per accedere.",
        )?;
        let mut arguments = [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--permission-prompt-tool",
            "stdio",
            "--permission-mode",
            "default",
            // Le domande a scelta non hanno un posto nel pannello: le fa nel testo.
            "--disallowedTools",
            "AskUserQuestion",
            "--append-system-prompt",
            INSTRUCTIONS,
        ]
        .map(str::to_owned)
        .to_vec();
        if self.trusted == Some(false) {
            arguments.extend(["--setting-sources", "user", "--strict-mcp-config"].map(Into::into));
        }
        if let Some(model) = &self.model {
            arguments.extend(["--model".into(), model.clone()]);
        }
        if let Some(session) = &self.session {
            arguments.extend(["--resume".into(), session.clone()]);
        }
        Ok(Process {
            program: program.display().to_string(),
            arguments,
            directory: self.project.clone().unwrap_or_default(),
            callback: PROCESS.into(),
            ..Process::default()
        })
    }

    fn stop(&mut self) -> Vec<Action> {
        if !self.busy {
            return Vec::new();
        }
        if self.interrupting {
            self.running = false;
            self.settle();
            return vec![Action::StopProcess(PROCESS.into()), self.panel()];
        }
        self.interrupting = true;
        let interrupt = json!({"type": "control_request", "request_id": "interrupt",
            "request": {"subtype": "interrupt"}});
        vec![write(&interrupt), self.panel()]
    }

    /// Il turno è finito, bene o male.
    fn settle(&mut self) {
        self.busy = false;
        self.interrupting = false;
        self.streaming = false;
        self.requests.clear();
        self.tools.clear();
    }

    fn restart(&mut self) -> Vec<Action> {
        *self = Self {
            project: self.project.take(),
            model: self.model.take(),
            trusted: self.trusted,
            ..Self::default()
        };
        vec![
            Action::StopProcess(PROCESS.into()),
            self.panel(),
            Action::ShowPanel(PANEL.into()),
        ]
    }

    fn choose_model(&self) -> Action {
        if self.busy {
            return Action::ShowError("Claude: aspetta la fine della risposta o fermala".into());
        }
        let choice = |value: &str, title: &str, detail: &str| Choice {
            value: value.into(),
            title: title.into(),
            detail: detail.into(),
        };
        Action::Choose {
            title: "Modello di Claude".into(),
            choices: vec![
                choice("", "Predefinito", "quello scelto in Claude Code"),
                choice("fable", "Fable", "il più capace"),
                choice("opus", "Opus", "per i lavori difficili"),
                choice("sonnet", "Sonnet", "equilibrato"),
                choice("haiku", "Haiku", "il più veloce"),
            ],
            callback: MODEL.into(),
        }
    }

    fn receive(&mut self, message: &Value, actions: &mut Vec<Action>) {
        // I sottoagenti raccontano il loro lavoro: qui basta ciò che dice Claude.
        let is_nested = message["parent_tool_use_id"].is_string();
        match message["type"].as_str().unwrap_or_default() {
            "system" if message["subtype"] == "init" => {
                self.session = message["session_id"].as_str().map(str::to_owned);
            }
            "stream_event" if !is_nested => self.stream(&message["event"]),
            "assistant" if !is_nested => self.assistant(&message["message"], actions),
            "user" if !is_nested => self.tool_results(&message["message"], actions),
            "control_request" => self.requested(message, actions),
            "control_cancel_request" => {
                self.requests
                    .retain(|request| message["request_id"].as_str() != Some(request.id.as_str()));
            }
            "result" => {
                let failed = message["is_error"] == true || message["subtype"] != "success";
                if failed && !self.interrupting {
                    let text = message["result"].as_str().filter(|text| !text.is_empty());
                    let errors = message["errors"].as_array().into_iter().flatten();
                    let errors: Vec<_> = errors.filter_map(Value::as_str).collect();
                    let text = text.map_or_else(|| errors.join("\n"), str::to_owned);
                    // Certi errori arrivano anche come risposta: si mostrano una volta.
                    if self.entries.last().is_some_and(|entry| entry.text == text) {
                        self.entries.pop();
                    }
                    self.fail("Claude si è fermato", text);
                }
                self.settle();
                actions.push(Action::RefreshProject);
            }
            _ => {}
        }
    }

    fn stream(&mut self, event: &Value) {
        match event["type"].as_str().unwrap_or_default() {
            "message_start" => {
                let id = event["message"]["id"].as_str().unwrap_or_default();
                self.streamed = id.to_owned();
            }
            "content_block_start" if event["content_block"]["type"] == "text" => {
                self.entries.push(ChatEntry::default());
                self.streaming = true;
            }
            "content_block_delta" if self.streaming => {
                if let (Some(text), Some(entry)) =
                    (event["delta"]["text"].as_str(), self.entries.last_mut())
                {
                    entry.text += text;
                }
            }
            "content_block_stop" => self.streaming = false,
            _ => {}
        }
    }

    fn assistant(&mut self, message: &Value, actions: &mut Vec<Action>) {
        let streamed = message["id"].as_str() == Some(self.streamed.as_str());
        for block in message["content"].as_array().into_iter().flatten() {
            match block["type"].as_str().unwrap_or_default() {
                // Gli avvisi di Claude Code non arrivano a pezzi come le risposte.
                "text" if !streamed => {
                    let text = block["text"].as_str().unwrap_or_default();
                    self.entries
                        .push(ChatEntry::new(ChatKind::Assistant, "", text));
                }
                "tool_use" => {
                    let name = block["name"].as_str().unwrap_or_default();
                    let title = self.describe(name, &block["input"]);
                    if let Some(id) = block["id"].as_str() {
                        self.tools.insert(id.to_owned(), self.entries.len());
                    }
                    self.entries
                        .push(ChatEntry::new(ChatKind::Tool, title, String::new()));
                    // Può essere già permesso dalle impostazioni, e quindi non chiederlo.
                    actions.extend(self.record(name, &block["input"]));
                }
                _ => {}
            }
        }
    }

    fn tool_results(&mut self, message: &Value, actions: &mut Vec<Action>) {
        for block in message["content"].as_array().into_iter().flatten() {
            if block["type"] != "tool_result" {
                continue;
            }
            let id = block["tool_use_id"].as_str().unwrap_or_default();
            let Some(entry) = (self.tools.remove(id)).and_then(|at| self.entries.get_mut(at))
            else {
                continue;
            };
            if block["is_error"] == true {
                entry.title += " — non riuscito";
                let text = match &block["content"] {
                    Value::String(text) => text.clone(),
                    parts => parts[0]["text"].as_str().unwrap_or_default().to_owned(),
                };
                let text: Vec<_> = text.lines().take(8).collect();
                entry.text = chat::fenced("", &text.join("\n"));
            }
            actions.push(Action::ReloadFiles);
        }
    }

    fn requested(&mut self, message: &Value, actions: &mut Vec<Action>) {
        let id = message["request_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let request = &message["request"];
        if request["subtype"] != "can_use_tool" {
            // Senza una risposta resterebbe in attesa per sempre.
            actions.push(write(&json!({"type": "control_response", "response":
                {"subtype": "error", "request_id": id, "error": "not supported by Fucina"}})));
            return;
        }
        let request = Request {
            id,
            tool: request["tool_name"].as_str().unwrap_or_default().to_owned(),
            input: request["input"].clone(),
        };
        if self.trust_edits && self.is_ordinary_edit(&request) {
            actions.extend(self.allow(&request));
        } else {
            self.requests.push_back(request);
        }
    }

    fn is_ordinary_edit(&self, request: &Request) -> bool {
        let project = self.project.as_deref();
        EDITS.contains(&request.tool.as_str())
            && edited_file(&request.input)
                .zip(project)
                .is_some_and(|(file, project)| chat::is_ordinary(project, &file))
    }

    fn answer(&mut self, button: &str) -> Vec<Action> {
        let Some(request) = self.requests.pop_front() else {
            return Vec::new();
        };
        let mut actions = Vec::new();
        if button == "deny" {
            actions.push(respond(
                &request.id,
                json!({"behavior": "deny", "message": "The user declined this action."}),
            ));
        } else {
            actions.extend(self.allow(&request));
        }
        if button == "allow-edits" {
            self.trust_edits = true;
            // Anche quelle già in attesa.
            for request in std::mem::take(&mut self.requests) {
                if self.is_ordinary_edit(&request) {
                    actions.extend(self.allow(&request));
                } else {
                    self.requests.push_back(request);
                }
            }
        }
        actions.push(self.panel());
        actions
    }

    /// Prima mette al sicuro il file com'è, poi dà il permesso.
    fn allow(&self, request: &Request) -> Vec<Action> {
        let answer = json!({"behavior": "allow", "updatedInput": request.input});
        let mut actions = self.record(&request.tool, &request.input);
        actions.push(respond(&request.id, answer));
        actions
    }

    fn record(&self, tool: &str, input: &Value) -> Vec<Action> {
        let file = edited_file(input).filter(|_| EDITS.contains(&tool));
        let record = |path| Action::RecordHistory {
            paths: vec![path],
            label: "Prima di Claude".into(),
        };
        file.map(record).into_iter().collect()
    }

    fn describe(&self, tool: &str, input: &Value) -> String {
        let text = |name: &str| input[name].as_str().unwrap_or_default();
        let file = || {
            let path = edited_file(input).unwrap_or_default();
            chat::shown(&path, self.project.as_deref())
        };
        match tool {
            "Read" => format!("Legge {}", file()),
            "Edit" | "NotebookEdit" => format!("Modifica {}", file()),
            "Write" => format!("Scrive {}", file()),
            "Grep" | "Glob" => format!("Cerca {}", text("pattern")),
            "Bash" | "PowerShell" => {
                let command = text("command");
                let mut lines = command.lines();
                let first = lines.next().unwrap_or_default();
                let more = if lines.next().is_some() { " …" } else { "" };
                format!("Esegue {first}{more}")
            }
            "WebFetch" => format!("Apre {}", text("url")),
            "WebSearch" => format!("Cerca sul web {}", text("query")),
            "Task" | "Agent" => format!("Affida a un sottoagente: {}", text("description")),
            "ExitPlanMode" => "Propone un piano".into(),
            _ => format!("Usa {tool}"),
        }
    }

    fn question(&self, request: &Request) -> ChatEntry {
        let text = |name: &str| request.input[name].as_str().unwrap_or_default();
        let details = match request.tool.as_str() {
            "Edit" => chat::change(text("old_string"), text("new_string")),
            "Write" => chat::fenced("", text("content")),
            "Bash" | "PowerShell" => {
                let command = chat::fenced("", text("command"));
                format!("{}\n\n{command}", text("description"))
            }
            "ExitPlanMode" => text("plan").to_owned(),
            _ => {
                let input = serde_json::to_string_pretty(&request.input);
                chat::fenced("json", &input.unwrap_or_default())
            }
        };
        let title = format!("Permetti? {}", self.describe(&request.tool, &request.input));
        let mut question = ChatEntry::new(ChatKind::Question, title, details);
        question.buttons.push(button("allow", "Permetti"));
        if self.is_ordinary_edit(request) {
            question
                .buttons
                .push(button("allow-edits", "Permetti tutte le modifiche"));
        }
        question.buttons.push(button("deny", "Rifiuta"));
        question
    }

    fn ended(&mut self, output: &ProcessOutput) -> Vec<Action> {
        self.running = false;
        if self.busy {
            let error = match output.stderr.as_str() {
                "" => "Il programma si è chiuso senza spiegazioni.",
                error => error,
            };
            // Una conversazione che non si trova più non va richiesta all'infinito.
            if error.contains("No conversation found") {
                self.session = None;
            }
            self.fail("Claude si è chiuso", chat::fenced("", error));
        }
        self.settle();
        vec![self.panel(), Action::RefreshProject]
    }

    fn fail(&mut self, title: &str, text: impl Into<String>) {
        self.entries
            .push(ChatEntry::new(ChatKind::Error, title, text));
    }

    fn panel(&self) -> Action {
        let mut entries = self.entries.clone();
        entries.extend(self.requests.front().map(|request| self.question(request)));
        let busy = match () {
            _ if !self.requests.is_empty() => Some("Aspetta una tua risposta"),
            _ if self.interrupting => Some("Si sta fermando…"),
            _ if self.busy => Some("Al lavoro…"),
            _ => None,
        };
        let action = match self.busy {
            true if self.interrupting => button("stop", "Forza la chiusura"),
            true => button("stop", "Ferma"),
            false => button("send", "Invia"),
        };
        let model = self.model.as_deref().unwrap_or("predefinito");
        Action::SetPanel {
            panel: PANEL.into(),
            content: PanelContent {
                empty: "Chiedi a Claude di spiegare, correggere o scrivere codice. Vede il file \
                        aperto e la selezione, e chiede prima di cambiare qualcosa."
                    .into(),
                input: Some("Messaggio (Invio per spedire, Maiusc+Invio per andare a capo)".into()),
                buttons: vec![
                    action,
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

fn button(value: &str, title: &str) -> PanelButton {
    PanelButton {
        value: value.into(),
        title: title.into(),
    }
}

fn write(message: &Value) -> Action {
    Action::WriteProcess {
        callback: PROCESS.into(),
        text: format!("{message}\n"),
    }
}

fn respond(id: &str, response: Value) -> Action {
    write(&json!({"type": "control_response", "response":
        {"subtype": "success", "request_id": id, "response": response}}))
}

fn edited_file(input: &Value) -> Option<PathBuf> {
    let path = input["file_path"].as_str();
    Some(path.or(input["notebook_path"].as_str())?.into())
}

/// Il progetto, o una cartella che lo contiene, ha impostazioni di Claude Code. Quella
/// dell'utente non conta.
fn has_configuration(project: &Path) -> bool {
    let home = env::home_dir();
    let folders = project
        .ancestors()
        .take_while(|folder| Some(*folder) != home.as_deref());
    folders
        .into_iter()
        .any(|folder| folder.join(".claude").exists() || folder.join(".mcp.json").exists())
}

/// Un'app avviata dal menu non vede il `PATH` della shell: cerca anche dove si installa.
fn find_program() -> Option<PathBuf> {
    let names: &[&str] = match cfg!(windows) {
        true => &["claude.exe", "claude.cmd"],
        false => &["claude"],
    };
    let path = env::var_os("PATH").unwrap_or_default();
    let mut folders: Vec<_> = env::split_paths(&path).collect();
    if let Some(home) = env::home_dir() {
        folders.extend([".local/bin", ".claude/local", ".npm-global/bin"].map(|at| home.join(at)));
    }
    if let Some(roaming) = env::var_os("APPDATA") {
        folders.push(PathBuf::from(roaming).join("npm"));
    }
    if cfg!(unix) {
        folders.extend(["/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
    }
    folders
        .iter()
        .flat_map(|folder| names.iter().map(move |name| folder.join(name)))
        .find(|program| program.is_absolute() && program.is_file())
}

#[cfg(test)]
mod tests;
