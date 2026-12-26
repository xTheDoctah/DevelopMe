//! Container, immagini e Compose, usando il comando `docker` installato.
//!
//! Finché il pannello non viene aperto la prima volta, il plugin non esegue nulla.

use std::path::{Path, PathBuf};

use developme_plugin_api::{
    API_VERSION, Action, Choice, Command, DockSide, DocumentSnapshot, Event, Manifest, MarkKind,
    Panel, PanelButton, PanelContent, PanelEvent, PanelRow, Plugin, Process, ProcessOutput,
    Response,
};

const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.2" stroke-linejoin="round" stroke-linecap="round"><path d="M1.5 8.6h11.2c.9 0 1.6-.4 2-1.1-.5-.4-1.200-.5-1.900-.3M1.500 8.600c0 2.900 1.900 4.600 4.900 4.600 3.300 0 5.500-1.700 6.300-4.600M3 6.300h2v2.300H3zM5.500 6.300h2v2.300h-2zM8 6.300h2v2.300H8zM5.500 3.600h2v2.300h-2zM8 3.600h2v2.300H8z"/></svg>"#;

type Actions = Result<Vec<Action>, String>;

#[derive(Default)]
pub struct Docker {
    project: Option<PathBuf>,
    /// Il pannello è stato aperto almeno una volta.
    active: bool,
    containers: Vec<Container>,
    images: Vec<Image>,
    /// Il progetto ha un file Compose valido.
    compose: bool,
    /// Perché Docker non risponde.
    error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct Container {
    id: String,
    name: String,
    image: String,
    running: bool,
    status: String,
    compose_project: String,
}

#[derive(Debug, Clone, PartialEq)]
struct Image {
    id: String,
    name: String,
    size: String,
}

impl Plugin for Docker {
    fn manifest(&self) -> Manifest {
        let command = |id: &str, title: &str| Command {
            id: id.into(),
            title: title.into(),
            default_keys: None,
            for_files: false,
        };
        let modifier = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "alt"
        };
        Manifest {
            api_version: API_VERSION,
            id: "docker".into(),
            name: "Docker".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            menu: true,
            panels: vec![Panel {
                id: "docker".into(),
                title: "Docker".into(),
                icon: ICON.into(),
                side: DockSide::Right,
                default_keys: Some(format!("{modifier}-8")),
            }],
            commands: vec![
                command("up", "Compose: avvia i servizi"),
                command("down", "Compose: ferma e rimuovi i servizi…"),
                command("logs", "Compose: log dei servizi"),
                command("build", "Costruisci l'immagine dal Dockerfile"),
                command("refresh", "Aggiorna container e immagini"),
            ],
        }
    }

    fn on_event(&mut self, event: Event, document: &DocumentSnapshot) -> Actions {
        self.project = document.project.clone();
        Ok(match event {
            Event::ProjectChanged => {
                self.compose = false;
                self.refresh()
            }
            Event::WindowActivated => self.refresh(),
            Event::DocumentSaved if is_compose_file(document.path.as_deref()) => self.refresh(),
            _ => Vec::new(),
        })
    }

    fn run_command(&mut self, command: &str, _: &DocumentSnapshot) -> Actions {
        self.command(command)
    }

    fn on_panel(&mut self, _: &str, event: PanelEvent, document: &DocumentSnapshot) -> Actions {
        self.project = document.project.clone();
        match event {
            PanelEvent::Shown => {
                self.active = true;
                Ok(self.refresh())
            }
            PanelEvent::ButtonPressed { button, .. } => self.command(&button),
            PanelEvent::RowActivated(row) => self.choose_action(&row),
        }
    }

    fn on_response(&mut self, callback: &str, response: Response, _: &DocumentSnapshot) -> Actions {
        match response {
            Response::Text(choice) => self.chosen(callback, &choice),
            Response::Process(output) => self.finished(callback, output),
            Response::Lines(_) => Ok(Vec::new()),
        }
    }
}

fn is_compose_file(path: Option<&Path>) -> bool {
    let name = path
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy());
    name.is_some_and(|name| {
        (name.starts_with("compose") || name.starts_with("docker-compose"))
            && (name.ends_with(".yml") || name.ends_with(".yaml"))
    })
}

fn process(directory: Option<&Path>, arguments: &[&str], callback: &str) -> Process {
    Process {
        program: "docker".into(),
        arguments: arguments
            .iter()
            .map(|argument| (*argument).into())
            .collect(),
        directory: directory.map_or_else(std::env::temp_dir, Path::to_owned),
        callback: callback.into(),
        ..Process::default()
    }
}

