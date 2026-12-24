//! Integrazione con git, inclusa nell'editor.
//!
//! Usa il comando `git` installato, quindi valgono configurazione, credenziali e hook
//! dell'utente. Il plugin decide soltanto cosa eseguire: lo esegue l'editor.

mod status;

use std::path::{Path, PathBuf};

use developme_plugin_api::{
    API_VERSION, Action, Choice, Command, DocumentSnapshot, Event, FileMark, Manifest, Plugin,
    Process, ProcessOutput, Response,
};

use status::{ChangeKind, Status, files};

type Actions = Result<Vec<Action>, String>;

#[derive(Default)]
pub struct Git {
    directory: Option<PathBuf>,
    /// Cambia con `directory`, per scartare le risposte sul progetto precedente.
    generation: usize,
    repository: Option<Repository>,
}

struct Repository {
    root: PathBuf,
    status: Status,
}

impl Plugin for Git {
    fn manifest(&self) -> Manifest {
        let command = |id: &str, title: &str, keys: Option<&str>| Command {
            id: id.into(),
            title: title.into(),
            default_keys: keys.map(str::to_owned),
        };
        Manifest {
            api_version: API_VERSION,
            id: "git".into(),
            name: "Git".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            commands: vec![
                command("commit", "Commit…", Some("secondary-k")),
                command("push", "Push…", Some("secondary-shift-k")),
                command("pull", "Aggiorna progetto (pull)", Some("secondary-t")),
                command("changes", "Mostra modifiche…", None),
                command("diff", "Confronta file con l'ultimo commit", None),
                command("add", "Aggiungi file a git", Some("secondary-alt-a")),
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
        if matches!(command, "commit" | "pull" | "switch") && document.unsaved_files > 0 {
            return Err("ci sono file non salvati: salvali prima di continuare".into());
        }
        match command {
            "commit" => {
                let staged = status.files.iter().filter(|file| file.staged).count();
                let tracked = status
                    .files
                    .iter()
                    .filter(|file| file.kind != ChangeKind::Untracked)
                    .count();
                if status
                    .files
                    .iter()
                    .any(|file| file.kind == ChangeKind::Conflict)
                {
                    return Err("risolvi prima i conflitti".into());
                }
                let (content, callback) = match (staged, tracked) {
                    (0, 0) if status.files.is_empty() => return Err("niente da salvare".into()),
                    (0, 0) => {
                        return Err("ci sono solo file nuovi: aggiungili a git prima".into());
                    }
                    (0, tracked) => (files(tracked), "commit-all"),
                    (staged, _) => (format!("{} già in staging", files(staged)), "commit-staged"),
                };
                Ok(vec![Action::AskText {
                    title: format!("Messaggio di commit — {content}"),
                    multiline: true,
                    callback: callback.into(),
                }])
            }
            "push" => {
                let branch = status.branch.as_deref().ok_or("nessun ramo attivo")?;
                let (title, callback) = match &status.upstream {
                    Some(_) if status.ahead == 0 => {
                        return Ok(vec![Action::ShowMessage("Niente da inviare".into())]);
                    }
                    Some(upstream) => {
                        let commits = match status.ahead {
                            1 => "1 commit".into(),
                            ahead => format!("{ahead} commit"),
                        };
                        (format!("Invia {commits} a {upstream}"), "push")
                    }
                    None => (format!("Pubblica il ramo {branch} su origin"), "publish"),
                };
                Ok(vec![Action::Choose {
                    title: "Confermi il push?".into(),
                    choices: vec![Choice {
                        value: String::new(),
                        title,
                        detail: "Invio conferma, Esc annulla".into(),
                    }],
                    callback: callback.into(),
                }])
            }
            "pull" => Ok(vec![
                Action::ShowMessage("Pull in corso…".into()),
                self.git(&["pull", "--no-edit"], "pulled"),
            ]),
            "changes" => {
                if status.files.is_empty() {
                    return Ok(vec![Action::ShowMessage("Nessuna modifica".into())]);
                }
                let choices = status
                    .files
                    .iter()
                    .map(|file| Choice {
                        value: file.path.clone(),
                        title: file.path.clone(),
                        detail: match file.staged {
                            true => format!("{}, in staging", file.kind.label()),
                            false => file.kind.label().into(),
                        },
                    })
                    .collect();
                Ok(vec![Action::Choose {
                    title: "File modificati".into(),
                    choices,
                    callback: "diff".into(),
                }])
            }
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
            Some(_) => vec![Action::SetStatus(None), Action::SetFileMarks(Vec::new())],
            None => Vec::new(),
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
        Ok(parts.join("/"))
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

    fn answered(&mut self, callback: &str, text: &str) -> Actions {
        let directory = self.directory.clone().unwrap_or_default();
        match callback {
            "commit-all" | "commit-staged" => {
                if text.trim().is_empty() {
                    return Err("il messaggio di commit è vuoto".into());
                }
                let mut arguments = vec!["commit", "--file=-"];
                if callback == "commit-all" {
                    arguments.push("--all");
                }
                Ok(vec![self.process(directory, &arguments, text, "committed")])
            }
            "push" => Ok(vec![
                Action::ShowMessage("Push in corso…".into()),
                self.git(&["push"], "pushed"),
            ]),
            "publish" => Ok(vec![
                Action::ShowMessage("Push in corso…".into()),
                self.git(&["push", "--set-upstream", "origin", "HEAD"], "pushed"),
            ]),
            "diff" => self.diff(text),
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
            "committed" => vec![message(&output, "Commit creato")],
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
        vec![
            Action::SetStatus(Some(repository.status.summary())),
            Action::SetFileMarks(marks),
        ]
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

    #[test]
    fn commit_never_includes_untracked_files_silently() {
        let run = |status: &str| opened(status).run_command("commit", &document("/p/src"));
        let callback = |status: &str| match run(status).unwrap().remove(0) {
            Action::AskText { callback, .. } => callback,
            action => panic!("{action:?}"),
        };
        let change = |codes: &str| format!("1 {codes} N... 1 1 1 a a a.rs\0");
        assert!(run("").is_err());
        assert!(run("? segreto.env\0").is_err());
        assert_eq!(
            callback(&format!("{}? segreto.env\0", change(".M"))),
            "commit-all"
        );
        assert_eq!(callback(&change("M.")), "commit-staged");

        let mut git = opened(&change(".M"));
        let unsaved = DocumentSnapshot {
            unsaved_files: 1,
            ..document("/p/src")
        };
        assert!(git.run_command("commit", &unsaved).is_err());
        assert!(git.answered("commit-all", " \n").is_err());
        let actions = git.answered("commit-all", "Titolo\n\nCorpo").unwrap();
        assert_eq!(process(&actions).arguments, ["commit", "--file=-", "--all"]);
        assert_eq!(process(&actions).input, "Titolo\n\nCorpo");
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
            Action::Choose { callback, .. } if callback == "publish"
        ));
    }

    #[test]
    fn branch_names_cannot_become_options() {
        assert!(opened("").answered("create-branch", "--force").is_err());
    }
}
