//! Integrazione con git, inclusa nell'editor.
//!
//! Usa il comando `git` installato, quindi valgono configurazione, credenziali e hook
//! dell'utente. Il plugin decide soltanto cosa eseguire: lo esegue l'editor.

mod status;

use std::path::{Path, PathBuf};

use developme_plugin_api::{
    API_VERSION, Action, Choice, Command, DockSide, DocumentSnapshot, Event, FileMark, Manifest,
    Panel, PanelButton, PanelContent, PanelEvent, PanelRow, Plugin, Process, ProcessOutput,
    Response,
};

use status::{ChangeKind, Status};

const COMMIT_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.3" stroke-linecap="round"><circle cx="8" cy="8" r="2.7"/><path d="M1.5 8h3.8M10.7 8h3.8"/></svg>"#;
const HISTORY_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.3" stroke-linecap="round"><circle cx="4.5" cy="3.3" r="1.6"/><circle cx="4.5" cy="12.7" r="1.6"/><circle cx="11.5" cy="5.5" r="1.6"/><path d="M4.5 4.9v6.2M11.5 7.1c0 2.4-7 1.2-7 4"/></svg>"#;

type Actions = Result<Vec<Action>, String>;

#[derive(Default)]
pub struct Git {
    directory: Option<PathBuf>,
    /// Cambia con `directory`, per scartare le risposte sul progetto precedente.
    generation: usize,
    repository: Option<Repository>,
    pending: Option<PendingCommit>,
    rollback: Rollback,
}

/// I file da riportare all'ultimo commit, in attesa di conferma.
#[derive(Default)]
struct Rollback {
    paths: Vec<String>,
    /// Aggiunti e mai salvati in un commit: escono da git ma restano su disco.
    added: Vec<String>,
}

/// Un commit in preparazione: prima vanno aggiunti i file nuovi scelti.
struct PendingCommit {
    message: String,
    arguments: Vec<String>,
    push: bool,
}

struct Repository {
    root: PathBuf,
    status: Status,
    /// Commit a cui si riferisce la cronologia mostrata.
    history_head: Option<String>,
}

