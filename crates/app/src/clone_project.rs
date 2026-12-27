//! Finestra per scaricare un progetto con git: da un indirizzo, da GitHub o da GitLab.
//!
//! L'elenco dei propri repository viene da `gh` e `glab`: l'accesso resta affidato a loro.

use std::{
    ops::Range,
    path::{Path, PathBuf},
    time::Duration,
};

use developme_core::Document;
use developme_plugin_api::Process;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    PathPromptOptions, Task, Window, div, prelude::*, px, relative, uniform_list,
};

use crate::{
    commands::{Indent, Newline, Outdent},
    editor::Editor,
    icons,
    new_project::{absolute_place, default_place},
    process::{self, Limited, Running, StreamEvent},
    settings::Settings,
    theme,
    widgets::{button, field, popup, primary_button},
};

/// Oltre, l'elenco dei repository si considera irraggiungibile.
const LISTING_LIMIT: Duration = Duration::from_secs(60);
const LOG_LIMIT: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Git,
    GitHub,
    GitLab,
}

impl Source {
    pub const ALL: [Self; 3] = [Self::Git, Self::GitHub, Self::GitLab];

    pub fn id(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Git => "Da un indirizzo",
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Git => icons::BRANCH,
            Self::GitHub => icons::GITHUB,
            Self::GitLab => icons::GITLAB,
        }
    }

    /// Il sito, e il programma che ne conosce l'accesso.
    fn service(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Git => None,
            Self::GitHub => Some(("https://github.com", "gh")),
            Self::GitLab => Some(("https://gitlab.com", "glab")),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Repository {
    /// Con il proprietario: `utente/progetto`.
    name: String,
    url: String,
    detail: String,
}

enum Listing {
    /// Per un indirizzo git non c'è nulla da elencare.
    None,
    Loading,
    Failed(String),
    Ready(Vec<Repository>),
}

/// Legge le risposte di GitHub e GitLab. Più pagine possono arrivare come array separati.
fn repositories(json: &[u8]) -> Result<Vec<Repository>, String> {
    let mut found = Vec::new();
    for page in serde_json::Deserializer::from_slice(json).into_iter::<serde_json::Value>() {
        let page = page.map_err(|error| format!("Risposta non valida: {error}"))?;
        for item in page.as_array().ok_or("Risposta inattesa")? {
            let text = |names: [&str; 2]| names.iter().find_map(|name| item[*name].as_str());
            let (Some(name), Some(url)) = (
                text(["full_name", "path_with_namespace"]),
                text(["clone_url", "http_url_to_repo"]),
            ) else {
                continue;
            };
            found.push(Repository {
                name: name.into(),
                url: url.into(),
                detail: item["description"].as_str().unwrap_or_default().into(),
            });
        }
    }
    Ok(found)
}

fn ask(program: &Path, arguments: &[&str]) -> Result<Vec<u8>, String> {
    let process = Process {
        program: program.display().to_string(),
        arguments: arguments.iter().map(|text| (*text).into()).collect(),
        directory: std::env::temp_dir(),
        environment: vec![
            ("GH_PROMPT_DISABLED".into(), "1".into()),
            ("NO_COLOR".into(), "1".into()),
        ],
        ..Process::default()
    };
    match process::run_for(&process, LISTING_LIMIT) {
        Ok(Limited::Finished {
            success: true,
            stdout,
            ..
        }) => Ok(stdout),
        Ok(Limited::Finished { stderr, .. }) => {
            let line = stderr.lines().map(str::trim).find(|line| !line.is_empty());
            Err(line.unwrap_or("Elenco non disponibile").to_owned())
        }
        Ok(Limited::TimedOut) => Err("Nessuna risposta entro un minuto".into()),
        Err(error) => Err(error.to_string()),
    }
}

/// Va chiamata in background.
fn list(source: Source, program: &Path) -> Result<Vec<Repository>, String> {
    let path = match source {
        Source::Git => return Ok(Vec::new()),
        Source::GitHub => "user/repos?per_page=100&sort=pushed",
        Source::GitLab => {
            // Senza accesso GitLab elencherebbe i progetti pubblici di tutti.
            ask(program, &["api", "user"])?;
            "projects?membership=true&simple=true&per_page=100&order_by=last_activity_at"
        }
    };
    repositories(&ask(program, &["api", "--paginate", path])?)
}

pub fn find_program(name: &str, folders: &[PathBuf]) -> Option<PathBuf> {
    let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    (folders.iter())
        .map(|folder| folder.join(&name))
        .find(|path| path.is_file())
}

/// L'indirizzo da cui scaricare ciò che l'utente ha scritto.
fn address(source: Source, text: &str) -> Result<String, String> {
    if text.is_empty() {
        return Err("Indica il repository".into());
    }
    let is_ssh = text
        .split_once(':')
        .is_some_and(|(host, path)| host.contains('@') && !host.contains('/') && !path.is_empty());
    if text.contains("://") || is_ssh || Path::new(text).is_absolute() {
        return Ok(text.into());
    }
    let Some((site, _)) = source.service() else {
        return Err("Scrivi l'indirizzo completo, per esempio https://…".into());
    };
    let parts: Vec<_> = text.trim_end_matches(".git").split('/').collect();
    let valid = parts.iter().all(|part| {
        !part.is_empty()
            && *part != "."
            && *part != ".."
            && (part.chars()).all(|ch| ch.is_alphanumeric() || "-_.".contains(ch))
    });
    // Su GitLab i gruppi possono contenerne altri.
    let depth = parts.len() == 2 || (source == Source::GitLab && parts.len() > 2);
    match valid && depth {
        true => Ok(format!("{site}/{}.git", parts.join("/"))),
        false => Err("Scegli un repository, o scrivi utente/progetto".into()),
    }
}

/// La cartella che creerebbe git.
fn folder_of(address: &str) -> Result<String, String> {
    let path = match address.split_once("://") {
        Some((_, rest)) => rest.split_once('/').map_or("", |(_, path)| path),
        None => address,
    };
    let path = path.trim_end_matches(['/', '\\']);
    let name = path.rsplit(['/', '\\', ':']).next().unwrap_or_default();
    let name = name.strip_suffix(".git").unwrap_or(name);
    match name {
        "" | "." | ".." => Err("L'indirizzo non contiene il nome del progetto".into()),
        name => Ok(name.into()),
    }
}

/// `helper` dà le credenziali di `gh` o `glab`, anche per i pull successivi.
fn clone_process(address: &str, root: &Path, helper: Option<&Path>) -> Process {
    let mut arguments = vec!["clone".to_owned(), "--progress".into()];
    let host = address
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next());
    if let (Some(host), Some(program)) = (host, helper) {
        // Git lo esegue con `sh`, anche su Windows.
        let program = program.display().to_string();
        let program = match cfg!(windows) {
            true => program.replace('\\', "/"),
            false => program.replace('\'', r"'\''"),
        };
        arguments.push("--config".into());
        arguments.push(format!(
            "credential.https://{host}.helper=!'{program}' auth git-credential"
        ));
    }
    arguments.extend(["--".into(), address.to_owned(), root.display().to_string()]);
    Process {
        program: "git".into(),
        arguments,
        directory: std::env::temp_dir(),
        // Senza terminale nessuno potrebbe rispondere: meglio un errore di un'attesa.
        environment: vec![("GIT_TERMINAL_PROMPT".into(), "0".into())],
        ..Process::default()
    }
}

