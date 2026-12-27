//! La finestra "Trova nel progetto": i risultati raggruppati per file e, sotto, l'anteprima
//! di quello scelto.

use std::{
    collections::{BTreeSet, HashMap},
    ops::Range,
    path::{Path, PathBuf},
    time::Duration,
};

use developme_core::{Document, Movement, Query, Replacement, read_file};
use gpui::{
    App, Bounds, ClickEvent, Context, Entity, EventEmitter, FontWeight, HighlightStyle,
    KeyDownEvent, PromptButton, PromptLevel, ScrollStrategy, SharedString, StyledText,
    Subscription, Task, TitlebarOptions, UniformListScrollHandle, Window, WindowBounds,
    WindowDecorations, WindowKind, WindowOptions, div, prelude::*, px, relative, size,
    uniform_list,
};

use crate::{
    commands::{Indent, Move, Newline, Outdent, Quit, ReplaceInProject, SearchInProject},
    docks::hint,
    editor::Editor,
    find_bar::{changed, occurrences},
    frame,
    icons::{self, icon},
    local_history::MAX_FILE,
    project_search::{self, Hit, LABEL, MAX_RESULTS, Outcome, Plan, Progress, Scope, Target},
    search_input::{ROW, SearchChanged, SearchInput},
    settings::Settings,
    theme,
    widgets::{button, icon_button, primary_button},
    workspace::Workspace,
};

/// Dopo l'ultimo tasto, prima di leggere tutto il progetto.
const PAUSE: Duration = Duration::from_millis(250);
/// Testi diversi elencati prima di una sostituzione approssimata.
const MAX_LISTED: usize = 30;
const TITLE: &str = "Trova nel progetto";
/// Righe lasciate sopra l'occorrenza nell'anteprima.
const CONTEXT_ROWS: usize = 4;

pub enum SearchPanelEvent {
    /// Chi conosce il progetto e i file aperti chiami [`SearchPanel::run`].
    Search,
    Open(PathBuf, Hit),
    /// È cambiato il risultato scelto: serve il testo del suo file.
    Preview(PathBuf, Hit),
    ReplaceOne(PathBuf, Hit),
    /// In un file o, con `None`, in tutto il progetto.
    Replace(Option<PathBuf>),
    Leave,
    Quit,
}

enum Row {
    File(PathBuf, usize),
    Hit(PathBuf, Hit),
}

pub struct SearchPanel {
    pub input: Entity<SearchInput>,
    root: PathBuf,
    rows: Vec<Row>,
    hits: usize,
    files: usize,
    /// La riga scelta con le frecce.
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    truncated: bool,
    large: usize,
    pub error: Option<String>,
    /// L'esito dell'ultima sostituzione, e se è un problema.
    notice: Option<(SharedString, bool)>,
    preview: Entity<Editor>,
    /// Falso se non c'è un risultato da mostrare.
    previewing: bool,
    /// La ricerca in corso o in attesa. Lasciandola cadere si ferma anche in background.
    task: Option<Task<()>>,
    /// Una sostituzione sta scrivendo.
    pub busy: bool,
    _changed: Subscription,
}

impl EventEmitter<SearchPanelEvent> for SearchPanel {}