impl Plugin for Git {
    fn manifest(&self) -> Manifest {
        let command = |id: &str, title: &str, keys: Option<&str>| Command {
            id: id.into(),
            title: title.into(),
            default_keys: keys.map(str::to_owned),
            for_files: matches!(id, "diff" | "add" | "rollback"),
        };
        // La keymap di IntelliJ: Alt+0 e Alt+9, o Cmd su macOS.
        let modifier = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "alt"
        };
        let panel = |id: &str, title: &str, icon: &str, side, key| Panel {
            icon: icon.into(),
            id: id.into(),
            title: title.into(),
            side,
            default_keys: Some(format!("{modifier}-{key}")),
        };
        Manifest {
            api_version: API_VERSION,
            id: "git".into(),
            name: "Git".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            panels: vec![
                panel("commit", "Commit", COMMIT_ICON, DockSide::Left, 0),
                panel("history", "Cronologia", HISTORY_ICON, DockSide::Bottom, 9),
            ],
            commands: vec![
                command("commit", "Commit…", Some("secondary-k")),
                command("push", "Push…", Some("secondary-shift-k")),
                command("pull", "Aggiorna progetto (pull)", Some("secondary-t")),
                command("diff", "Confronta file con l'ultimo commit", None),
                command("add", "Aggiungi file a git", Some("secondary-alt-a")),
                command(
                    "rollback",
                    "Annulla modifiche (rollback)…",
                    Some("secondary-alt-z"),
                ),
                command("switch", "Cambia ramo…", None),
                command("new-branch", "Nuovo ramo…", None),
            ],
        }
    }

    fn on_event(&mut self, event: Event, document: &DocumentSnapshot) -> Actions {
        if event == Event::DocumentWillSave {
            return Ok(Vec::new());
        }
        let directory = document.project.clone().or_else(|| {
            document
                .path
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_owned)
        });
        let mut actions = Vec::new();
        if directory != self.directory {
            self.directory = directory;
            self.generation += 1;
            actions.extend(self.forget_repository());
        }
        actions.extend(self.refresh());
        Ok(actions)
    }

    fn run_command(&mut self, command: &str, document: &DocumentSnapshot) -> Actions {
        let repository = self
            .repository
            .as_ref()
            .ok_or("questa cartella non è in un repository git")?;
        let status = &repository.status;
        // Lavorerebbero sul contenuto vecchio, o cambierebbero i file sotto l'editor.
        if matches!(command, "pull" | "switch" | "rollback") {
            check_saved(document)?;
        }
        match command {
            "commit" => Ok(vec![Action::ShowPanel("commit".into())]),
            "push" => {
                let branch = status.branch.as_deref().ok_or("nessun ramo attivo")?;
                let title = match &status.upstream {
                    Some(_) if status.ahead == 0 => {
                        return Ok(vec![Action::ShowMessage("Niente da inviare".into())]);
                    }
                    Some(upstream) => {
                        let commits = match status.ahead {
                            1 => "1 commit".into(),
                            ahead => format!("{ahead} commit"),
                        };
                        format!("Invia {commits} a {upstream}")
                    }
                    None => format!("Pubblica il ramo {branch} su origin"),
                };
                Ok(vec![Action::Choose {
                    title: "Confermi il push?".into(),
                    choices: vec![Choice {
                        value: String::new(),
                        title,
                        detail: "Invio conferma, Esc annulla".into(),
                    }],
                    callback: "push".into(),
                }])
            }
            "pull" => Ok(vec![
                Action::ShowMessage("Pull in corso…".into()),
                self.git(&["pull", "--no-edit"], "pulled"),
            ]),
            "diff" => {
                let path = self.relative_path(document)?;
                self.diff(&path)
            }
            "add" => {
                let path = self.relative_path(document)?;
                Ok(vec![self.git_at_root(
                    &["add", "--", &path],
                    &format!("added:{path}"),
                )])
            }
            "rollback" => {
                let path = self.relative_path(document)?;
                let inside = |file: &str| {
                    path == "."
                        || file == path
                        || file
                            .strip_prefix(&path)
                            .is_some_and(|rest| rest.starts_with('/'))
                };
                let chosen = status.files.iter().map(|file| file.path.clone());
                let chosen: Vec<_> = chosen.filter(|file| inside(file)).collect();
                self.ask_rollback(&chosen)
            }
            "switch" => Ok(vec![self.git(
                &[
                    "branch",
                    "--format=%(refname:short)",
                    "--sort=-committerdate",
                ],
                "branches",
            )]),
            "new-branch" => Ok(vec![Action::AskText {
                title: "Nome del nuovo ramo".into(),
                multiline: false,
                callback: "create-branch".into(),
            }]),
            _ => Err(format!("comando sconosciuto: {command}")),
        }
    }

    fn on_panel(&mut self, panel: &str, event: PanelEvent, document: &DocumentSnapshot) -> Actions {
        match (panel, event) {
            ("commit", PanelEvent::RowActivated(path)) => self.open_change(&path),
            (
                "commit",
                PanelEvent::ButtonPressed {
                    button,
                    input,
                    checked,
                },
            ) => {
                check_saved(document)?;
                if button == "rollback" {
                    return self.ask_rollback(&checked);
                }
                self.commit(input, &checked, button == "commit-push")
            }
            ("history", PanelEvent::RowActivated(commit)) => {
                let arguments = [
                    "show",
                    "--no-color",
                    "--no-ext-diff",
                    "--stat",
                    "--patch",
                    &commit,
                ];
                Ok(vec![self.git(&arguments, &format!("show:{commit}"))])
            }
            _ => Ok(Vec::new()),
        }
    }

    fn on_response(&mut self, callback: &str, response: Response, _: &DocumentSnapshot) -> Actions {
        match response {
            Response::Process(output) => self.process_finished(callback, output),
            Response::Text(text) => self.answered(callback, &text),
        }
    }
}

impl Git {
    fn forget_repository(&mut self) -> Vec<Action> {
        match self.repository.take() {
            Some(_) => vec![
                Action::SetStatus(None),
                Action::SetFileMarks(Vec::new()),
                empty_panel("commit"),
                empty_panel("history"),
            ],
            None => vec![empty_panel("commit"), empty_panel("history")],
        }
    }

