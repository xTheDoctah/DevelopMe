//! L'analisi del codice: tiene allineati i file aperti con i server dei linguaggi, e porta
//! nell'editor gli errori e i suggerimenti che rispondono.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use async_channel::Receiver;
use developme_core::{Document, TextEdit};
use developme_plugin_api::Process;
use gpui::{Context, Entity, EntityId, Pixels, Point, PromptButton, PromptLevel, Task, Window};
use serde_json::{Value, json};

use crate::{
    commands::{RestartAnalysis, ToggleAnalysis},
    completion::Item,
    console::ConsoleSpec,
    context_menu::MenuItem,
    editor::{Accepted, Diagnostic, Editor, Severity, Wanted},
    language_server::{self, Absent, Found},
    lsp::{self, Client, Incoming},
    process,
    settings::Settings,
    workspace::Workspace,
};

/// Dopo l'ultima modifica, prima di chiedere di nuovo gli errori.
const PAUSE: Duration = Duration::from_millis(200);
/// Oltre, a ogni modifica si spedirebbe troppo testo.
const LARGEST_FILE: usize = 2 * 1024 * 1024;
const INSTALL: &str = "npm install --global typescript-language-server";

/// Un file aperto che un server può analizzare.
struct File {
    editor: Entity<Editor>,
    path: PathBuf,
    language: &'static str,
    /// La cartella del suo server.
    base: PathBuf,
    /// Versione per il server e versione del documento dell'ultimo testo spedito.
    sent: Option<(i64, u64)>,
}

#[derive(Debug, Clone, PartialEq)]
enum State {
    /// Il progetto non usa TypeScript.
    Unused,
    /// Manca il programma da avviare.
    Absent,
    /// C'è, ma non si può avviare.
    Unavailable(String),
    /// Aspetta che l'utente decida se fidarsi del progetto.
    Waiting,
    /// L'utente non lo vuole in questo progetto.
    Off,
    Starting,
    Ready,
    Stopped(String),
}

struct Server {
    state: State,
    client: Option<Client>,
    triggers: Option<Rc<Vec<String>>>,
    /// Gli errori vanno chiesti: non li manda da solo.
    pull: bool,
    /// Un suggerimento può portare con sé altre modifiche, come un import.
    resolve: bool,
    _tasks: Vec<Task<()>>,
}

impl Server {
    fn idle(state: State) -> Self {
        Self {
            state,
            client: None,
            triggers: None,
            pull: false,
            resolve: false,
            _tasks: Vec::new(),
        }
    }
}

#[derive(Default)]
pub struct Languages {
    files: HashMap<EntityId, File>,
    /// Per cartella: un progetto può contenere più versioni di TypeScript.
    servers: BTreeMap<PathBuf, Server>,
    /// I progetti per cui si è già fatta la domanda, anche senza risposta.
    asked: BTreeSet<PathBuf>,
    /// Riparte a ogni modifica.
    timer: Option<Task<()>>,
    /// La richiesta di suggerimenti in corso: editor e inizio della parola.
    completing: Option<(EntityId, usize, Task<()>)>,
}

impl Languages {
    /// Lasciandoli cadere, i programmi si fermano.
    pub fn stop(&mut self) {
        self.servers.clear();
        self.timer = None;
        self.completing = None;
    }

    fn ready(&mut self, base: &Path) -> Option<&mut Client> {
        let server = self.servers.get_mut(base)?;
        (server.state == State::Ready).then_some(server.client.as_mut())?
    }

    fn close(&mut self, editor: EntityId, cx: &mut Context<Workspace>) {
        let Some(file) = self.files.remove(&editor) else {
            return;
        };
        if file.sent.is_some()
            && let Some(client) = self.ready(&file.base)
        {
            let document = json!({ "uri": lsp::uri_of(&file.path) });
            client.notify("textDocument/didClose", json!({ "textDocument": document }));
        }
        clear(&file.editor, cx);
    }

    fn remove_server(&mut self, base: &Path, cx: &mut Context<Workspace>) {
        self.servers.remove(base);
        self.forget_sent(base, cx);
    }

    /// Un nuovo server dovrà ricevere tutto da capo.
    fn forget_sent(&mut self, base: &Path, cx: &mut Context<Workspace>) {
        for file in self.files.values_mut().filter(|file| file.base == base) {
            file.sent = None;
            clear(&file.editor, cx);
        }
    }