fn confirm(title: String, choice: &str, callback: &str) -> Action {
    Action::Choose {
        title,
        choices: vec![Choice {
            value: callback.into(),
            title: choice.into(),
            detail: "Invio conferma, Esc annulla".into(),
        }],
        callback: callback.into(),
    }
}

/// Un tag valido per Docker a partire dal nome della cartella.
fn image_name(project: &Path) -> String {
    let name = project
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase());
    let mut tag = String::new();
    for ch in name.unwrap_or_default().chars() {
        match ch {
            'a'..='z' | '0'..='9' => tag.push(ch),
            _ if !tag.is_empty() && !tag.ends_with('-') => tag.push('-'),
            _ => {}
        }
    }
    match tag.trim_end_matches('-') {
        "" => "progetto".into(),
        tag => tag.into(),
    }
}

impl Docker {
    fn project(&self) -> Result<&Path, String> {
        self.project
            .as_deref()
            .ok_or_else(|| "apri prima una cartella".into())
    }

    fn query(&self, arguments: &[&str], callback: &str) -> Action {
        Action::RunProcess(process(self.project.as_deref(), arguments, callback))
    }

    fn console(&self, title: &str, arguments: &[&str]) -> Action {
        Action::RunInConsole {
            title: title.into(),
            process: process(self.project.as_deref(), arguments, "changed"),
        }
    }

    fn refresh(&self) -> Vec<Action> {
        if !self.active {
            return Vec::new();
        }
        let containers = "{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.State}}\t{{.Status}}\t\
                          {{.Label \"com.docker.compose.project\"}}";
        let images = "{{.ID}}\t{{.Repository}}:{{.Tag}}\t{{.Size}}";
        let mut actions = vec![
            self.query(
                &["ps", "--all", "--no-trunc", "--format", containers],
                "containers",
            ),
            self.query(&["images", "--format", images], "images"),
        ];
        if let Some(project) = &self.project {
            // Il percorso nel callback scarta la risposta se nel frattempo si cambia progetto.
            let callback = format!("compose:{}", project.display());
            actions.push(self.query(&["compose", "config", "--services"], &callback));
        }
        actions
    }

    fn command(&mut self, command: &str) -> Actions {
        match command {
            "refresh" => {
                self.active = true;
                Ok(self.refresh())
            }
            "up" => {
                self.project()?;
                Ok(vec![self.console(
                    "Compose",
                    &["compose", "up", "--detach", "--build"],
                )])
            }
            "logs" => {
                self.project()?;
                let arguments = ["compose", "logs", "--follow", "--tail", "500"];
                Ok(vec![self.console("Compose: log", &arguments)])
            }
            "down" => {
                self.project()?;
                Ok(vec![confirm(
                    "Fermare e rimuovere i container di questo progetto? I volumi restano".into(),
                    "Ferma e rimuovi",
                    "compose-down",
                )])
            }
            "build" => {
                let name = image_name(self.project()?);
                let arguments = ["build", "--progress", "plain", "--tag", &name, "."];
                Ok(vec![self.console(&format!("Immagine {name}"), &arguments)])
            }
            _ => Err(format!("comando sconosciuto: {command}")),
        }
    }

    fn container(&self, id: &str) -> Result<&Container, String> {
        (self.containers.iter())
            .find(|container| container.id == id)
            .ok_or_else(|| "il container non c'è più".into())
    }

    fn choose_action(&self, row: &str) -> Actions {
        let (kind, id) = row.split_once(':').unwrap_or((row, ""));
        let (title, choices): (_, &[(&str, &str)]) = match kind {
            "container" => {
                let container = self.container(id)?;
                let choices: &[_] = if container.running {
                    &[
                        ("logs", "Mostra i log"),
                        ("restart", "Riavvia"),
                        ("stop", "Ferma"),
                        ("inspect", "Dettagli"),
                    ]
                } else {
                    &[
                        ("start", "Avvia"),
                        ("logs", "Mostra i log"),
                        ("inspect", "Dettagli"),
                        ("remove", "Elimina…"),
                    ]
                };
                (container.name.clone(), choices)
            }
            "image" => {
                let image = (self.images.iter())
                    .find(|image| image.id == id)
                    .ok_or("l'immagine non c'è più")?;
                (
                    image.name.clone(),
                    &[("inspect", "Dettagli"), ("remove-image", "Elimina…")],
                )
            }
            _ => return Ok(Vec::new()),
        };
        let choices = choices
            .iter()
            .map(|(value, title)| Choice {
                value: (*value).into(),
                title: (*title).into(),
                detail: String::new(),
            })
            .collect();
        Ok(vec![Action::Choose {
            title,
            choices,
            callback: format!("on:{id}"),
        }])
    }

