//! Confronto affiancato tra una versione precedente e il file attuale. Con la
//! cronologia locale ha anche l'elenco delle versioni.

use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
};

use developme_core::{DisplayLine, Document, Token};
use gpui::{
    AnyElement, App, Context, Div, EventEmitter, FocusHandle, Focusable, FontWeight,
    HighlightStyle, KeyDownEvent, Pixels, Rgba, ScrollEvent, ScrollStrategy, SharedString,
    StyledText, UniformListScrollHandle, Window, combine_highlights, div, prelude::*, px,
    uniform_list,
};

use crate::{
    diff::{Diff, changed_words},
    docks::hint,
    icons,
    local_history::{LocalHistory, Version, age, date},
    settings::Settings,
    theme::{self, Colors},
    widgets::{button, icon_button, popup, primary_button},
};

/// Larghezza delle colonne con le frecce, tra un testo e l'altro.
pub const GUTTER: Pixels = px(26.);

pub fn faded(color: Rgba, alpha: f32) -> Rgba {
    Rgba { a: alpha, ..color }
}

/// Ciò che le celle di una vista hanno in comune.
#[derive(Clone)]
pub struct Look {
    pub colors: Colors,
    pub line_height: Pixels,
    pub scroll_left: Pixels,
    font: SharedString,
    font_size: Pixels,
    tab_width: usize,
    numbers: Pixels,
}

impl Look {
    pub fn new(documents: &[&Document], scroll_left: Pixels, cx: &App) -> Self {
        let settings = cx.global::<Settings>();
        let preferences = settings.preferences();
        let lines = documents.iter().map(|document| document.line_count()).max();
        let digits = lines.unwrap_or(1).to_string().len().max(3);
        let font_size = px(preferences.editor_font_size);
        Self {
            colors: theme::colors(cx),
            line_height: preferences.editor_line_height(),
            scroll_left,
            font: settings.editor_font().to_owned().into(),
            font_size,
            tab_width: preferences.tab_width,
            numbers: font_size * 0.62 * digits as f32 + px(14.),
        }
    }

    pub fn row(&self) -> Div {
        div()
            .flex()
            .w_full()
            .h(self.line_height)
            .font_family(self.font.clone())
            .text_size(self.font_size)
            .line_height(self.line_height)
    }

    /// Una riga di un documento, o lo spazio vuoto di fronte a una che non c'è.
    pub fn cell(
        &self,
        document: &Document,
        line: Option<usize>,
        tokens: &HashMap<usize, Vec<Token>>,
        marks: &[Range<usize>],
        tint: Option<Rgba>,
    ) -> Div {
        let colors = self.colors;
        let cell = div().relative().flex().flex_1().min_w_0().h_full();
        let Some(line) = line else {
            return cell.bg(faded(colors.text, 0.04));
        };
        let shown = DisplayLine::new(&document.line_text(line), self.tab_width);
        let place = |range: &Range<usize>| {
            shown.to_display(range.start)..shown.to_display(range.end).min(shown.text.len())
        };
        let syntax = tokens.get(&line).into_iter().flatten().map(|token| {
            let style = HighlightStyle {
                color: Some(colors.token(token.kind).into()),
                ..HighlightStyle::default()
            };
            (place(&token.range), style)
        });
        let marks = marks.iter().map(|range| {
            let style = HighlightStyle {
                background_color: Some(faded(tint.unwrap_or(colors.modified), 0.45).into()),
                ..HighlightStyle::default()
            };
            (place(range), style)
        });
        let highlights: Vec<_> = combine_highlights(syntax, marks).collect();
        cell.when_some(tint, |cell, tint| cell.bg(faded(tint, 0.16)))
            .child(
                div()
                    .flex_none()
                    .w(self.numbers)
                    .pr_2()
                    .text_right()
                    .text_color(colors.muted)
                    .child((line + 1).to_string()),
            )
            .child(
                div().flex_1().min_w_0().overflow_hidden().child(
                    div()
                        .relative()
                        .left(-self.scroll_left)
                        .whitespace_nowrap()
                        .child(StyledText::new(shown.text.clone()).with_highlights(highlights)),
                ),
            )
    }