    /// Apre sul server i file che non conosce ancora.
    fn open_files(&mut self, cx: &mut Context<Workspace>) {
        for file in self.files.values_mut().filter(|file| file.sent.is_none()) {
            let Some(server) = self.servers.get(&file.base) else {
                continue;
            };
            let Some(client) = (server.client.as_ref()).filter(|_| server.state == State::Ready)
            else {
                continue;
            };
            let document = &file.editor.read(cx).document;
            file.sent = Some((1, document.version()));
            let document = json!({
                "uri": lsp::uri_of(&file.path),
                "languageId": file.language,
                "version": 1,
                "text": document.text(),
            });
            client.notify("textDocument/didOpen", json!({ "textDocument": document }));
            let triggers = server.triggers.clone();
            file.editor
                .update(cx, |editor, _| editor.triggers = triggers);
        }
    }

    /// Spedisce il testo, se è cambiato dall'ultima volta.
    fn flush(&mut self, editor: EntityId, cx: &Context<Workspace>) {
        let Some(file) = self.files.get_mut(&editor) else {
            return;
        };
        let document = &file.editor.read(cx).document;
        let Some((version, _)) = file.sent.filter(|(_, sent)| *sent != document.version()) else {
            return;
        };
        file.sent = Some((version + 1, document.version()));
        let change = json!({
            "textDocument": { "uri": lsp::uri_of(&file.path), "version": version + 1 },
            "contentChanges": [{ "text": document.text() }],
        });
        let base = file.base.clone();
        if let Some(client) = self.ready(&base) {
            client.notify("textDocument/didChange", change);
        }
    }

    fn is_current(&self, editor: EntityId, cx: &Context<Workspace>) -> bool {
        self.files.get(&editor).is_some_and(|file| {
            let version = file.editor.read(cx).document.version();
            file.sent.is_some_and(|(_, sent)| sent == version)
        })
    }
}

fn clear(editor: &Entity<Editor>, cx: &mut Context<Workspace>) {
    editor.update(cx, |editor, cx| {
        editor.triggers = None;
        editor.set_diagnostics(Vec::new(), cx);
    });
}

fn initialize(base: &Path) -> Value {
    let uri = lsp::uri_of(base);
    json!({
        "processId": std::process::id(),
        "clientInfo": { "name": "Fucina" },
        "locale": "it",
        "rootUri": uri,
        "workspaceFolders": [{ "uri": uri, "name": "progetto" }],
        "initializationOptions": { "locale": "it" },
        "capabilities": {
            "general": { "positionEncodings": ["utf-16"] },
            "workspace": { "configuration": true, "workspaceFolders": true },
            "textDocument": {
                "synchronization": { "didSave": true },
                "publishDiagnostics": { "versionSupport": true },
                "diagnostic": {},
                "completion": {
                    "contextSupport": true,
                    "completionItem": {
                        "snippetSupport": false,
                        "labelDetailsSupport": true,
                        "insertReplaceSupport": true,
                        "resolveSupport": { "properties": ["additionalTextEdits", "detail"] },
                    },
                },
            },
        },
    })
}

fn diagnostics(document: &Document, found: &Value) -> Vec<Diagnostic> {
    let found = found.as_array().into_iter().flatten();
    found
        .filter_map(|one| {
            let severity = match one["severity"].as_u64() {
                Some(1) | None => Severity::Error,
                Some(2) => Severity::Warning,
                Some(3) => Severity::Info,
                // Consigli sullo stile: riempirebbero il codice di segni.
                Some(_) => return None,
            };
            let start = lsp::offset(document, &one["range"]["start"])?;
            let end = lsp::offset(document, &one["range"]["end"])?;
            let name = one["source"].as_str().unwrap_or_default();
            let source = match &one["code"] {
                Value::Number(code) => format!("{name} {code}"),
                Value::String(code) => format!("{name} {code}"),
                _ => name.to_owned(),
            };
            Some(Diagnostic {
                range: start..end.max(start),
                severity,
                message: one["message"].as_str()?.to_owned(),
                source,
            })
        })
        .collect()
}