impl SearchPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| SearchInput::new("search", cx));
        let changed = cx.subscribe(&input, |this, _, _: &SearchChanged, cx| this.schedule(cx));
        Self {
            input,
            root: PathBuf::new(),
            rows: Vec::new(),
            hits: 0,
            files: 0,
            selected: None,
            scroll: UniformListScrollHandle::new(),
            truncated: false,
            large: 0,
            error: None,
            notice: None,
            preview: cx.new(|cx| Editor::new(Document::default(), cx)),
            previewing: false,
            task: None,
            busy: false,
            _changed: changed,
        }
    }

    fn clear(&mut self) {
        self.rows.clear();
        (self.hits, self.files, self.large) = (0, 0, 0);
        self.selected = None;
        self.truncated = false;
        self.error = None;
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        // I risultati sono di un altro testo: Invio non deve aprirne uno.
        self.selected = None;
        self.notice = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update(cx, |_, cx| cx.emit(SearchPanelEvent::Search))
                .ok();
        }));
        cx.notify();
    }

    /// Annulla la ricerca precedente e ne comincia una.
    pub fn run(&mut self, scope: Result<Scope, String>, cx: &mut Context<Self>) {
        self.task = None;
        self.clear();
        cx.notify();
        let query = self.input.read(cx).query();
        let (query, scope) = match query.and_then(|query| Ok((query, scope?))) {
            Ok((Some(query), scope)) => (query, scope),
            Ok((None, _)) => {
                self.previewing = false;
                return;
            }
            Err(error) => {
                self.previewing = false;
                self.error = Some(error);
                return;
            }
        };
        self.root = scope.root.clone();
        let (sender, receiver) = async_channel::unbounded();
        cx.background_executor()
            .spawn(async move { project_search::search(&query, scope, &sender) })
            .detach();
        self.task = Some(cx.spawn(async move |this, cx| {
            while let Ok(first) = receiver.recv().await {
                // Tutto ciò che è già arrivato, in un solo aggiornamento.
                let more = std::iter::from_fn(|| receiver.try_recv().ok());
                let progress: Vec<_> = std::iter::once(first).chain(more).collect();
                let updated = this.update(cx, |this, cx| {
                    progress.into_iter().for_each(|part| this.add(part));
                    if this.selected.is_none() {
                        this.step(true, cx);
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
        }));
    }

    fn add(&mut self, progress: Progress) {
        match progress {
            Progress::File(path, hits) => {
                self.files += 1;
                self.hits += hits.len();
                self.rows.push(Row::File(path.clone(), hits.len()));
                let hits = hits.into_iter();
                self.rows
                    .extend(hits.map(|hit| Row::Hit(path.clone(), hit)));
            }
            Progress::Finished { truncated, large } => {
                self.truncated = truncated;
                self.large = large;
                self.task = None;
                self.previewing &= self.hits > 0;
            }
        }
    }

    pub fn status(&self, cx: &gpui::App) -> String {
        if self.busy {
            return "Sostituisco…".into();
        }
        if self.input.read(cx).text().is_empty() {
            return "Scrivi cosa cercare nel progetto".into();
        }
        let files = match self.files {
            1 => "1 file".into(),
            count => format!("{count} file"),
        };
        let found = match self.hits {
            1 => "1 risultato".into(),
            count => format!("{count} risultati"),
        };
        let mut status = match (&self.task, self.truncated) {
            (Some(_), _) => format!("Cerco… {found}"),
            (None, true) => format!(
                "Mostro i primi {MAX_RESULTS} risultati, in {files}: ce ne sono altri. \
                 Restringi la ricerca"
            ),
            (None, false) if self.hits == 0 => "Nessun risultato".into(),
            (None, false) => format!("{found} in {files}"),
        };
        if self.large > 0 {
            status += &format!(" · {}", skipped(self.large));
        }
        status
    }

    #[cfg(test)]
    pub fn lines(&self) -> Vec<String> {
        let line = |row: &Row| match row {
            Row::File(path, count) => format!("{} {count}", self.relative(path)),
            Row::Hit(_, hit) => format!("{}: {}", hit.line, hit.preview),
        };
        self.rows.iter().map(line).collect()
    }

    fn relative(&self, path: &Path) -> String {
        let path = path.strip_prefix(&self.root).unwrap_or(path);
        path.display().to_string()
    }

    /// Dal campo di testo le frecce scorrono i risultati, saltando i nomi dei file.
    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let is_hit = |row: usize| matches!(self.rows.get(row), Some(Row::Hit(..)));
        let next = match (self.selected, down) {
            (None, _) => (0..self.rows.len()).find(|row| is_hit(*row)),
            (Some(at), true) => (at + 1..self.rows.len()).find(|row| is_hit(*row)),
            (Some(at), false) => (0..at).rev().find(|row| is_hit(*row)),
        };
        if let Some(row) = next {
            self.select(row, cx);
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
    }

    fn select(&mut self, row: usize, cx: &mut Context<Self>) {
        match self.rows.get(row) {
            Some(Row::Hit(path, hit)) => {
                cx.emit(SearchPanelEvent::Preview(path.clone(), hit.clone()));
                self.selected = Some(row);
                cx.notify();
            }
            // Dal nome del file si va alla sua prima occorrenza.
            Some(Row::File(..)) => self.select(row + 1, cx),
            None => {}
        }
    }

    fn show_preview(
        &mut self,
        path: &Path,
        text: &str,
        hit: &Hit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matches = (self.rows.iter())
            .filter_map(|row| match row {
                Row::Hit(file, hit) if file == path => Some(hit),
                _ => None,
            })
            // Il file può essere cambiato dopo la ricerca.
            .filter(|hit| text.get(hit.range.clone()) == Some(&hit.text))
            .map(|hit| hit.range.clone())
            .collect();
        self.previewing = true;
        self.preview.update(cx, |preview, cx| {
            let same = preview.document.path() == Some(path) && preview.document.text() == text;
            if !same {
                preview.set_document(Document::preview(path, text), window, cx);
            }
            let range = locate(&preview.document, hit);
            let line = preview.document.line_of(range.start);
            preview.matches = matches;
            preview.scroll_top = line.saturating_sub(CONTEXT_ROWS) as f64;
            preview.scroll_left = px(0.);
            preview.select(range, window, cx);
        });
        cx.notify();
    }

    #[cfg(test)]
    pub fn previewed(&self, cx: &App) -> Option<(PathBuf, String)> {
        let document = &self.preview.read(cx).document;
        let path = document.path().filter(|_| self.previewing)?;
        Some((path.to_owned(), document.selected_text()))
    }

    pub fn focus(
        &mut self,
        replacing: bool,
        selected: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.notice = None;
        self.input.update(cx, |input, cx| {
            input.replacing = replacing;
            input.focus(selected, window, cx);
        });
        cx.notify();
    }

    fn activate(&mut self, row: usize, cx: &mut Context<Self>) {
        match self.rows.get(row) {
            Some(Row::Hit(path, hit)) => {
                cx.emit(SearchPanelEvent::Open(path.clone(), hit.clone()));
                self.selected = Some(row);
            }
            // Dal nome del file si va alla sua prima occorrenza.
            Some(Row::File(..)) => self.activate(row + 1, cx),
            None => {}
        }
        cx.notify();
    }

    /// Invio apre il risultato scelto; senza una scelta cerca subito.
    fn enter(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        match self.selected {
            Some(row) => self.activate(row, cx),
            None => cx.emit(SearchPanelEvent::Search),
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            cx.emit(SearchPanelEvent::Leave);
        }
    }

    fn next_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.input
            .update(cx, |input, cx| input.next_field(window, cx));
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement + use<>> {
        let colors = theme::colors(cx);
        let replacing = self.input.read(cx).replacing && !self.busy;
        let highlight = HighlightStyle {
            background_color: Some(colors.search_match.into()),
            ..HighlightStyle::default()
        };
        range
            .map(|index| {
                let replace = icon_button(
                    ("replace-row", index),
                    icons::RERUN,
                    colors.muted,
                    20.,
                    colors,
                )
                .debug_selector(move || format!("replace-row-{index}"));
                let row = div()
                    .id(index)
                    .debug_selector(move || format!("found-{index}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(24.))
                    .w_full()
                    .pr_3()
                    .cursor_pointer()
                    .when(self.selected == Some(index), |row| row.bg(colors.selection))
                    .hover(move |row| row.bg(colors.hover))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        match event.click_count() {
                            1 => this.select(index, cx),
                            _ => this.activate(index, cx),
                        }
                    }));
                let content = match &self.rows[index] {
                    Row::File(path, count) => {
                        let (source, tint) = icons::file_icon(path, colors);
                        row.pl_3()
                            .child(icon(source, 16., tint))
                            .child(div().min_w_0().truncate().child(self.relative(path)))
                            .child(
                                div()
                                    .flex_1()
                                    .text_color(colors.muted)
                                    .child(count.to_string()),
                            )
                    }
                    Row::Hit(_, hit) => {
                        let shown = StyledText::new(hit.preview.clone())
                            .with_highlights([(hit.highlight.clone(), highlight)]);
                        row.pl(px(28.))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(44.))
                                    .text_right()
                                    .text_color(colors.muted)
                                    .child(hit.line.to_string()),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(shown))
                    }
                };
                content.when(replacing, |row| {
                    let name = match &self.rows[index] {
                        Row::File(..) => "Sostituisci in tutto il file",
                        Row::Hit(..) => "Sostituisci questa",
                    };
                    row.child(replace.tooltip(hint(name.into())).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            match this.rows.get(index) {
                                Some(Row::File(path, _)) => {
                                    cx.emit(SearchPanelEvent::Replace(Some(path.clone())))
                                }
                                Some(Row::Hit(path, hit)) => {
                                    cx.emit(SearchPanelEvent::ReplaceOne(path.clone(), hit.clone()))
                                }
                                None => {}
                            }
                        },
                    )))
                })
            })
            .collect()
    }
}