    fn chosen(&self, callback: &str, choice: &str) -> Actions {
        if callback == "compose-down" {
            return Ok(vec![self.console("Compose", &["compose", "down"])]);
        }
        let Some((kind, id)) = callback.split_once(':') else {
            return Ok(Vec::new());
        };
        match (kind, choice) {
            ("remove", _) => Ok(vec![self.query(&["rm", id], "changed")]),
            ("remove-image", _) => Ok(vec![self.query(&["rmi", id], "changed")]),
            (_, "remove") => {
                let name = &self.container(id)?.name;
                let title =
                    format!("Eliminare il container {name}? I dati al suo interno andranno persi");
                Ok(vec![confirm(title, "Elimina", &format!("remove:{id}"))])
            }
            (_, "remove-image") => Ok(vec![confirm(
                "Eliminare questa immagine?".into(),
                "Elimina",
                &format!("remove-image:{id}"),
            )]),
            (_, "logs") => {
                let title = format!("Log di {}", self.container(id)?.name);
                Ok(vec![self.console(
                    &title,
                    &["logs", "--follow", "--tail", "500", id],
                )])
            }
            (_, "inspect") => Ok(vec![self.query(&["inspect", id], "inspect")]),
            (_, "start" | "stop" | "restart") => Ok(vec![
                Action::ShowMessage("Docker: operazione in corso…".into()),
                self.query(&[choice, id], "changed"),
            ]),
            _ => Ok(Vec::new()),
        }
    }

    fn finished(&mut self, callback: &str, output: ProcessOutput) -> Actions {
        let failure = || {
            let reason = output.stderr.trim();
            reason
                .lines()
                .next()
                .unwrap_or("docker non ha risposto")
                .to_owned()
        };
        match callback {
            "containers" => {
                self.error = (!output.success).then(failure);
                self.containers = parse_containers(&output.stdout);
                Ok(vec![self.panel()])
            }
            "images" => {
                self.images = parse_images(&output.stdout);
                Ok(vec![self.panel()])
            }
            "inspect" if output.success => Ok(vec![Action::OpenText {
                title: "docker-inspect.json".into(),
                text: output.stdout,
            }]),
            "changed" => {
                let mut actions = self.refresh();
                // Dei programmi nel pannello Esecuzione l'errore si legge già lì.
                if !output.success && !output.stderr.is_empty() {
                    actions.push(Action::ShowMessage(format!("Docker: {}", failure())));
                }
                Ok(actions)
            }
            _ if callback.starts_with("compose:") => {
                let project = self
                    .project
                    .as_deref()
                    .map(|project| project.display().to_string());
                if project.as_deref() == callback.strip_prefix("compose:") {
                    self.compose = output.success && !output.stdout.trim().is_empty();
                }
                Ok(vec![self.panel()])
            }
            _ if output.success => Ok(Vec::new()),
            _ => Err(failure()),
        }
    }

    fn panel(&self) -> Action {
        let containers = self.containers.iter().map(|container| PanelRow {
            value: format!("container:{}", container.id),
            title: match container.compose_project.as_str() {
                "" => container.name.clone(),
                project => format!("{project} / {}", container.name),
            },
            detail: format!("{}, {}", container.status, container.image),
            mark: container.running.then_some(MarkKind::Added),
            checked: None,
            file: None,
        });
        let images = self.images.iter().map(|image| PanelRow {
            value: format!("image:{}", image.id),
            title: image.name.clone(),
            detail: format!("immagine, {}", image.size),
            ..PanelRow::default()
        });
        let button = |value: &str, title: &str| PanelButton {
            value: value.into(),
            title: title.into(),
        };
        let mut buttons = Vec::new();
        if self.compose && self.error.is_none() {
            buttons.push(button("up", "Compose up"));
            buttons.push(button("down", "Compose down"));
            buttons.push(button("logs", "Log"));
        }
        buttons.push(button("refresh", "Aggiorna"));
        Action::SetPanel {
            panel: "docker".into(),
            content: PanelContent {
                rows: containers.chain(images).collect(),
                empty: match &self.error {
                    Some(error) => format!("Docker non è disponibile: {error}"),
                    None => "Nessun container e nessuna immagine".into(),
                },
                buttons,
                ..PanelContent::default()
            },
        }
    }
}

fn parse_containers(output: &str) -> Vec<Container> {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t').map(str::to_owned);
            Some(Container {
                id: fields.next()?,
                name: fields.next()?,
                image: fields.next()?,
                running: matches!(fields.next()?.as_str(), "running" | "paused" | "restarting"),
                status: fields.next()?,
                compose_project: fields.next().unwrap_or_default(),
            })
        })
        .collect()
}