fn kind(number: Option<u64>) -> &'static str {
    match number {
        Some(2) => "metodo",
        Some(3) => "funzione",
        Some(4) => "costruttore",
        Some(5 | 10) => "proprietà",
        Some(6) => "variabile",
        Some(7) => "classe",
        Some(8) => "interfaccia",
        Some(9) => "modulo",
        Some(13) => "enum",
        Some(14) => "parola chiave",
        Some(17) => "file",
        Some(19) => "cartella",
        Some(20) => "valore",
        Some(21) => "costante",
        Some(22) => "struttura",
        Some(25) => "tipo",
        _ => "",
    }
}

/// I suggerimenti, e se l'elenco è solo una parte.
fn items(document: &Document, answer: &Value, start: usize) -> (Vec<Item>, bool) {
    let list = answer.as_array().or_else(|| answer["items"].as_array());
    let items = list.into_iter().flatten().filter_map(|one| {
        let label = one["label"].as_str()?;
        let edit = &one["textEdit"];
        // Può cominciare prima della parola, per esempio dal punto.
        let range = [&edit["range"], &edit["insert"]]
            .into_iter()
            .find(|range| range.is_object());
        let from = range.and_then(|range| lsp::offset(document, &range["start"]));
        let insert = edit["newText"].as_str().or(one["insertText"].as_str());
        let detail = (one["labelDetails"]["description"].as_str())
            .or_else(|| one["detail"].as_str()?.lines().next());
        Some(Item {
            label: label.into(),
            detail: detail.unwrap_or_default().into(),
            kind: kind(one["kind"].as_u64()),
            insert: insert.unwrap_or(label).into(),
            from: from.unwrap_or(start).min(start),
            sort: one["sortText"].as_str().unwrap_or(label).into(),
            data: Some(one.clone()),
        })
    });
    let partial = answer["isIncomplete"].as_bool().unwrap_or(false);
    (items.collect(), partial)
}

/// Le modifiche che accompagnano un suggerimento, tutte dentro `before`. `None` se il
/// documento non comincia più così.
fn extra_edits(document: &Document, before: &str, edits: &[Value]) -> Option<Vec<TextEdit>> {
    let end = before.len();
    if document.clip(end) != end || document.slice(0..end) != before {
        return None;
    }
    let edits = edits.iter().map(|edit| {
        let from = lsp::offset(document, &edit["range"]["start"])?;
        let to = lsp::offset(document, &edit["range"]["end"])?;
        let text = edit["newText"].as_str()?.replace("\r\n", "\n");
        (from <= to && to <= end).then_some(TextEdit {
            range: from..to,
            text,
        })
    });
    edits.collect()
}

fn count(number: usize, one: &str, many: &str) -> String {
    match number {
        1 => format!("1 {one}"),
        _ => format!("{number} {many}"),
    }
}

impl Workspace {
    // --- File e server ---

    /// Allinea i server alle schede aperte. Da chiamare quando cambiano le schede, i loro
    /// percorsi o il progetto, non a ogni tasto.
    pub fn reconcile_languages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.project(cx);
        let mut open = Vec::new();
        for editor in self.all_editors() {
            let document = &editor.read(cx).document;
            let (Some(root), Some(path)) = (&root, document.path()) else {
                continue;
            };
            let Some(language) = language_server::language_id(path) else {
                continue;
            };
            let fits = !document.is_read_only() && document.len() <= LARGEST_FILE;
            if fits && path.starts_with(root) {
                let path = path.to_owned();
                open.push((editor, path, language));
            }
        }

        let gone = self.languages.files.iter().filter(|(id, file)| {
            !(open.iter()).any(|(editor, path, _)| editor.entity_id() == **id && *path == file.path)
        });
        let gone: Vec<_> = gone.map(|(id, _)| *id).collect();
        for editor in gone {
            self.languages.close(editor, cx);
        }
        let outside = |base: &Path| !root.as_ref().is_some_and(|root| base.starts_with(root));
        let bases = self.languages.servers.keys();
        let outside: Vec<_> = bases.filter(|base| outside(base)).cloned().collect();
        for base in outside {
            self.languages.remove_server(&base, cx);
        }