impl Render for SearchPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let framed = frame::needs_frame(window);
        let colors = theme::colors(cx);
        let status = match &self.error {
            Some(error) => div().text_color(colors.error).child(error.clone()),
            None => div().text_color(colors.muted).child(self.status(cx)),
        };
        let can_replace = self.input.read(cx).replacing && !self.busy && self.hits > 0;
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.panel)
            .text_color(colors.text)
            .text_size(px(cx.global::<Settings>().preferences().ui_font_size))
            .on_action(cx.listener(|this, _: &SearchInProject, window, cx| {
                this.focus(false, None, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ReplaceInProject, window, cx| {
                this.focus(true, None, window, cx)
            }))
            .on_action(cx.listener(|_, _: &Quit, _, cx| cx.emit(SearchPanelEvent::Quit)))
            .on_key_down(cx.listener(Self::key_down))
            .capture_action(cx.listener(Self::enter))
            .capture_action(cx.listener(|this, _: &Indent, window, cx| this.next_field(window, cx)))
            .capture_action(
                cx.listener(|this, _: &Outdent, window, cx| this.next_field(window, cx)),
            )
            .capture_action(cx.listener(|this, action: &Move, _, cx| {
                if let (Movement::Lines(rows), false) = (action.movement, action.extend) {
                    cx.stop_propagation();
                    this.step(rows > 0, cx);
                }
            }))
            .when(framed, |root| root.child(title_bar(window, colors, cx)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .px_2()
                    .pt_2()
                    .pb_1()
                    .child(self.input.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .min_h(ROW)
                    .px_3()
                    .child(
                        status
                            .debug_selector(|| "search-status".into())
                            .flex_1()
                            .min_w_0(),
                    ),
            )
            .child(
                uniform_list(
                    "found",
                    self.rows.len(),
                    cx.processor(|this, range, _, cx| this.rows(range, cx)),
                )
                .track_scroll(&self.scroll)
                .flex_1()
                .min_h_0(),
            )
            .when(self.previewing, |root| root.child(self.preview(cx)))
            .child(self.footer(can_replace, cx))
            .when(framed, |root| root.children(frame::resize_handles(window)))
    }
}

/// Dove il sistema non mette la sua.
fn title_bar(
    window: &Window,
    colors: theme::Colors,
    cx: &mut Context<SearchPanel>,
) -> impl IntoElement + use<> {
    let panel = cx.weak_entity();
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(38.))
        .pl_3()
        .pr_2()
        .border_b_1()
        .border_color(colors.border)
        .font_weight(FontWeight::SEMIBOLD)
        .child(TITLE)
        .child(frame::drag_area())
        .child(frame::controls(window, colors, move |_, cx| {
            panel
                .update(cx, |_, cx| cx.emit(SearchPanelEvent::Leave))
                .ok();
        }))
}

impl SearchPanel {
    /// Il file del risultato scelto, da leggere senza aprirlo.
    fn preview(&self, cx: &App) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        let path = self.preview.read(cx).document.path().unwrap_or(&self.root);
        let (source, tint) = icons::file_icon(path, colors);
        div()
            .debug_selector(|| "search-preview".into())
            .flex()
            .flex_col()
            .flex_none()
            .h(relative(0.45))
            .border_t_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h(ROW)
                    .px_3()
                    .child(icon(source, 16., tint))
                    .child(div().min_w_0().truncate().child(self.relative(path))),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(colors.background)
                    .child(self.preview.clone()),
            )
    }

    fn footer(&self, can_replace: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        let (text, color) = match &self.notice {
            Some((text, true)) => (text.clone(), colors.error),
            Some((text, false)) => (text.clone(), colors.text),
            None => ("↑↓ scegli · Invio apri · Esc chiudi".into(), colors.muted),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(color)
                    .child(text),
            )
            .when(can_replace, |line| {
                line.child(
                    button("search-replace-all", "Sostituisci tutto…", colors)
                        .debug_selector(|| "search-replace-all".into())
                        .flex_none()
                        .on_click(
                            cx.listener(|_, _, _, cx| cx.emit(SearchPanelEvent::Replace(None))),
                        ),
                )
            })
            .when_some(self.selected, |line, row| {
                line.child(
                    primary_button("search-open", "Apri", colors)
                        .debug_selector(|| "search-open".into())
                        .flex_none()
                        .on_click(cx.listener(move |this, _, _, cx| this.activate(row, cx))),
                )
            })
    }
}

