//! Pannello Cerca: i risultati in tutto il progetto, raggruppati per file.

use std::{
    collections::{BTreeSet, HashMap},
    ops::Range,
    path::{Path, PathBuf},
    time::Duration,
};

use developme_core::{Movement, Query, Replacement};
use gpui::{
    Context, Entity, EventEmitter, HighlightStyle, KeyDownEvent, PromptButton, PromptLevel,
    ScrollStrategy, SharedString, StyledText, Subscription, Task, UniformListScrollHandle, Window,
    div, prelude::*, px, uniform_list,
};

use crate::{
    commands::{Indent, Move, Newline, Outdent, ReplaceInProject, SearchInProject},
    docks::{SEARCH, hint},
    find_bar::{changed, occurrences},
    icons::{self, icon},
    local_history::MAX_FILE,
    project_search::{self, Hit, LABEL, MAX_RESULTS, Outcome, Plan, Progress, Scope, Target},
    search_input::{ROW, SearchChanged, SearchInput},
    settings::Settings,
    theme,
    widgets::{button, icon_button},
    workspace::Workspace,
};

/// Dopo l'ultimo tasto, prima di leggere tutto il progetto.
const PAUSE: Duration = Duration::from_millis(250);
/// Testi diversi elencati prima di una sostituzione approssimata.
const MAX_LISTED: usize = 30;

pub enum SearchPanelEvent {
    /// Chi conosce il progetto e i file aperti chiami [`SearchPanel::run`].
    Search,
    Open(PathBuf, Hit),
    ReplaceOne(PathBuf, Hit),
    /// In un file o, con `None`, in tutto il progetto.
    Replace(Option<PathBuf>),
    Leave,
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
            Ok((None, _)) => return,
            Err(error) => {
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
            self.selected = Some(row);
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
            cx.notify();
        }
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
                    .on_click(cx.listener(move |this, _, _, cx| this.activate(index, cx)));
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let status = match &self.error {
            Some(error) => div().text_color(colors.error).child(error.clone()),
            None => div().text_color(colors.muted).child(self.status(cx)),
        };
        let can_replace = self.input.read(cx).replacing && !self.busy && self.hits > 0;
        div()
            .size_full()
            .flex()
            .flex_col()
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
            .child(
                div()
                    .flex()
                    .flex_none()
                    .px_2()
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
                    )
                    .when(can_replace, |line| {
                        line.child(
                            button("search-replace-all", "Sostituisci tutto…", colors)
                                .debug_selector(|| "search-replace-all".into())
                                .flex_none()
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(SearchPanelEvent::Replace(None))
                                })),
                        )
                    }),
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
    }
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
        let selected = self.text_to_find(cx);
        self.open_tool(SEARCH, window, cx);
        let input = self.search.read(cx).input.clone();
        input.update(cx, |input, cx| {
            input.replacing = replacing;
            input.focus(selected.as_deref(), window, cx);
        });
        // I file possono essere cambiati dall'ultima volta.
        self.run_search(cx);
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
            SearchPanelEvent::Leave => self.close_overlays(window, cx),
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
            return;
        }
        editor.update(cx, |editor, cx| {
            let text = editor.document.text();
            let range = match text.get(hit.range.clone()) == Some(&hit.text) {
                true => hit.range.clone(),
                // Il file è cambiato: va bene lo stesso testo più vicino, o la stessa riga.
                false => {
                    let same = text.match_indices(&hit.text);
                    let nearest = same.min_by_key(|(at, _)| at.abs_diff(hit.range.start));
                    let line = (hit.line - 1).min(editor.document.line_count() - 1);
                    let line = editor.document.line_start(line);
                    nearest.map_or(line..line, |(at, found)| at..at + found.len())
                }
            };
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
        self.show("Conto le occorrenze da sostituire…", false, cx);
        let fuzzy = self.search.read(cx).input.read(cx).options.fuzzy;
        cx.spawn_in(window, async move |this, cx| {
            let planning = cx.background_executor().spawn({
                let (query, replacement) = (query.clone(), replacement.clone());
                async move { project_search::plan(&query, &replacement, scope, &|| false) }
            });
            let plan = planning.await;
            let answer = this.update_in(cx, |this, window, cx| {
                if plan.count == 0 {
                    this.show("Nulla da sostituire", false, cx);
                    return None;
                }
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
                Some(Some(window.prompt(
                    level,
                    &title,
                    Some(&detail),
                    &buttons,
                    cx,
                )))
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
                "Il pannello mostra solo i primi {MAX_RESULTS} risultati, ma verranno sostituiti \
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
        self.show(text, !outcome.problems.is_empty(), cx);
    }
}