fn lines(log: &str) -> impl DoubleEndedIterator<Item = &str> {
    log.split(['\r', '\n'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

/// Le ultime righe, senza quelle dell'avanzamento.
fn failure(log: &str) -> String {
    let mut last: Vec<_> = lines(log)
        .rev()
        .filter(|line| !line.contains('%'))
        .take(3)
        .collect();
    last.reverse();
    match last.is_empty() {
        true => "Progetto non scaricato".into(),
        false => format!("Progetto non scaricato: {}", last.join(" ")),
    }
}

fn append(log: &mut String, text: &str) {
    log.push_str(text);
    if log.len() > LOG_LIMIT {
        let mut start = log.len() - LOG_LIMIT / 2;
        while !log.is_char_boundary(start) {
            start += 1;
        }
        log.drain(..start);
    }
}

pub enum CloneEvent {
    Closed,
    Cloned(PathBuf),
}

pub struct CloneView {
    source: Source,
    /// Repository e posizione.
    fields: [Entity<Editor>; 2],
    /// Dove cercare `gh` e `glab`.
    folders: Vec<PathBuf>,
    listing: Listing,
    _loading: Option<Task<()>>,
    /// Lasciandolo cadere git si ferma e toglie ciò che aveva scaricato.
    running: Option<(Running, Task<()>)>,
    log: String,
    error: Option<String>,
}

impl EventEmitter<CloneEvent> for CloneView {}

impl CloneView {
    /// `near` è un progetto: il nuovo va di fianco.
    pub fn new(
        source: Source,
        near: Option<&Path>,
        folders: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let place = default_place(near);
        let fields = [
            cx.new(|cx| Editor::field("", cx)),
            cx.new(|cx| Editor::field(&place, cx)),
        ];
        for field in &fields {
            cx.observe(field, |this, _, cx| {
                if !this.is_cloning() {
                    this.error = None;
                }
                cx.notify();
            })
            .detach();
        }
        cx.on_app_quit(|this, _| {
            this.running = None;
            async {}
        })
        .detach();
        let mut this = Self {
            source,
            fields,
            folders,
            listing: Listing::None,
            _loading: None,
            running: None,
            log: String::new(),
            error: None,
        };
        this.load(cx);
        this
    }

    pub fn is_cloning(&self) -> bool {
        self.running.is_some()
    }

    fn text(&self, field: usize, cx: &App) -> String {
        let text = self.fields[field].read(cx).document.text();
        text.trim().to_owned()
    }

    fn set_text(&self, field: usize, text: &str, window: &Window, cx: &mut Context<Self>) {
        self.fields[field].update(cx, |editor, cx| {
            editor.set_document(Document::new(text), window, cx);
            cx.notify();
        });
    }

    fn helper(&self) -> Option<PathBuf> {
        let (_, program) = self.source.service()?;
        find_program(program, &self.folders)
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self._loading = None;
        let Some((_, name)) = self.source.service() else {
            self.listing = Listing::None;
            return;
        };
        let Some(program) = self.helper() else {
            self.listing = Listing::Failed(format!(
                "Per vedere i tuoi repository installa {name} ed esegui \"{name} auth login\" in un \
                 terminale. Senza, puoi scrivere utente/progetto o un indirizzo."
            ));
            return;
        };
        self.listing = Listing::Loading;
        let source = self.source;
        let listing = cx
            .background_executor()
            .spawn(async move { list(source, &program) });
        self._loading = Some(cx.spawn(async move |this, cx| {
            let found = listing.await;
            this.update(cx, |this, cx| {
                this.listing = match found {
                    Ok(found) => Listing::Ready(found),
                    Err(error) => Listing::Failed(format!(
                        "{error}\nSe non hai ancora fatto l'accesso, esegui \"{name} auth login\" in \
                         un terminale, poi premi Aggiorna."
                    )),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn choose_source(&mut self, source: Source, cx: &mut Context<Self>) {
        if self.is_cloning() || self.source == source {
            return;
        }
        self.source = source;
        self.error = None;
        self.load(cx);
        cx.notify();
    }

    /// I repository che contengono ciò che si è scritto; tutti, se se n'è scelto uno.
    fn matching(&self, cx: &App) -> Vec<Repository> {
        let Listing::Ready(found) = &self.listing else {
            return Vec::new();
        };
        let text = self.text(0, cx).to_lowercase();
        let chosen = found.iter().any(|one| one.name.to_lowercase() == text);
        (found.iter())
            .filter(|one| chosen || one.name.to_lowercase().contains(&text))
            .cloned()
            .collect()
    }

    /// Da dove, e in quale cartella.
    fn target(&self, cx: &App) -> Result<(String, PathBuf), String> {
        let text = self.text(0, cx);
        let listed = match &self.listing {
            Listing::Ready(found) => found.iter().find(|one| one.name == text),
            _ => None,
        };
        let address = match listed {
            Some(one) => one.url.clone(),
            None => address(self.source, &text)?,
        };
        let root = absolute_place(&self.text(1, cx))?.join(folder_of(&address)?);
        Ok((address, root))
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.is_cloning() {
            return;
        }
        let started = self.target(cx).and_then(|(address, root)| {
            let used = match std::fs::read_dir(&root) {
                Ok(mut entries) => entries.next().is_some(),
                Err(_) => root.exists(),
            };
            if used {
                return Err(format!("{} esiste già e non è vuota", root.display()));
            }
            let process = clone_process(&address, &root, self.helper().as_deref());
            process::stream(&process)
                .map(|started| (started, root))
                .map_err(|error| format!("Impossibile avviare git: {error}"))
        });
        self.log.clear();
        let ((running, events), root) = match started {
            Ok(started) => started,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        self.error = None;
        let reading = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let updated = this.update(cx, |this, cx| {
                    match event {
                        StreamEvent::Text(text) => append(&mut this.log, &text),
                        StreamEvent::Finished { success, .. } => {
                            if success {
                                cx.emit(CloneEvent::Cloned(root.clone()));
                            } else {
                                this.error = Some(failure(&this.log));
                            }
                            // Per ultimo: contiene l'attività che sta girando.
                            if let Some((running, reading)) = this.running.take() {
                                reading.detach();
                                drop(running);
                            }
                        }
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        self.running = Some((running, reading));
        cx.notify();
    }

    /// Ferma lo scaricamento; se non c'è, chiude la finestra.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        match self.running.take() {
            Some(_) => self.error = Some("Scaricamento annullato".into()),
            None => cx.emit(CloneEvent::Closed),
        }
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = paths.await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            this.set_text(1, &path.display().to_string(), window, cx);
                        }
                    }
                    Ok(Err(error)) => this.error = Some(format!("{error:#}")),
                    Ok(Ok(None)) | Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn move_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let on_first = self.fields[0].focus_handle(cx).is_focused(window);
        window.focus(&self.fields[usize::from(on_first)].focus_handle(cx), cx);
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            self.cancel(cx);
        }
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement + use<>> {
        let colors = theme::colors(cx);
        let text = self.text(0, cx);
        let found = self.matching(cx);
        let shown = range.filter_map(|index| Some((index, found.get(index)?.clone())));
        shown
            .map(|(index, one)| {
                let selector = format!("repository-{}", one.name);
                div()
                    .id(("repository", index))
                    .debug_selector(|| selector)
                    .flex()
                    .items_center()
                    .gap_3()
                    .w_full()
                    .h(px(28.))
                    .px_2()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .map(|row| match one.name == text {
                        true => row.bg(colors.selection),
                        false => row.hover(move |row| row.bg(colors.hover)),
                    })
                    .child(div().flex_none().child(one.name.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(colors.muted)
                            .child(one.detail.replace('\n', " ")),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !this.is_cloning() {
                            this.set_text(0, &one.name, window, cx);
                        }
                    }))
            })
            .collect()
    }

    fn listing(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let colors = theme::colors(cx);
        let note = |text: String| {
            div()
                .p_2()
                .text_color(colors.muted)
                .child(text)
                .into_any_element()
        };
        let content = match &self.listing {
            Listing::None => return None,
            Listing::Loading => note("Cerco i tuoi repository…".into()),
            Listing::Failed(error) => note(error.clone()),
            Listing::Ready(_) => match self.matching(cx).len() {
                0 => note("Nessun repository trovato".into()),
                count => uniform_list("repositories", count, cx.processor(Self::rows))
                    .size_full()
                    .into_any_element(),
            },
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_color(colors.muted).child("I tuoi repository"))
                        .child(
                            button("clone-refresh", "Aggiorna", colors).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.load(cx);
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .child(
                    div()
                        .h(px(220.))
                        .p_1()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(colors.outline())
                        .overflow_hidden()
                        .child(content),
                ),
        )
    }
}

impl Focusable for CloneView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.fields[0].focus_handle(cx)
    }
}

impl Render for CloneView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let line_height = cx.global::<Settings>().preferences().editor_line_height();
        let cloning = self.is_cloning();
        let sources: Vec<_> = Source::ALL
            .into_iter()
            .map(|source| {
                div()
                    .id(source.id())
                    .debug_selector(|| format!("source-{}", source.id()))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py(px(6.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .map(|row| match source == self.source {
                        true => row.bg(colors.selection),
                        false => row.hover(move |row| row.bg(colors.hover)),
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_source(source, cx)))
                    .child(icons::icon(source.icon(), 16., colors.text))
                    .child(source.title())
            })
            .collect();
        let listing = self.listing(cx);
        let input = |index: usize| {
            field(&self.fields[index], colors, window, cx)
                .debug_selector(|| format!("clone-field-{index}"))
                .flex_1()
                .min_w_0()
                .h(line_height + px(6.))
        };
        let label = |text: &'static str| div().text_color(colors.muted).child(text);
        let target = self.target(cx).ok();
        let target = target.map(|(_, root)| format!("Verrà clonato in {}", root.display()));
        let status = match cloning {
            true => Some(
                lines(&self.log)
                    .next_back()
                    .unwrap_or("Scarico…")
                    .to_owned(),
            ),
            false => target,
        };
        let repository = match self.source {
            Source::Git => "Indirizzo del repository",
            _ => "Cerca, oppure scrivi utente/progetto o un indirizzo",
        };
        let form =
            div()
                .id("clone-form")
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_3()
                .p_4()
                .overflow_y_scroll()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(label(repository))
                        .child(div().flex().child(input(0))),
                )
                .children(listing)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(label("Posizione"))
                        .child(div().flex().items_center().gap_2().child(input(1)).child(
                            button("clone-browse", "Sfoglia…", colors).on_click(
                                cx.listener(|this, _, window, cx| this.browse(window, cx)),
                            ),
                        )),
                )
                .child(div().text_color(colors.muted).children(status));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(
                popup(colors)
                    .flex()
                    .flex_col()
                    .w(px(760.))
                    .max_w(relative(0.94))
                    .max_h(relative(0.94))
                    .on_key_down(cx.listener(Self::key_down))
                    .capture_action(cx.listener(|this, _: &Newline, _, cx| {
                        cx.stop_propagation();
                        this.start(cx);
                    }))
                    .capture_action(cx.listener(|this, _: &Indent, window, cx| {
                        cx.stop_propagation();
                        this.move_focus(window, cx);
                    }))
                    .capture_action(cx.listener(|this, _: &Outdent, window, cx| {
                        cx.stop_propagation();
                        this.move_focus(window, cx);
                    }))
                    .child(
                        div()
                            .px_4()
                            .py_2()
                            .border_b_1()
                            .border_color(colors.outline())
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Clona repository"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(170.))
                                    .p_2()
                                    .border_r_1()
                                    .border_color(colors.outline())
                                    .children(sources),
                            )
                            .child(form),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .py_2()
                            .border_t_1()
                            .border_color(colors.outline())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(colors.error)
                                    .children(self.error.clone()),
                            )
                            .child(
                                button("clone-cancel", "Annulla", colors)
                                    .debug_selector(|| "clone-cancel".into())
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                            )
                            .child(
                                primary_button("clone-start", "Clona", colors)
                                    .debug_selector(|| "clone-start".into())
                                    .when(cloning, |button| button.opacity(0.5))
                                    .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_completed() {
        let github = |text| address(Source::GitHub, text);
        assert_eq!(github("a/b").unwrap(), "https://github.com/a/b.git");
        assert_eq!(github("a/b.git").unwrap(), "https://github.com/a/b.git");
        assert!(github("a").is_err() && github("a/b/c").is_err() && github("../b").is_err());
        assert_eq!(
            address(Source::GitLab, "a/b/c").unwrap(),
            "https://gitlab.com/a/b/c.git"
        );
        assert!(address(Source::Git, "a/b").is_err());
        for full in ["https://x.it/a", "git@x.it:a/b.git", "ssh://git@x.it/a"] {
            assert_eq!(address(Source::Git, full).unwrap(), full);
        }
    }

    #[test]
    fn folders_are_named_like_git_does() {
        for (address, name) in [
            ("https://github.com/a/b.git", "b"),
            ("https://github.com/a/b/", "b"),
            ("git@github.com:b.git", "b"),
            ("/tmp/vecchio", "vecchio"),
        ] {
            assert_eq!(folder_of(address).unwrap(), name);
        }
        assert!(folder_of("https://github.com").is_err());
        assert!(folder_of("https://github.com/a/..").is_err());
    }

    #[test]
    fn credentials_are_limited_to_the_host() {
        let helper = Some(Path::new("/bin/gh"));
        let arguments = |address| clone_process(address, Path::new("/x"), helper).arguments;
        assert!(arguments("https://github.com/a/b").contains(
            &"credential.https://github.com.helper=!'/bin/gh' auth git-credential".to_owned()
        ));
        assert_eq!(arguments("git@github.com:a/b").len(), 5);
        let at = |arguments: &[String], text| arguments.iter().position(|one| one == text);
        let dangerous = arguments("--upload-pack=x");
        assert!(at(&dangerous, "--") < at(&dangerous, "--upload-pack=x"));
    }

    #[test]
    fn pages_and_errors_are_read() {
        let json = br#"[{"full_name": "a/b", "clone_url": "u", "description": null}]
            [{"path_with_namespace": "c/d/e", "http_url_to_repo": "v", "description": "x"}]"#;
        let found = repositories(json).unwrap();
        assert_eq!(found[0].name, "a/b");
        assert_eq!(
            (found[1].url.as_str(), found[1].detail.as_str()),
            ("v", "x")
        );
        assert!(repositories(b"{}").is_err());
        let log = "Receiving: 10%\rReceiving: 20%\nfatal: rotto\n";
        assert_eq!(failure(log), "Progetto non scaricato: fatal: rotto");
    }
}