/// Dov'è ora l'occorrenza. Se il file è cambiato va bene lo stesso testo più vicino, o la
/// stessa riga.
fn locate(document: &Document, hit: &Hit) -> Range<usize> {
    let text = document.text();
    if text.get(hit.range.clone()) == Some(&hit.text) {
        return hit.range.clone();
    }
    let same = text.match_indices(&hit.text);
    let nearest = same.min_by_key(|(at, _)| at.abs_diff(hit.range.start));
    let line = document.line_start((hit.line - 1).min(document.line_count() - 1));
    nearest.map_or(line..line, |(at, found)| at..at + found.len())
}

fn skipped(large: usize) -> String {
    format!("{large} file oltre {} MB saltati", MAX_FILE / 1024 / 1024)
}

/// Un testo per riga, senza far crescere troppo la finestra di dialogo.
pub fn distinct_texts(texts: &BTreeSet<String>) -> String {
    let mut lines: Vec<_> = (texts.iter().take(MAX_LISTED))
        .map(|text| format!("«{text}»"))
        .collect();
    if texts.len() > MAX_LISTED {
        lines.push(format!("e altri {}", texts.len() - MAX_LISTED));
    }
    lines.join("\n")
}

impl Workspace {
    pub fn search_in_project(
        &mut self,
        _: &SearchInProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_search(false, window, cx);
    }