    /// Quanto si può scorrere in orizzontale, a stima.
    pub fn widest(&self, documents: &[&Document]) -> Pixels {
        let longest = documents
            .iter()
            .flat_map(|document| {
                let text = document.text();
                let lengths = text.split('\n').map(|line| line.chars().count());
                lengths.max()
            })
            .max();
        self.font_size * 0.62 * longest.unwrap_or(0) as f32
    }

    /// La nuova posizione orizzontale: la rotella con Maiusc, o il touchpad.
    pub fn scrolled(&self, event: &ScrollEvent, widest: Pixels) -> Pixels {
        let delta = event.delta.pixel_delta(self.line_height);
        let delta = match event.modifiers.shift && delta.x == px(0.) {
            true => delta.y,
            false => delta.x,
        };
        (self.scroll_left - delta).max(px(0.)).min(widest)
    }
}

/// I colori della sintassi delle righe visibili di un lato.
pub fn tokens(
    document: &Document,
    lines: impl Iterator<Item = Option<usize>>,
) -> HashMap<usize, Vec<Token>> {
    let mut visible: Option<Range<usize>> = None;
    for line in lines.flatten() {
        visible = Some(match visible {
            Some(range) => range.start.min(line)..range.end.max(line + 1),
            None => line..line + 1,
        });
    }
    let visible = visible.unwrap_or(0..0);
    let found = document.highlight(visible.clone());
    visible.zip(found).collect()
}

/// La finestra che contiene una vista, sopra al resto.
pub fn overlay(colors: Colors) -> (Div, Div) {
    let backdrop = div()
        .absolute()
        .inset_0()
        .occlude()
        .p_6()
        .bg(gpui::black().opacity(0.35));
    (backdrop, popup(colors).flex().flex_col().size_full())
}

/// Frecce per passare da una differenza all'altra.
pub fn arrows<V: 'static>(
    colors: Colors,
    cx: &mut Context<V>,
    step: impl Fn(&mut V, bool, &mut Context<V>) + Copy + 'static,
) -> Div {
    let arrow = |id: &'static str, source, title: &str, forward| {
        icon_button(id, source, colors.text, 26., colors)
            .debug_selector(|| id.into())
            .tooltip(hint(title.into()))
            .on_click(cx.listener(move |this, _, _, cx| step(this, forward, cx)))
    };
    let previous = arrow("previous", icons::UP, "Precedente (shift+F7)", false);
    let next = arrow("next", icons::DOWN, "Successiva (F7)", true);
    div().flex().child(previous).child(next)
}

/// La posizione dopo `current`, tornando all'inizio dopo l'ultima.
pub fn cycled(current: usize, count: usize, forward: bool) -> usize {
    let step = if forward { 1 } else { count.max(1) - 1 };
    (current + step) % count.max(1)
}

pub enum CompareEvent {
    Closed,
    /// Il file deve diventare così.
    Replace(String),
    /// Apri la versione precedente in una scheda.
    OpenOld,
}

pub struct CompareView {
    focus: FocusHandle,
    path: PathBuf,
    /// Assente nel confronto con git.
    history: Option<LocalHistory>,
    versions: Vec<Version>,
    selected: u64,
    pub old_title: SharedString,
    pub old: String,
    pub new: String,
    documents: [Document; 2],
    diff: Diff,
    current: usize,
    scroll: UniformListScrollHandle,
    scroll_left: Pixels,
    widest: Pixels,
    pub message: Option<SharedString>,
}

impl EventEmitter<CompareEvent> for CompareView {}