    /// Prima la posizione nel repository, poi lo stato.
    fn refresh(&self) -> Option<Action> {
        self.directory.as_ref()?;
        Some(self.git(
            &["rev-parse", "--show-prefix"],
            &format!("prefix:{}", self.generation),
        ))
    }

    fn git(&self, arguments: &[&str], callback: &str) -> Action {
        self.process(
            self.directory.clone().unwrap_or_default(),
            arguments,
            "",
            callback,
        )
    }

    /// Per i comandi con percorsi, che `status` dà relativi alla radice.
    fn git_at_root(&self, arguments: &[&str], callback: &str) -> Action {
        let root = self
            .repository
            .as_ref()
            .map(|repository| repository.root.clone());
        self.process(root.unwrap_or_default(), arguments, "", callback)
    }

    fn process(
        &self,
        directory: PathBuf,
        arguments: &[&str],
        input: &str,
        callback: &str,
    ) -> Action {
        Action::RunProcess(Process {
            program: "git".into(),
            arguments: arguments
                .iter()
                .map(|argument| (*argument).into())
                .collect(),
            directory,
            // Senza terminale nessuno potrebbe rispondere: meglio un errore di un'attesa.
            environment: vec![
                ("GIT_TERMINAL_PROMPT".into(), "0".into()),
                // I nomi dei file valgono alla lettera, anche con `*` o `:`.
                ("GIT_LITERAL_PATHSPECS".into(), "1".into()),
            ],
            input: input.into(),
            callback: callback.into(),
        })
    }

    fn relative_path(&self, document: &DocumentSnapshot) -> Result<String, String> {
        let path = document
            .path
            .as_deref()
            .ok_or("il file non è ancora stato salvato")?;
        let root = &self
            .repository
            .as_ref()
            .ok_or("nessun repository git")?
            .root;
        let relative = path
            .strip_prefix(root)
            .map_err(|_| "il file è fuori dal repository".to_owned())?;
        let parts: Vec<_> = relative.iter().map(|part| part.to_string_lossy()).collect();
        Ok(match parts.is_empty() {
            true => ".".into(),
            false => parts.join("/"),
        })
    }

    fn diff(&self, path: &str) -> Actions {
        let status = &self
            .repository
            .as_ref()
            .ok_or("nessun repository git")?
            .status;
        let untracked = status
            .files
            .iter()
            .any(|file| file.path == path && file.kind == ChangeKind::Untracked);
        if untracked {
            return Err(format!(
                "{path} non è tracciato: non c'è nulla con cui confrontarlo"
            ));
        }
        let arguments = ["diff", "--no-color", "--no-ext-diff", "HEAD", "--", path];
        Ok(vec![self.git_at_root(&arguments, &format!("diff:{path}"))])
    }

    /// Un file nuovo si apre, perché non ha una versione precedente da confrontare.
    fn open_change(&self, path: &str) -> Actions {
        let repository = self.repository.as_ref().ok_or("nessun repository git")?;
        let file = repository
            .status
            .files
            .iter()
            .find(|file| file.path == path);
        match file.map(|file| file.kind) {
            Some(ChangeKind::Untracked) if path.ends_with('/') => {
                Err(format!("{path} è una cartella nuova"))
            }
            Some(ChangeKind::Untracked) => Ok(vec![Action::OpenFile(repository.root.join(path))]),
            _ => self.diff(path),
        }
    }