    pub fn replace_in_project(
        &mut self,
        _: &ReplaceInProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_search(true, window, cx);
    }

    fn open_search(&mut self, replacing: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.opening_search.is_some() {
            return;
        }
        let selected = self.text_to_find(cx);
        self.close_overlays(window, cx);
        let search = self.search.clone();
        let shown = self.in_search_window(cx, |window, cx| {
            window.activate_window();
            search.update(cx, |search, cx| {
                search.focus(replacing, selected.as_deref(), window, cx)
            });
        });
        if shown.is_some() {
            // I file possono essere cambiati dall'ultima volta.
            self.run_search(cx);
            return;
        }
        let mut bounds = Bounds::centered(None, size(px(900.), px(680.)), cx);
        bounds.origin = window.bounds().center() - bounds.size.center();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(480.), px(360.))),
            window_decorations: Some(WindowDecorations::Server),
            titlebar: Some(TitlebarOptions {
                title: Some(TITLE.into()),
                ..TitlebarOptions::default()
            }),
            // Resta sopra l'editor, come in IntelliJ.
            kind: WindowKind::Floating,
            app_id: Some("fucina".into()),
            ..WindowOptions::default()
        };
        let opening = cx.open_window(options, move |window, cx| {
            window.set_window_title(TITLE);
            search.update(cx, |search, cx| {
                search.focus(replacing, selected.as_deref(), window, cx)
            });
            search
        });
        self.opening_search = Some(cx.spawn(async move |this, cx| {
            let opened = opening.await;
            this.update(cx, |this, cx| {
                this.opening_search = None;
                match opened {
                    Ok(handle) => {
                        this.search_window = Some(handle.into());
                        this.run_search(cx);
                    }
                    Err(error) => {
                        let text = format!("Impossibile aprire la finestra di ricerca: {error:#}");
                        this.show(text, true, cx);
                    }
                }
            })
            .ok();
        }));
    }

    /// `None` se la finestra non è aperta.
    fn in_search_window<R>(
        &self,
        cx: &mut App,
        act: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> Option<R> {
        let handle = self.search_window?;
        handle.update(cx, |_, window, cx| act(window, cx)).ok()
    }

    pub fn remove_search_window(&mut self, cx: &mut App) {
        self.in_search_window(cx, |window, _| window.remove_window());
        self.search_window = None;
    }

    /// Torna all'editor.
    fn leave_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remove_search_window(cx);
        self.close_overlays(window, cx);
        window.activate_window();
    }

    fn preview_hit(&mut self, path: &Path, hit: &Hit, cx: &mut Context<Self>) {
        let real = project_search::real_path(path);
        // Come nella ricerca, per i file aperti e non salvati vale il testo dell'editor.
        let unsaved = self.all_editors().into_iter().find_map(|editor| {
            let document = &editor.read(cx).document;
            let open = document.path().filter(|_| document.is_modified())?;
            (project_search::real_path(open) == real).then(|| document.text())
        });
        let text = unsaved.or_else(|| read_file(path).ok().flatten());
        let search = self.search.clone();
        self.in_search_window(cx, |window, cx| {
            search.update(cx, |search, cx| match text {
                Some(text) => search.show_preview(path, &text, hit, window, cx),
                None => {
                    search.previewing = false;
                    cx.notify();
                }
            })
        });
    }

    /// Un esito, nella barra di stato e nella finestra che la copre.
    fn search_notice(
        &mut self,
        text: impl Into<SharedString>,
        is_error: bool,
        cx: &mut Context<Self>,
    ) {
        let text = text.into();
        self.show(text.clone(), is_error, cx);
        self.search.update(cx, |search, cx| {
            search.notice = Some((text, is_error));
            cx.notify();
        });
    }

    fn scope(&self, only: Option<PathBuf>, cx: &gpui::App) -> Result<Scope, String> {
        let root = self.project(cx).ok_or("Apri prima un progetto")?;
        let unsaved = self.all_editors().into_iter().filter_map(|editor| {
            let document = &editor.read(cx).document;
            let path = document.path().filter(|_| document.is_modified())?;
            Some((project_search::real_path(path), document.text()))
        });
        Ok(Scope {
            root,
            only,
            unsaved: unsaved.collect(),
        })
    }

    pub fn run_search(&mut self, cx: &mut Context<Self>) {
        let scope = self.scope(None, cx);
        self.search.update(cx, |search, cx| search.run(scope, cx));
    }

    pub fn search_event(
        &mut self,
        _: &Entity<SearchPanel>,
        event: &SearchPanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SearchPanelEvent::Search => self.run_search(cx),
            SearchPanelEvent::Open(path, hit) => self.open_hit(path, hit, window, cx),
            SearchPanelEvent::ReplaceOne(path, hit) => {
                let target = Target::One {
                    range: hit.range.clone(),
                    text: hit.text.clone(),
                };
                match self.replacement(cx) {
                    Ok((query, replacement)) => {
                        let files = vec![(path.clone(), target)];
                        self.replace_files(files, query, replacement, window, cx)
                    }
                    Err(error) => self.search_failed(error, cx),
                }
            }
            SearchPanelEvent::Replace(only) => self.ask_replace(only.clone(), window, cx),
            SearchPanelEvent::Preview(path, hit) => self.preview_hit(path, hit, cx),
            SearchPanelEvent::Leave => self.leave_search(window, cx),
            SearchPanelEvent::Quit => {
                // Coprirebbe le domande sulle modifiche, che compaiono sull'editor.
                self.leave_search(window, cx);
                window.dispatch_action(Box::new(Quit), cx);
            }
        }
    }

    fn search_failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| {
            search.error = Some(error);
            cx.notify();
        });
    }

    fn open_hit(&mut self, path: &Path, hit: &Hit, window: &mut Window, cx: &mut Context<Self>) {
        self.open_path(path, false, window, cx);
        // Se il file non si apre, resta la scheda di prima.
        let opened = self.tab_with_path(path, cx);
        let editor = self.editor().clone();
        if opened.is_none_or(|index| self.all_editors()[index] != editor) {
            self.search_failed(format!("Impossibile aprire {}", path.display()), cx);
            return;
        }
        self.leave_search(window, cx);
        editor.update(cx, |editor, cx| {
            let range = locate(&editor.document, hit);
            editor.select(range, window, cx);
        });
    }

    fn replacement(&self, cx: &gpui::App) -> Result<(Query, Replacement), String> {
        let input = self.search.read(cx).input.read(cx);
        let query = input.query()?.ok_or("non c'è nulla da cercare")?;
        let replacement = query.replacement(&input.replacement(cx))?;
        Ok((query, replacement))
    }

    /// Conta cosa cambierebbe davvero, anche oltre i risultati mostrati, e chiede conferma.
    /// Per un file solo la chiede se la ricerca è approssimata.
    fn ask_replace(&mut self, only: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let ready = self.replacement(cx);
        let ready = ready.and_then(|ready| Ok((ready, self.scope(only.clone(), cx)?)));
        let ((query, replacement), scope) = match ready {
            Ok(ready) => ready,
            Err(error) => return self.search_failed(error, cx),
        };
        if self.prompting || self.search.read(cx).busy {
            return;
        }
        self.prompting = true;
        self.search_notice("Conto le occorrenze da sostituire…", false, cx);
        let fuzzy = self.search.read(cx).input.read(cx).options.fuzzy;
        cx.spawn_in(window, async move |this, cx| {
            let planning = cx.background_executor().spawn({
                let (query, replacement) = (query.clone(), replacement.clone());
                async move { project_search::plan(&query, &replacement, scope, &|| false) }
            });
            let plan = planning.await;
            let answer = this.update_in(cx, |this, window, cx| {
                if plan.count == 0 {
                    this.search_notice("Nulla da sostituire", false, cx);
                    return None;
                }
                this.search.update(cx, |search, _| search.notice = None);
                if only.is_some() && !fuzzy {
                    return Some(None);
                }
                let detail = this.replace_warning(&plan, fuzzy, cx);
                let title = format!(
                    "Sostituire {} in {} file?",
                    occurrences(plan.count),
                    plan.files.len()
                );
                let buttons = [
                    PromptButton::new("Sostituisci"),
                    PromptButton::Cancel("Annulla".into()),
                ];
                let level = PromptLevel::Warning;
                let ask = |window: &mut Window, cx: &mut App| {
                    window.prompt(level, &title, Some(&detail), &buttons, cx)
                };
                // Nella finestra dell'editor resterebbe coperta.
                let asked = this.in_search_window(cx, ask);
                Some(Some(asked.unwrap_or_else(|| ask(window, cx))))
            });
            let confirmed = match answer {
                Ok(Some(Some(answer))) => matches!(answer.await, Ok(0)),
                Ok(Some(None)) => true,
                _ => false,
            };
            this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                if confirmed {
                    this.replace_files(plan.files, query, replacement, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn replace_warning(&self, plan: &Plan, fuzzy: bool, cx: &gpui::App) -> String {
        let mut detail = Vec::new();
        if fuzzy {
            let texts = distinct_texts(&plan.texts);
            detail.push(format!("Testi diversi che verrebbero cambiati:\n{texts}"));
        }
        if plan.count > MAX_RESULTS {
            detail.push(format!(
                "La finestra mostra solo i primi {MAX_RESULTS} risultati, ma verranno sostituiti \
                 tutti."
            ));
        }
        if plan.large > 0 {
            detail.push(format!("{}.", skipped(plan.large)));
        }
        detail.push(match cx.global::<Settings>().preferences().local_history {
            true => "La versione attuale di ogni file resta nella cronologia locale.".into(),
            false => "La cronologia locale è spenta: nei file che non sono aperti non si potrà \
                      tornare indietro."
                .to_owned(),
        });
        detail.join("\n\n")
    }

    /// I file aperti cambiano nell'editor, dove la modifica si può annullare; gli altri sul
    /// disco, in background.
    fn replace_files(
        &mut self,
        files: Vec<(PathBuf, Target)>,
        query: Query,
        replacement: Replacement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.search.read(cx).busy {
            return;
        }
        let open: HashMap<_, _> = (self.all_editors().into_iter())
            .filter_map(|editor| {
                let path = editor.read(cx).document.path()?;
                Some((project_search::real_path(path), editor))
            })
            .collect();
        let history =
            (cx.global::<Settings>().preferences().local_history).then(|| self.history.clone());
        let mut outcome = Outcome::default();
        let mut closed = Vec::new();
        for (path, target) in files {
            let Some(editor) = open.get(&project_search::real_path(&path)) else {
                closed.push((path, target));
                continue;
            };
            let result = editor.update(cx, |editor, cx| {
                let text = editor.document.text();
                let edits = target.edits(&query, &replacement, &text)?;
                let count = edits.len();
                if let Some(history) = &history {
                    let path = editor.document.path().unwrap_or(&path);
                    (history.record(path, &text, LABEL))
                        .map_err(|error| format!("cronologia locale: {error}"))?;
                }
                (editor.document.apply_edits(edits)).map_err(|error| error.to_string())?;
                editor.changed(window, cx);
                Ok(count)
            });
            outcome.add(&path, result);
        }
        self.search.update(cx, |search, cx| {
            search.busy = true;
            cx.notify();
        });
        let writing = cx.background_executor().spawn(async move {
            for (path, target) in closed {
                let history = history.as_ref();
                let result =
                    project_search::replace_on_disk(&path, &target, &query, &replacement, history);
                outcome.add(&path, result);
            }
            outcome
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = writing.await;
            this.update_in(cx, |this, window, cx| {
                this.search.update(cx, |search, _| search.busy = false);
                this.refresh_all(window, cx);
                this.report_replaced(&outcome, cx);
                this.run_search(cx);
            })
            .ok();
        })
        .detach();
    }

    fn report_replaced(&mut self, outcome: &Outcome, cx: &mut Context<Self>) {
        const SHOWN: usize = 5;
        let root = self.project(cx).unwrap_or_default();
        let mut parts = vec![format!(
            "{} in {} file",
            changed(outcome.count),
            outcome.files
        )];
        let problems = outcome.problems.iter().take(SHOWN);
        parts.extend(problems.map(|(path, error)| {
            let path = path.strip_prefix(&root).unwrap_or(path);
            format!("{}: {error}", path.display())
        }));
        if outcome.problems.len() > SHOWN {
            let more = outcome.problems.len() - SHOWN;
            parts.push(format!("e altri {more} file non cambiati"));
        }
        let text = SharedString::from(parts.join(" · "));
        self.search_notice(text, !outcome.problems.is_empty(), cx);
    }
}