impl CompareView {
    pub fn new(
        path: &Path,
        old_title: &str,
        old: String,
        new: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            focus: cx.focus_handle(),
            path: path.to_owned(),
            history: None,
            versions: Vec::new(),
            selected: 0,
            old_title: old_title.to_owned().into(),
            old,
            new,
            documents: Default::default(),
            diff: Diff::default(),
            current: 0,
            scroll: UniformListScrollHandle::new(),
            scroll_left: px(0.),
            widest: px(0.),
            message: None,
        };
        this.compute(cx);
        this
    }

    /// Parte dalla versione più recente diversa dal file attuale.
    pub fn of_history(
        path: &Path,
        history: LocalHistory,
        new: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(path, "", new.clone(), new, cx);
        this.versions = history.versions(path);
        this.history = Some(history);
        let differs = |version: &&Version| {
            let text = this.history.as_ref().map(|all| all.read(path, version.id));
            !matches!(text, Some(Ok(text)) if text == this.new)
        };
        let first = this.versions.iter().find(differs);
        if let Some(first) = first.or(this.versions.first()) {
            this.select(first.id, cx);
        }
        this
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn compute(&mut self, cx: &mut Context<Self>) {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        self.documents = [&self.old, &self.new].map(|text| Document::with_title(&name, text));
        self.diff = Diff::new(&self.old, &self.new);
        self.current = self.current.min(self.diff.hunks.len().saturating_sub(1));
        let documents = self.documents.each_ref();
        self.widest = Look::new(&documents, px(0.), cx).widest(&documents);
        cx.notify();
    }

    /// Il file è cambiato: la versione scelta resta la stessa.
    pub fn set_new(&mut self, text: String, cx: &mut Context<Self>) {
        self.new = text;
        if let Some(history) = &self.history {
            self.versions = history.versions(&self.path);
        }
        self.compute(cx);
    }

    fn select(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(history) = &self.history else {
            return;
        };
        match history.read(&self.path, id) {
            Ok(text) => {
                self.selected = id;
                self.old_title = date(id).into();
                self.old = text;
                self.message = None;
                self.current = 0;
                self.compute(cx);
                self.reveal(cx);
            }
            Err(error) => {
                self.message = Some(format!("Versione illeggibile: {error}").into());
                cx.notify();
            }
        }
    }

    fn reveal(&mut self, cx: &mut Context<Self>) {
        let row = |row: &crate::diff::Row| row.hunk == Some(self.current);
        let first = self.diff.rows.iter().position(row).unwrap_or(0);
        self.scroll
            .scroll_to_item_strict(first, ScrollStrategy::Center);
        cx.notify();
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.current = cycled(self.current, self.diff.hunks.len(), forward);
        self.reveal(cx);
    }

    fn step_version(&mut self, forward: bool, cx: &mut Context<Self>) {
        let selected = |version: &Version| version.id == self.selected;
        let Some(index) = self.versions.iter().position(selected) else {
            return;
        };
        let index = match forward {
            true => (index + 1).min(self.versions.len() - 1),
            false => index.saturating_sub(1),
        };
        self.select(self.versions[index].id, cx);
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => cx.emit(CompareEvent::Closed),
            "f7" => self.step(!event.keystroke.modifiers.shift, cx),
            "up" => self.step_version(false, cx),
            "down" => self.step_version(true, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn look(&self, cx: &App) -> Look {
        Look::new(&self.documents.each_ref(), self.scroll_left, cx)
    }

    fn rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let look = self.look(cx);
        let colors = look.colors;
        let rows = &self.diff.rows[range.clone()];
        let [old, new] = &self.documents;
        let old_tokens = tokens(old, rows.iter().map(|row| row.old));
        let new_tokens = tokens(new, rows.iter().map(|row| row.new));
        let draw = |(index, row): (usize, &crate::diff::Row)| {
            let hunk = row.hunk.map(|index| &self.diff.hunks[index]);
            let tint = hunk.map(|hunk| match (hunk.old.is_empty(), hunk.new.is_empty()) {
                (true, _) => colors.added,
                (_, true) => colors.muted,
                _ => colors.modified,
            });
            let marks = match (row.hunk, row.old, row.new) {
                (Some(_), Some(a), Some(b)) => changed_words(&old.line_text(a), &new.line_text(b)),
                _ => Default::default(),
            };
            // La freccia sta sulla prima riga del gruppo.
            let first = index == 0 || self.diff.rows[index - 1].hunk != row.hunk;
            let arrow = row.hunk.filter(|_| first).map(|hunk| {
                icon_button(
                    ("revert", hunk),
                    icons::ACCEPT_RIGHT,
                    colors.text,
                    18.,
                    colors,
                )
                .debug_selector(|| format!("revert-{hunk}"))
                .tooltip(hint("Riporta questa parte com'era".into()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let text = this.diff.reverted(hunk, &this.old, &this.new);
                    cx.emit(CompareEvent::Replace(text));
                }))
            });
            let active = row.hunk == Some(self.current);
            look.row()
                .child(look.cell(old, row.old, &old_tokens, &marks[0], tint))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .w(GUTTER)
                        .h_full()
                        .when_some(tint, |gutter, tint| {
                            gutter.bg(faded(tint, if active { 0.5 } else { 0.25 }))
                        })
                        .children(arrow),
                )
                .child(look.cell(new, row.new, &new_tokens, &marks[1], tint))
                .into_any_element()
        };
        range.zip(rows).map(draw).collect()
    }

    fn version_list(&self, colors: Colors, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rows = self.versions.iter().enumerate().map(|(index, version)| {
            let id = version.id;
            div()
                .id(("version", index))
                .debug_selector(|| format!("version-{index}"))
                .px_3()
                .py(px(5.))
                .rounded(px(4.))
                .cursor_pointer()
                .map(|row| match id == self.selected {
                    true => row.bg(colors.selection),
                    false => row.hover(move |row| row.bg(colors.hover)),
                })
                .on_click(cx.listener(move |this, _, _, cx| this.select(id, cx)))
                .child(date(id))
                .child(
                    div()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(colors.muted)
                        .child(format!("{}, {}", version.label, age(id))),
                )
        });
        let rows: Vec<_> = rows.collect();
        div()
            .id("versions")
            .flex_none()
            .w(px(230.))
            .h_full()
            .p_1()
            .border_r_1()
            .border_color(colors.outline())
            .overflow_y_scroll()
            .children(rows)
    }
}