    /// Salva solo i file scelti, qualunque cosa ci sia in staging.
    fn commit(&mut self, message: String, checked: &[String], push: bool) -> Actions {
        let files = &self
            .repository
            .as_ref()
            .ok_or("nessun repository git")?
            .status
            .files;
        let (chosen, left): (Vec<_>, Vec<_>) =
            files.iter().partition(|file| checked.contains(&file.path));
        if chosen.is_empty() {
            return Err("scegli almeno un file".into());
        }
        if message.trim().is_empty() {
            return Err("scrivi un messaggio di commit".into());
        }
        if files.iter().any(|file| file.kind == ChangeKind::Conflict) {
            return Err("risolvi prima i conflitti".into());
        }
        let mut arguments = vec!["commit".to_owned(), "--file=-".to_owned()];
        // Durante un merge git accetta solo il commit completo.
        if left.iter().all(|file| file.kind == ChangeKind::Untracked) {
            arguments.push("--all".into());
        } else {
            arguments.extend(["--only".into(), "--".into()]);
            for file in &chosen {
                arguments.push(file.path.clone());
                // Di un file rinominato va salvata anche la scomparsa del vecchio nome.
                arguments.extend(file.original.clone());
            }
        }
        let new: Vec<_> = chosen
            .iter()
            .filter(|file| file.kind == ChangeKind::Untracked)
            .map(|file| file.path.as_str())
            .collect();
        let add = [&["add", "--"], new.as_slice()].concat();
        let add = (!new.is_empty()).then(|| self.git_at_root(&add, "commit-prepared"));
        self.pending = Some(PendingCommit {
            message,
            arguments,
            push,
        });
        Ok(vec![add.unwrap_or_else(|| self.run_pending_commit())])
    }

    /// Prepara il rollback e chiede conferma. I file non tracciati restano dove sono.
    fn ask_rollback(&mut self, chosen: &[String]) -> Actions {
        let files = &self
            .repository
            .as_ref()
            .ok_or("nessun repository git")?
            .status
            .files;
        let files: Vec<_> = files
            .iter()
            .filter(|file| chosen.contains(&file.path))
            .collect();
        if files.iter().any(|file| file.kind == ChangeKind::Conflict) {
            return Err("risolvi prima i conflitti".into());
        }
        let mut rollback = Rollback::default();
        for file in &files {
            match file.kind {
                ChangeKind::Untracked => {}
                ChangeKind::Added => rollback.added.push(file.path.clone()),
                _ => {
                    rollback.paths.push(file.path.clone());
                    rollback.paths.extend(file.original.clone());
                }
            }
        }
        let title = match (rollback.paths.as_slice(), rollback.added.as_slice()) {
            ([], []) if files.is_empty() => return Err("nessuna modifica da annullare".into()),
            ([], []) => {
                return Err("non è tracciato da git: non c'è una versione a cui tornare".into());
            }
            ([path], []) => format!("Riporta {path} all'ultimo commit"),
            ([], [path]) => format!("Togli {path} da git, lasciandolo su disco"),
            _ => {
                let tracked = files
                    .iter()
                    .filter(|file| file.kind != ChangeKind::Untracked);
                format!("Riporta {} file all'ultimo commit", tracked.count())
            }
        };
        self.rollback = rollback;
        Ok(vec![Action::Choose {
            title: "Annullare le modifiche?".into(),
            choices: vec![Choice {
                value: String::new(),
                title,
                detail: "Invio conferma, Esc annulla".into(),
            }],
            callback: "rollback".into(),
        }])
    }

    /// Prima i file tracciati, poi quelli aggiunti: due git insieme si bloccherebbero.
    fn run_rollback(&mut self) -> Option<Action> {
        let paths = std::mem::take(&mut self.rollback.paths);
        let (command, paths): (&[&str], _) = if paths.is_empty() {
            let added = std::mem::take(&mut self.rollback.added);
            (&["rm", "--cached", "--force", "--quiet", "--"], added)
        } else {
            let restore = &["restore", "--source=HEAD", "--staged", "--worktree", "--"];
            (restore, paths)
        };
        if paths.is_empty() {
            return None;
        }
        let paths: Vec<_> = paths.iter().map(String::as_str).collect();
        Some(self.git_at_root(&[command, &paths].concat(), "rolled-back"))
    }

    fn run_pending_commit(&self) -> Action {
        let root = self
            .repository
            .as_ref()
            .map(|repository| repository.root.clone());
        let (arguments, message) = match &self.pending {
            Some(pending) => (pending.arguments.as_slice(), pending.message.as_str()),
            None => (&[][..], ""),
        };
        let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
        self.process(root.unwrap_or_default(), &arguments, message, "committed")
    }