        let Some(root) = root else {
            return;
        };
        for (editor, path, language) in open {
            let id = editor.entity_id();
            self.languages.files.entry(id).or_insert_with(|| File {
                base: language_server::base(&path, &root),
                editor,
                path,
                language,
                sent: None,
            });
        }
        let bases: BTreeSet<_> = (self.languages.files.values())
            .map(|file| file.base.clone())
            .collect();
        for base in bases {
            if !self.languages.servers.contains_key(&base) {
                self.find_language_server(&root, &base, window, cx);
            }
        }
        let mut servers = self.languages.servers.values();
        if servers.any(|server| server.state == State::Waiting) {
            self.ask_trust(root, window, cx);
        }
        self.languages.open_files(cx);
        self.pull_diagnostics(self.editor().entity_id(), cx);
    }

    fn find_language_server(
        &mut self,
        root: &Path,
        base: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = match language_server::find(root, base, &self.sdks, &self.formatters) {
            Err(Absent::NoTypeScript) => State::Unused,
            Err(Absent::NoServer) => State::Absent,
            Err(Absent::Failed(error)) => State::Unavailable(error),
            Ok(found) => match cx.global::<Settings>().trusted(root) {
                Some(true) => return self.start_language_server(base, &found, window, cx),
                Some(false) => State::Off,
                None => State::Waiting,
            },
        };
        let server = Server::idle(state);
        self.languages.servers.insert(base.to_owned(), server);
    }

    fn start_language_server(
        &mut self,
        base: &Path,
        found: &Found,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match Client::start(&found.process) {
            Ok((client, events)) => self.connect_language(base, client, events, window, cx),
            Err(error) => {
                let error = format!("{} non si avvia: {error}", found.title);
                let server = Server::idle(State::Stopped(error.clone()));
                self.languages.servers.insert(base.to_owned(), server);
                self.show(error, true, cx);
            }
        }
    }

    /// Comincia a dialogare con un server già avviato.
    pub fn connect_language(
        &mut self,
        base: &Path,
        mut client: Client,
        events: Receiver<Incoming>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.languages.remove_server(base, cx);
        let answer = client.request("initialize", initialize(base));
        let at = base.to_owned();
        let starting = cx.spawn_in(window, async move |this, cx| {
            // Se il server si chiude, lo dice l'altra attività.
            let Ok(answer) = answer.recv().await else {
                return;
            };
            this.update_in(cx, |this, _, cx| this.language_ready(&at, answer, cx))
                .ok();
        });
        let at = base.to_owned();
        let listening = cx.spawn_in(window, async move |this, cx| {
            while let Ok(incoming) = events.recv().await {
                let handled = this.update(cx, |this, cx| this.language_event(&at, incoming, cx));
                if handled.is_err() {
                    break;
                }
            }
        });
        let server = Server {
            client: Some(client),
            _tasks: vec![starting, listening],
            ..Server::idle(State::Starting)
        };
        self.languages.servers.insert(base.to_owned(), server);
        cx.notify();
    }

    fn language_ready(
        &mut self,
        base: &Path,
        answer: Result<Value, String>,
        cx: &mut Context<Self>,
    ) {
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => return self.language_stopped(base, &error, cx),
        };
        let Some(server) = self.languages.servers.get_mut(base) else {
            return;
        };
        let can = &answer["capabilities"];
        let completion = &can["completionProvider"];
        server.triggers = completion.is_object().then(|| {
            let characters = completion["triggerCharacters"].as_array();
            let characters = characters.into_iter().flatten().filter_map(Value::as_str);
            // Spazi e asterischi farebbero comparire l'elenco quando non serve.
            let useful = characters.filter(|text| !text.trim().is_empty() && *text != "*");
            Rc::new(useful.map(str::to_owned).collect())
        });
        server.resolve = completion["resolveProvider"].as_bool().unwrap_or(false);
        server.pull = can["diagnosticProvider"].is_object();
        server.state = State::Ready;
        if let Some(client) = &server.client {
            client.notify("initialized", json!({}));
        }
        self.languages.open_files(cx);
        self.pull_diagnostics(self.editor().entity_id(), cx);
        cx.notify();
    }

    fn language_stopped(&mut self, base: &Path, error: &str, cx: &mut Context<Self>) {
        let Some(server) = self.languages.servers.get_mut(base) else {
            return;
        };
        // Chi si chiude può farlo sapere due volte.
        if matches!(server.state, State::Stopped(_)) {
            return;
        }
        let reason = match error.trim() {
            "" => String::new(),
            error => format!(": {error}"),
        };
        let text = format!("L'analisi del codice si è fermata{reason}");
        server.state = State::Stopped(text.clone());
        // Le attività restano: una è quella che sta girando.
        server.client = None;
        self.languages.forget_sent(base, cx);
        self.show(text, true, cx);
    }

    fn language_event(&mut self, base: &Path, incoming: Incoming, cx: &mut Context<Self>) {
        let message = match incoming {
            Incoming::Message(message) => message,
            Incoming::Closed(error) => return self.language_stopped(base, &error, cx),
        };
        let Some(server) = self.languages.servers.get_mut(base) else {
            return;
        };
        let Some(client) = &mut server.client else {
            return;
        };
        let Some(method) = message["method"].as_str() else {
            client.answered(&message);
            return;
        };
        if let Some(id) = message.get("id") {
            let answer = match method {
                "workspace/configuration" => {
                    let asked = message["params"]["items"].as_array();
                    Ok(vec![Value::Null; asked.map_or(0, Vec::len)].into())
                }
                "client/registerCapability"
                | "client/unregisterCapability"
                | "window/workDoneProgress/create" => Ok(Value::Null),
                "workspace/applyEdit" => Ok(json!({ "applied": false })),
                _ if method.starts_with("workspace/") && method.ends_with("/refresh") => {
                    Ok(Value::Null)
                }
                _ => Err((-32601, format!("{method}: non previsto"))),
            };
            client.respond(id.clone(), answer);
            if method == "workspace/diagnostic/refresh" {
                self.pull_diagnostics(self.editor().entity_id(), cx);
            }
            return;
        }
        if method == "textDocument/publishDiagnostics" {
            let params = &message["params"];
            let path = params["uri"].as_str().and_then(lsp::path_of);
            let files = self.languages.files.iter();
            let found = (files)
                .filter(|(_, file)| file.base == base && Some(&file.path) == path.as_ref())
                // Una versione vecchia, che un'altra risposta sta per superare.
                .filter(|(_, file)| {
                    let version = params["version"].as_i64();
                    version.is_none_or(|version| file.sent.is_some_and(|(sent, _)| sent == version))
                });
            let found: Vec<_> = found.map(|(id, _)| *id).collect();
            for editor in found {
                self.set_diagnostics(editor, &params["diagnostics"], cx);
            }
        }
    }

    /// Ferma i server del progetto e, se serve, li riavvia.
    fn renew_languages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.languages.completing = None;
        let bases: Vec<_> = self.languages.servers.keys().cloned().collect();
        for base in bases {
            self.languages.remove_server(&base, cx);
        }
        self.reconcile_languages(window, cx);
        cx.notify();
    }

    /// Cerca di nuovo ciò che mancava: intanto può essere stato installato.
    pub fn retry_languages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.languages.servers.len();
        self.languages.servers.retain(|_, server| {
            !matches!(
                server.state,
                State::Unused | State::Absent | State::Unavailable(_)
            )
        });
        if self.languages.servers.len() == count {
            return;
        }
        // Con un nuovo `node_modules` può cambiare anche la cartella del server.
        let servers = &self.languages.servers;
        (self.languages.files).retain(|_, file| servers.contains_key(&file.base));
        self.reconcile_languages(window, cx);
        cx.notify();
    }

    // --- Consenso ---

    /// Un server esegue programmi che stanno nel progetto, e così il suo formattatore: prima
    /// serve il permesso.
    pub fn ask_trust(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.languages.asked.contains(&root) {
            return;
        }
        // Più tardi: la finestra può essere ancora in costruzione.
        cx.spawn_in(window, async move |this, cx| {
            let answer = this.update_in(cx, |this, window, cx| {
                let still_open = this.project(cx).as_ref() == Some(&root);
                // Con un'altra domanda aperta, si riprova alla prossima occasione.
                if this.prompting || !still_open || !this.languages.asked.insert(root.clone()) {
                    return None;
                }
                this.prompting = true;
                let name = root.file_name().unwrap_or_default().to_string_lossy();
                Some(window.prompt(
                    PromptLevel::Warning,
                    &format!("Analizzare il codice di «{name}»?"),
                    Some(
                        "Serve per vedere errori e suggerimenti di TypeScript e per usare il \
                         formattatore e i plugin installati nel progetto. Esegue programmi che \
                         stanno nella cartella del progetto: attivala solo se ti fidi di chi \
                         l'ha scritto.",
                    ),
                    &[
                        PromptButton::Ok("Attiva".into()),
                        PromptButton::Cancel("Non per questo progetto".into()),
                    ],
                    cx,
                ))
            });
            let Ok(Some(answer)) = answer else {
                return;
            };
            let answer = answer.await;
            this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                if let Ok(choice) = answer {
                    this.set_trust(&root, choice == 0, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn set_trust(
        &mut self,
        root: &Path,
        trusted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = cx.global::<Settings>().trust(root, trusted) {
            self.show(format!("Scelta non salvata: {error}"), true, cx);
            return;
        }
        self.renew_languages(window, cx);
    }

    pub fn toggle_analysis(
        &mut self,
        _: &ToggleAnalysis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.project(cx) else {
            self.show("Apri prima un progetto", true, cx);
            return;
        };
        let trusted = cx.global::<Settings>().trusted(&root) != Some(true);
        self.set_trust(&root, trusted, window, cx);
        if cx.global::<Settings>().trusted(&root) == Some(trusted) {
            let text = match trusted {
                true => "Analisi del codice attiva in questo progetto",
                false => "Analisi del codice spenta in questo progetto",
            };
            self.show(text, false, cx);
        }
    }

    pub fn restart_analysis(
        &mut self,
        _: &RestartAnalysis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Chi aveva chiuso la domanda senza rispondere la ritrova.
        if let Some(root) = self.project(cx) {
            self.languages.asked.remove(&root);
        }
        // Le cartelle dei server si ricalcolano.
        let files: Vec<_> = self.languages.files.keys().copied().collect();
        for editor in files {
            self.languages.close(editor, cx);
        }
        self.renew_languages(window, cx);
    }

    // --- Testo ed errori ---

    /// Un editor è cambiato: testo, cursore o richieste.
    pub fn language_changed(
        &mut self,
        editor: &Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = editor.entity_id();
        if !self.languages.files.contains_key(&id) {
            return;
        }
        let (wanted, accepted) = editor.update(cx, |editor, _| {
            (editor.wanted.take(), editor.accepted.take())
        });
        // Prima di spedire il testo: la risposta si riferisce a quello che il server conosce.
        if let Some(accepted) = accepted {
            self.resolve_accepted(editor, accepted, window, cx);
        }
        if let Some(wanted) = wanted {
            self.request_completion(editor, wanted, cx);
        }
        let file = &self.languages.files[&id];
        let version = editor.read(cx).document.version();
        if file.sent.is_none_or(|(_, sent)| sent == version) {
            return;
        }
        self.languages.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update(cx, |this, cx| {
                let files: Vec<_> = this.languages.files.keys().copied().collect();
                for editor in files {
                    this.languages.flush(editor, cx);
                }
                this.pull_diagnostics(this.editor().entity_id(), cx);
            })
            .ok();
        }));
    }

    fn set_diagnostics(&mut self, editor: EntityId, found: &Value, cx: &mut Context<Self>) {
        // Le posizioni valgono solo per il testo che il server ha letto.
        if !self.languages.is_current(editor, cx) {
            return;
        }
        let editor = self.languages.files[&editor].editor.clone();
        let found = diagnostics(&editor.read(cx).document, found);
        editor.update(cx, |editor, cx| editor.set_diagnostics(found, cx));
        cx.notify();
    }

    fn pull_diagnostics(&mut self, editor: EntityId, cx: &mut Context<Self>) {
        let Some(file) = self.languages.files.get(&editor) else {
            return;
        };
        let (base, path) = (file.base.clone(), file.path.clone());
        if !(self.languages.servers.get(&base)).is_some_and(|server| server.pull) {
            return;
        }
        self.languages.flush(editor, cx);
        let Some(client) = self.languages.ready(&base) else {
            return;
        };
        let document = json!({ "uri": lsp::uri_of(&path) });
        let params = json!({ "textDocument": document });
        let answer = client.request("textDocument/diagnostic", params);
        let asked = self.languages.files[&editor].sent;
        cx.spawn(async move |this, cx| {
            let Ok(Ok(answer)) = answer.recv().await else {
                return;
            };
            this.update(cx, |this, cx| {
                let sent = (this.languages.files.get(&editor)).and_then(|file| file.sent);
                if sent == asked && answer["items"].is_array() {
                    this.set_diagnostics(editor, &answer["items"], cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Un file è stato scritto sul disco. Può interessare ai server anche se non è aperto.
    pub fn language_saved(&mut self, path: &Path, created: bool, cx: &mut Context<Self>) {
        let uri = lsp::uri_of(path);
        let saved = (self.languages.files.iter()).find(|(_, file)| file.path == path);
        if let Some(editor) = saved.map(|(id, _)| *id) {
            self.languages.flush(editor, cx);
            let base = self.languages.files[&editor].base.clone();
            if let Some(client) = self.languages.ready(&base) {
                let params = json!({ "textDocument": { "uri": uri } });
                client.notify("textDocument/didSave", params);
            }
        }
        for (base, server) in &self.languages.servers {
            if let Some(client) = &server.client
                && server.state == State::Ready
                && path.starts_with(base)
            {
                let kind = if created { 1 } else { 2 };
                let change = json!({ "uri": uri, "type": kind });
                let params = json!({ "changes": [change] });
                client.notify("workspace/didChangeWatchedFiles", params);
            }
        }
    }

    // --- Suggerimenti ---

    fn request_completion(
        &mut self,
        editor: &Entity<Editor>,
        wanted: Wanted,
        cx: &mut Context<Self>,
    ) {
        let id = editor.entity_id();
        let start = wanted.start;
        // La risposta in arrivo vale anche per le lettere scritte intanto.
        if (self.languages.completing.as_ref())
            .is_some_and(|(current, at, _)| (*current, *at) == (id, start))
        {
            return;
        }
        self.languages.flush(id, cx);
        let file = &self.languages.files[&id];
        let (base, path) = (file.base.clone(), file.path.clone());
        let document = &editor.read(cx).document;
        let position = lsp::position(document, document.selection().head);
        let Some(client) = self.languages.ready(&base) else {
            return;
        };
        let context = match &wanted.trigger {
            Some(text) => json!({ "triggerKind": 2, "triggerCharacter": text }),
            None => json!({ "triggerKind": 1 }),
        };
        let params = json!({
            "textDocument": { "uri": lsp::uri_of(&path) },
            "position": position,
            "context": context,
        });
        let answer = client.request("textDocument/completion", params);
        let target = editor.downgrade();
        let task = cx.spawn(async move |this, cx| {
            let answer = match answer.recv().await {
                Ok(Ok(answer)) => answer,
                // Un elenco vuoto lascia il posto alle parole dei file aperti.
                _ => Value::Null,
            };
            target
                .update(cx, |editor, cx| {
                    let (items, partial) = items(&editor.document, &answer, start);
                    editor.offer(items, start, partial, wanted.asked, cx);
                })
                .ok();
            this.update(cx, |this, _| {
                if let Some((_, _, task)) = this.languages.completing.take() {
                    task.detach();
                }
            })
            .ok();
        });
        self.languages.completing = Some((id, start, task));
    }

    /// Chiede le altre modifiche di un suggerimento appena inserito, come il suo import.
    fn resolve_accepted(
        &mut self,
        editor: &Entity<Editor>,
        accepted: Accepted,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let base = self.languages.files[&editor.entity_id()].base.clone();
        if !(self.languages.servers.get(&base)).is_some_and(|server| server.resolve) {
            return;
        }
        let Some(client) = self.languages.ready(&base) else {
            return;
        };
        let Accepted { item, before } = accepted;
        let answer = client.request("completionItem/resolve", item);
        let editor = editor.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(answer)) = answer.recv().await else {
                return;
            };
            let Some(edits) = (answer["additionalTextEdits"].as_array()).filter(|e| !e.is_empty())
            else {
                return;
            };
            let applied = editor.update_in(cx, |editor, window, cx| {
                let Some(edits) = extra_edits(&editor.document, &before, edits) else {
                    return false;
                };
                let lines = editor.document.line_count();
                if editor.document.apply_edits(edits).is_err() {
                    return false;
                }
                // Le righe aggiunte in alto non devono spostare ciò che si sta guardando.
                let added = editor.document.line_count() as f64 - lines as f64;
                editor.changed(window, cx);
                if editor.scroll_top > 0. {
                    editor.scroll_top = (editor.scroll_top + added).max(0.);
                }
                true
            });
            if let Ok(false) = applied {
                this.update(cx, |this, cx| {
                    this.show("Import non aggiunto: il testo è cambiato", true, cx)
                })
                .ok();
            }
        })
        .detach();
    }

    // --- Barra di stato ---

    /// Cosa si sa del file attivo. `None` se nessun server lo riguarda.
    pub fn language_status(&self, cx: &gpui::App) -> Option<String> {
        let file = self.languages.files.get(&self.editor().entity_id())?;
        let text = match &self.languages.servers.get(&file.base)?.state {
            State::Unused => return None,
            State::Absent => "TypeScript: server assente",
            State::Unavailable(_) => "TypeScript: non disponibile",
            State::Waiting => "TypeScript: da attivare",
            State::Off => "TypeScript: spento",
            State::Starting => "TypeScript: avvio…",
            State::Stopped(_) => "TypeScript: fermo",
            State::Ready => {
                let found = &file.editor.read(cx).diagnostics;
                let of = |severity| found.iter().filter(|one| one.severity == severity).count();
                let (errors, warnings) = (of(Severity::Error), of(Severity::Warning));
                let mut parts = Vec::new();
                if errors > 0 {
                    parts.push(count(errors, "errore", "errori"));
                }
                if warnings > 0 {
                    parts.push(count(warnings, "avviso", "avvisi"));
                }
                return Some(match parts.is_empty() {
                    true => "Nessun errore".into(),
                    false => parts.join(" · "),
                });
            }
        };
        Some(text.into())
    }

    pub fn language_clicked(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = self.languages.files.get(&self.editor().entity_id());
        let state = file.and_then(|file| Some(&self.languages.servers.get(&file.base)?.state));
        match state.cloned() {
            None => {}
            Some(State::Absent) => self.offer_language_server(window, cx),
            Some(State::Waiting) => {
                if let Some(root) = self.project(cx) {
                    self.languages.asked.remove(&root);
                    self.ask_trust(root, window, cx);
                }
            }
            Some(state) => {
                if let State::Stopped(error) | State::Unavailable(error) = state {
                    self.show(error, true, cx);
                }
                let items = vec![
                    MenuItem::known("code.restart", true, cx),
                    MenuItem::known("code.toggle", true, cx),
                ];
                self.show_context_menu(position, items, cx);
            }
        }
    }

    fn offer_language_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.languages.files.get(&self.editor().entity_id());
        let Some((base, root)) = file.map(|file| file.base.clone()).zip(self.project(cx)) else {
            return;
        };
        if self.prompting {
            return;
        }
        self.prompting = true;
        let answer = window.prompt(
            PromptLevel::Info,
            "Installare il server di TypeScript?",
            Some(&format!(
                "Dà errori e suggerimenti alle versioni di TypeScript precedenti alla 7. Il \
                 progetto non cambia. Verrà eseguito: {INSTALL}"
            )),
            &[
                PromptButton::Ok("Installa".into()),
                PromptButton::Cancel("Annulla".into()),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                if answer != Ok(0) {
                    return;
                }
                let environment = match this.sdks.environment(&root, &base, "npm") {
                    Ok(environment) => environment,
                    Err(missing) => {
                        let title = missing.kind.title();
                        let text = format!(
                            "{} chiede {title} {}, che non è installato",
                            missing.file, missing.version
                        );
                        return this.show(text, true, cx);
                    }
                };
                let (program, arguments) = process::shell(INSTALL);
                let spec = ConsoleSpec {
                    title: "Server di TypeScript".into(),
                    description: INSTALL.into(),
                    process: Process {
                        program,
                        arguments,
                        directory: base,
                        environment,
                        ..Process::default()
                    },
                    plugin: None,
                };
                // Alla fine la console fa cercare di nuovo i server.
                this.run_in_console(spec, window, cx);
            })
            .ok();
        })
        .detach();
    }
}