/// I titoli sopra le colonne, allineati ai testi.
pub fn headers(titles: &[SharedString], colors: Colors) -> Div {
    let mut row = div()
        .flex()
        .flex_none()
        .h(px(28.))
        .items_center()
        .border_b_1()
        .border_color(colors.outline())
        .text_color(colors.muted);
    for (index, title) in titles.iter().enumerate() {
        if index > 0 {
            row = row.child(div().flex_none().w(GUTTER));
        }
        let cell = div().flex_1().min_w_0().px_3().truncate();
        row = row.child(cell.child(title.clone()));
    }
    row
}

pub fn title_bar(title: String, colors: Colors) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .h(px(44.))
        .px_3()
        .border_b_1()
        .border_color(colors.outline())
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
}

impl Focusable for CompareView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CompareView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let title = match self.history {
            Some(_) => format!("Cronologia locale di {name}"),
            None => format!("Confronto di {name}"),
        };
        let count = match self.diff.hunks.len() {
            0 => "Nessuna differenza".to_owned(),
            1 => "1 differenza".to_owned(),
            count => format!("{count} differenze"),
        };
        let changed = !self.diff.hunks.is_empty();
        let in_history = self.history.is_some();
        let (backdrop, window) = overlay(colors);
        let titles = [self.old_title.clone(), "File attuale".into()];
        let list = uniform_list(
            "diff",
            self.diff.rows.len(),
            cx.processor(|this, range, _, cx| this.rows(range, cx)),
        )
        .track_scroll(&self.scroll)
        .size_full();
        backdrop.child(
            window
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::key_down))
                .child(
                    title_bar(title, colors)
                        .child(arrows(colors, cx, Self::step))
                        .child(div().text_color(colors.muted).child(count))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(colors.error)
                                .children(self.message.clone()),
                        )
                        .when(in_history, |bar| {
                            bar.child(button("compare-open", "Apri versione", colors).on_click(
                                cx.listener(|_, _, _, cx| cx.emit(CompareEvent::OpenOld)),
                            ))
                        })
                        .when(in_history && changed, |bar| {
                            bar.child(
                                primary_button("compare-restore", "Ripristina", colors)
                                    .debug_selector(|| "compare-restore".into())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.emit(CompareEvent::Replace(this.old.clone()))
                                    })),
                            )
                        })
                        .child(
                            icon_button("compare-close", icons::CLOSE, colors.muted, 26., colors)
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(CompareEvent::Closed))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .when(in_history, |body| body.child(self.version_list(colors, cx)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(headers(&titles, colors))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_h_0()
                                        .bg(colors.background)
                                        .on_scroll(cx.listener(
                                            |this, event: &ScrollEvent, _, cx| {
                                                this.scroll_left =
                                                    this.look(cx).scrolled(event, this.widest);
                                                cx.notify();
                                            },
                                        ))
                                        .child(list),
                                ),
                        ),
                ),
        )
    }
}