    fn push(&self) -> Action {
        let upstream = self
            .repository
            .as_ref()
            .and_then(|repo| repo.status.upstream.as_ref());
        match upstream {
            Some(_) => self.git(&["push"], "pushed"),
            None => self.git(&["push", "--set-upstream", "origin", "HEAD"], "pushed"),
        }
    }

    fn answered(&mut self, callback: &str, text: &str) -> Actions {
        match callback {
            "push" => Ok(vec![
                Action::ShowMessage("Push in corso…".into()),
                self.push(),
            ]),
            "rollback" => {
                let root = match &self.repository {
                    Some(repository) => repository.root.clone(),
                    None => return Err("nessun repository git".into()),
                };
                let paths = self.rollback.paths.iter().map(|path| root.join(path));
                let mut actions = vec![Action::RecordHistory {
                    paths: paths.collect(),
                    label: "Prima del rollback".into(),
                }];
                actions.extend(self.run_rollback());
                Ok(actions)
            }
            "switch" => Ok(vec![self.git(&["switch", text], "switched")]),
            "create-branch" => {
                let name = text.trim();
                // Un nome che inizia con `-` sarebbe letto come opzione.
                if name.is_empty() || name.starts_with('-') {
                    return Err("nome del ramo non valido".into());
                }
                Ok(vec![self.git(&["switch", "--create", name], "switched")])
            }
            _ => Ok(Vec::new()),
        }
    }

    fn process_finished(&mut self, callback: &str, output: ProcessOutput) -> Actions {
        let (name, argument) = callback.split_once(':').unwrap_or((callback, ""));
        if matches!(name, "prefix" | "status") {
            if argument != self.generation.to_string() {
                return Ok(Vec::new());
            }
            // Fuori da un repository, o senza git installato, il plugin resta zitto.
            if !output.success {
                return Ok(self.forget_repository());
            }
            return Ok(if name == "prefix" {
                self.located(output.stdout.trim_end_matches(['\n', '\r']))
            } else {
                self.status_read(&output.stdout)
            });
        }
        if !output.success {
            // Per esempio un hook o un merge possono scrivere il motivo su stdout.
            let reason = match output.stderr.trim() {
                "" => output.stdout.trim(),
                reason => reason,
            };
            return Err(reason
                .lines()
                .map(str::trim)
                .collect::<Vec<_>>()
                .join(" · "));
        }
        let mut actions = match name {
            "rolled-back" => match self.run_rollback() {
                Some(next) => return Ok(vec![next]),
                None => vec![
                    Action::ReloadFiles,
                    Action::ShowMessage("Modifiche annullate".into()),
                ],
            },
            "commit-prepared" => return Ok(vec![self.run_pending_commit()]),
            "committed" => {
                let push = self.pending.take().is_some_and(|pending| pending.push);
                let mut actions = vec![Action::ClearPanelInput("commit".into())];
                actions.push(match push {
                    true => Action::ShowMessage("Commit creato, push in corso…".into()),
                    false => message(&output, "Commit creato"),
                });
                actions.extend(push.then(|| self.push()));
                actions
            }
            "log" => return Ok(vec![history_panel(&output.stdout)]),
            "show" => {
                let title = format!("{argument}.diff");
                return Ok(vec![Action::OpenText {
                    title,
                    text: output.stdout,
                }]);
            }
            "pushed" => vec![Action::ShowMessage("Push completato".into())],
            "pulled" => vec![Action::ReloadFiles, message(&output, "Progetto aggiornato")],
            "switched" => vec![
                Action::ReloadFiles,
                Action::ShowMessage("Ramo cambiato".into()),
            ],
            "added" => vec![Action::ShowMessage(format!("Aggiunto a git: {argument}"))],
            "diff" if output.stdout.is_empty() => {
                vec![Action::ShowMessage(format!(
                    "{argument}: nessuna differenza"
                ))]
            }
            "diff" => {
                let title = format!("{argument}.diff");
                return Ok(vec![Action::OpenText {
                    title,
                    text: output.stdout,
                }]);
            }
            "branches" => return self.choose_branch(&output.stdout),
            _ => Vec::new(),
        };
        actions.extend(self.refresh());
        Ok(actions)
    }