fn parse_images(output: &str) -> Vec<Image> {
    let mut images: Vec<Image> = Vec::new();
    for line in output.lines() {
        let mut fields = line.split('\t');
        let (Some(id), Some(name), Some(size)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        // Un'immagine con più nomi compare una volta per nome.
        match images.iter_mut().find(|image| image.id == id) {
            Some(image) => image.name += &format!(", {name}"),
            None => images.push(Image {
                id: id.into(),
                name: name.into(),
                size: size.into(),
            }),
        }
    }
    images
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> DocumentSnapshot {
        DocumentSnapshot {
            path: None,
            text: String::new(),
            selection: 0..0,
            project: Some("/p/Mio Progetto!".into()),
            unsaved_files: 0,
        }
    }

    fn output(stdout: &str) -> Response {
        Response::Process(ProcessOutput {
            success: true,
            stdout: stdout.into(),
            stderr: String::new(),
        })
    }

    fn arguments(action: &Action) -> &[String] {
        match action {
            Action::RunProcess(process) | Action::RunInConsole { process, .. } => {
                &process.arguments
            }
            action => panic!("{action:?}"),
        }
    }

    fn opened() -> Docker {
        let mut docker = Docker::default();
        let actions = docker
            .on_panel("docker", PanelEvent::Shown, &snapshot())
            .unwrap();
        assert_eq!(actions.len(), 3);
        docker
            .on_response(
                "containers",
                output("aaa\tweb\tnginx\trunning\tUp 2 hours\tsito\nbbb\tdb\tpostgres\texited\tExited (0)\t\n"),
                &snapshot(),
            )
            .unwrap();
        docker
    }

    #[test]
    fn nothing_runs_until_the_panel_is_opened() {
        let mut docker = Docker::default();
        for event in [Event::ProjectChanged, Event::WindowActivated] {
            assert!(docker.on_event(event, &snapshot()).unwrap().is_empty());
        }
    }

    #[test]
    fn panel_lists_containers_and_images() {
        let mut docker = opened();
        let images = "i1\tnginx:latest\t50MB\ni1\tnginx:1\t50MB\n";
        let mut actions = docker
            .on_response("images", output(images), &snapshot())
            .unwrap();
        let Action::SetPanel { content, .. } = actions.remove(0) else {
            panic!();
        };
        let rows: Vec<_> = (content.rows.iter())
            .map(|row| (row.value.as_str(), row.title.as_str(), row.mark.is_some()))
            .collect();
        assert_eq!(
            rows,
            [
                ("container:aaa", "sito / web", true),
                ("container:bbb", "db", false),
                ("image:i1", "nginx:latest, nginx:1", false),
            ]
        );
    }

    #[test]
    fn compose_buttons_need_a_compose_file() {
        let mut docker = opened();
        let callback = "compose:/p/Mio Progetto!";
        docker
            .on_response("compose:/altro", output("web\n"), &snapshot())
            .unwrap();
        assert!(!docker.compose);
        docker
            .on_response(callback, output("web\n"), &snapshot())
            .unwrap();
        assert!(docker.compose);
    }

    #[test]
    fn deleting_and_compose_down_ask_first() {
        let mut docker = opened();
        let asked = docker.on_response("on:bbb", Response::Text("remove".into()), &snapshot());
        let Action::Choose { callback, .. } = &asked.unwrap()[0] else {
            panic!("manca la conferma");
        };
        let actions = docker
            .on_response(callback, Response::Text(callback.clone()), &snapshot())
            .unwrap();
        assert_eq!(arguments(&actions[0]), ["rm", "bbb"]);

        let asked = docker.run_command("down", &snapshot()).unwrap();
        assert!(matches!(asked[0], Action::Choose { .. }));
    }

    #[test]
    fn image_names_are_valid_tags() {
        assert_eq!(image_name(Path::new("/p/Mio Progetto!")), "mio-progetto");
        assert_eq!(image_name(Path::new("/p/日本")), "progetto");
    }

    #[test]
    fn a_missing_docker_is_explained_in_the_panel() {
        let mut docker = opened();
        let failed = Response::Process(ProcessOutput {
            success: false,
            stdout: String::new(),
            stderr: "docker: file non trovato\naltro".into(),
        });
        let actions = docker
            .on_response("containers", failed, &snapshot())
            .unwrap();
        let Action::SetPanel { content, .. } = &actions[0] else {
            panic!();
        };
        assert!(content.rows.is_empty() && content.empty.ends_with("file non trovato"));
    }
}