    /// `prefix` è la posizione della cartella nel repository, per esempio `src/app/`.
    fn located(&mut self, prefix: &str) -> Vec<Action> {
        let mut root = self.directory.clone().unwrap_or_default();
        for _ in prefix.split('/').filter(|part| !part.is_empty()) {
            root.pop();
        }
        match &mut self.repository {
            Some(repository) => repository.root = root,
            None => {
                self.repository = Some(Repository {
                    root,
                    status: Status::default(),
                    history_head: None,
                })
            }
        }
        let arguments = [
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
        ];
        vec![self.git(&arguments, &format!("status:{}", self.generation))]
    }

    fn status_read(&mut self, output: &str) -> Vec<Action> {
        let Some(repository) = &mut self.repository else {
            return Vec::new();
        };
        repository.status = Status::parse(output);
        let marks = repository
            .status
            .files
            .iter()
            .map(|file| FileMark {
                path: repository.root.join(file.path.trim_end_matches('/')),
                kind: file.kind.mark(),
            })
            .collect();
        let mut actions = vec![
            Action::SetStatus(Some(repository.status.summary())),
            Action::SetFileMarks(marks),
            commit_panel(&repository.status, &repository.root),
        ];
        let head = repository.status.head.clone();
        if head != repository.history_head {
            repository.history_head = head.clone();
            actions.push(match head {
                Some(_) => self.git(
                    &[
                        "log",
                        "--max-count=500",
                        "--date=short",
                        "--format=%h%x1f%s%x1f%an, %ad",
                    ],
                    "log",
                ),
                None => history_panel(""),
            });
        }
        actions
    }

    fn choose_branch(&self, output: &str) -> Actions {
        let current = self
            .repository
            .as_ref()
            .and_then(|repository| repository.status.branch.as_deref());
        let choices: Vec<_> = output
            .lines()
            .filter(|branch| Some(*branch) != current && !branch.starts_with('('))
            .map(|branch| Choice {
                value: branch.into(),
                title: branch.into(),
                detail: String::new(),
            })
            .collect();
        if choices.is_empty() {
            return Err("non ci sono altri rami".into());
        }
        Ok(vec![Action::Choose {
            title: "Passa al ramo".into(),
            choices,
            callback: "switch".into(),
        }])
    }
}

/// Lavorerebbero sul contenuto vecchio, o cambierebbero i file sotto l'editor.
fn check_saved(document: &DocumentSnapshot) -> Result<(), String> {
    match document.unsaved_files {
        0 => Ok(()),
        _ => Err("ci sono file non salvati: salvali prima di continuare".into()),
    }
}

fn empty_panel(panel: &str) -> Action {
    let content = PanelContent {
        empty: "Questa cartella non è in un repository git".into(),
        ..PanelContent::default()
    };
    Action::SetPanel {
        panel: panel.into(),
        content,
    }
}

fn commit_panel(status: &Status, root: &Path) -> Action {
    let rows: Vec<_> = status
        .files
        .iter()
        .map(|file| PanelRow {
            value: file.path.clone(),
            title: file.path.clone(),
            detail: file.kind.label().into(),
            mark: Some(file.kind.mark()),
            // I file nuovi vanno scelti a mano: potrebbero contenere segreti.
            checked: Some(file.kind != ChangeKind::Untracked),
            file: Some(root.join(file.path.trim_end_matches('/'))),
        })
        .collect();
    let button = |value: &str, title: &str| PanelButton {
        value: value.into(),
        title: title.into(),
    };
    let content = PanelContent {
        input: (!rows.is_empty()).then(|| "Messaggio (Ctrl+Invio per il commit)".into()),
        buttons: match rows.is_empty() {
            true => Vec::new(),
            false => vec![
                button("commit", "Commit"),
                button("commit-push", "Commit e push"),
                button("rollback", "Rollback…"),
            ],
        },
        rows,
        empty: "Nessuna modifica".into(),
    };
    Action::SetPanel {
        panel: "commit".into(),
        content,
    }
}

fn history_panel(log: &str) -> Action {
    let rows = log
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\u{1f}');
            let hash = fields.next()?;
            Some(PanelRow {
                value: hash.into(),
                title: fields.next()?.into(),
                detail: format!("{}, {hash}", fields.next()?),
                ..PanelRow::default()
            })
        })
        .collect();
    let content = PanelContent {
        rows,
        empty: "Nessun commit".into(),
        ..PanelContent::default()
    };
    Action::SetPanel {
        panel: "history".into(),
        content,
    }
}

/// La prima riga di git, che di solito riassume l'operazione.
fn message(output: &ProcessOutput, fallback: &str) -> Action {
    let line = output
        .stdout
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    Action::ShowMessage(line.unwrap_or(fallback).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(project: &str) -> DocumentSnapshot {
        DocumentSnapshot {
            path: Some(Path::new(project).join("a.rs")),
            text: String::new(),
            selection: 0..0,
            project: Some(project.into()),
            unsaved_files: 0,
        }
    }

    fn process(actions: &[Action]) -> &Process {
        actions
            .iter()
            .find_map(|action| match action {
                Action::RunProcess(process) => Some(process),
                _ => None,
            })
            .expect("nessun processo")
    }

    fn finish(git: &mut Git, actions: &[Action], stdout: &str) -> Vec<Action> {
        let output = ProcessOutput {
            success: true,
            stdout: stdout.into(),
            stderr: String::new(),
        };
        let callback = process(actions).callback.clone();
        git.on_response(&callback, Response::Process(output), &document("/p/src"))
            .unwrap()
    }

    fn opened(status: &str) -> Git {
        let mut git = Git::default();
        let actions = git
            .on_event(Event::ProjectChanged, &document("/p/src"))
            .unwrap();
        let actions = finish(&mut git, &actions, "src/\n");
        finish(&mut git, &actions, status);
        git
    }

    #[test]
    fn status_marks_use_the_repository_root() {
        let mut git = Git::default();
        let actions = git
            .on_event(Event::ProjectChanged, &document("/p/src"))
            .unwrap();
        let actions = finish(&mut git, &actions, "src/\n");
        let actions = finish(&mut git, &actions, "# branch.head main\0? src/b.rs\0");
        assert!(actions.contains(&Action::SetStatus(Some(
            "git: main · 1 file modificato".into()
        ))));
        assert!(actions.contains(&Action::SetFileMarks(vec![FileMark {
            path: "/p/src/b.rs".into(),
            kind: developme_plugin_api::MarkKind::Added,
        }])));
    }

    #[test]
    fn answers_about_the_previous_project_are_ignored() {
        let mut git = Git::default();
        let old = git
            .on_event(Event::ProjectChanged, &document("/p"))
            .unwrap();
        git.on_event(Event::ProjectChanged, &document("/q"))
            .unwrap();
        assert!(finish(&mut git, &old, "\n").is_empty());
        assert!(git.run_command("commit", &document("/q")).is_err());
    }

    fn press_commit(git: &mut Git, message: &str, checked: &[&str]) -> Actions {
        let event = PanelEvent::ButtonPressed {
            button: "commit".into(),
            input: message.into(),
            checked: checked.iter().map(|path| (*path).into()).collect(),
        };
        git.on_panel("commit", event, &document("/p/src"))
    }

    #[test]
    fn new_files_start_unchecked() {
        let status = Status::parse("1 .M N... 1 1 1 a a a.rs\0? segreto.env\0");
        let Action::SetPanel { content, .. } = commit_panel(&status, Path::new("/p")) else {
            panic!();
        };
        let checked: Vec<_> = content.rows.iter().map(|row| row.checked).collect();
        assert_eq!(checked, [Some(true), Some(false)]);
    }

    #[test]
    fn commit_takes_only_the_chosen_files() {
        let status = "1 .M N... 1 1 1 a a a.rs\0\
                      2 R. N... 1 1 1 a a R100 dopo.rs\0prima.rs\0\
                      ? nuovo.rs\0";
        let mut git = opened(status);
        assert!(press_commit(&mut git, "x", &[]).is_err());
        assert!(press_commit(&mut git, " ", &["a.rs"]).is_err());

        let actions = press_commit(&mut git, "Titolo\n\nCorpo", &["dopo.rs"]).unwrap();
        assert_eq!(
            process(&actions).arguments,
            ["commit", "--file=-", "--only", "--", "dopo.rs", "prima.rs"]
        );
        assert_eq!(process(&actions).input, "Titolo\n\nCorpo");
        assert_eq!(process(&actions).directory, Path::new("/p"));

        // Un file nuovo va prima aggiunto.
        let actions = press_commit(&mut git, "x", &["a.rs", "nuovo.rs"]).unwrap();
        assert_eq!(process(&actions).arguments, ["add", "--", "nuovo.rs"]);
        let actions = finish(&mut git, &actions, "");
        assert_eq!(
            process(&actions).arguments,
            ["commit", "--file=-", "--only", "--", "a.rs", "nuovo.rs"]
        );
        let actions = press_commit(&mut git, "x", &["a.rs", "dopo.rs"]).unwrap();
        assert_eq!(process(&actions).arguments, ["commit", "--file=-", "--all"]);
    }

    #[test]
    fn rollback_asks_keeps_history_and_spares_new_files() {
        let status = "1 .M N... 1 1 1 a a src/a.rs\0\
                      1 A. N... 1 1 1 a a src/aggiunto.rs\0\
                      2 R. N... 1 1 1 a a R100 src/dopo.rs\0prima.rs\0\
                      1 .M N... 1 1 1 a a srcs.rs\0\
                      ? src/nuovo.rs\0";
        let mut git = opened(status);
        let at = |path: &str| DocumentSnapshot {
            path: Some(path.into()),
            ..document("/p/src")
        };
        assert!(git.run_command("rollback", &at("/p/src/nuovo.rs")).is_err());
        assert!(git.run_command("rollback", &at("/p/altro.rs")).is_err());

        let asked = git.run_command("rollback", &at("/p/src")).unwrap();
        assert!(matches!(&asked[..], [Action::Choose { callback, .. }] if callback == "rollback"));
        let actions = git.answered("rollback", "").unwrap();
        assert!(matches!(&actions[0], Action::RecordHistory { paths, .. } if paths.len() == 3));
        assert_eq!(
            process(&actions).arguments[5..],
            ["src/a.rs", "src/dopo.rs", "prima.rs"]
        );
        let actions = finish(&mut git, &actions, "");
        assert_eq!(
            process(&actions).arguments,
            [
                "rm",
                "--cached",
                "--force",
                "--quiet",
                "--",
                "src/aggiunto.rs"
            ]
        );
        let actions = finish(&mut git, &actions, "");
        assert!(actions.contains(&Action::ReloadFiles));
    }

    #[test]
    fn commit_needs_saved_files() {
        let mut git = opened("1 .M N... 1 1 1 a a a.rs\0");
        let unsaved = DocumentSnapshot {
            unsaved_files: 1,
            ..document("/p/src")
        };
        let event = PanelEvent::ButtonPressed {
            button: "commit".into(),
            input: "x".into(),
            checked: vec!["a.rs".into()],
        };
        assert!(git.on_panel("commit", event, &unsaved).is_err());
    }

    #[test]
    fn push_asks_first_and_publishes_new_branches() {
        let push = |status: &str| {
            opened(status)
                .run_command("push", &document("/p/src"))
                .unwrap()
                .remove(0)
        };
        assert!(matches!(
            push("# branch.head main\0# branch.upstream origin/main\0# branch.ab +0 -0\0"),
            Action::ShowMessage(_)
        ));
        assert!(matches!(
            push("# branch.head main\0# branch.upstream origin/main\0# branch.ab +1 -0\0"),
            Action::Choose { callback, .. } if callback == "push"
        ));
        assert!(matches!(
            push("# branch.head prova\0"),
            Action::Choose { callback, .. } if callback == "push"
        ));
    }

    #[test]
    fn branch_names_cannot_become_options() {
        assert!(opened("").answered("create-branch", "--force").is_err());
    }
}
