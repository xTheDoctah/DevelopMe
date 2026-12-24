//! Risoluzione dei conflitti: a sinistra la versione corrente, a destra quella in
//! arrivo, in mezzo il risultato.

use std::{ops::Range, path::PathBuf};

use developme_core::Document;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Pixels,
    PromptButton, PromptLevel, ScrollEvent, ScrollStrategy, SharedString, UniformListScrollHandle,
    Window, div, prelude::*, px, uniform_list,
};

use crate::{
    compare::{GUTTER, Look, arrows, cycled, faded, headers, overlay, title_bar, tokens},
    diff::{ChunkKind, Merge, Side},
    docks::hint,
    editor::Editor,
    icons,
    theme::{self, Colors},
    widgets::{button, field, icon_button, primary_button},
};

pub enum MergeEvent {
    Closed,
    Apply(String),
}

struct Row {
    chunk: usize,
    /// Nostra, risultato, loro.
    lines: [Option<usize>; 3],
    first: bool,
}

pub struct MergeView {
    focus: FocusHandle,
    path: PathBuf,
    titles: [SharedString; 3],
    merge: Merge,
    documents: [Document; 3],
    rows: Vec<Row>,
    /// Il gruppo messo in evidenza.
    current: usize,
    /// Il gruppo che si sta scrivendo a mano.
    editing: Option<(usize, Entity<Editor>)>,
    /// L'utente ha già deciso qualcosa: chiudere va confermato.
    touched: bool,
    scroll: UniformListScrollHandle,
    scroll_left: Pixels,
    widest: Pixels,
    pub message: Option<SharedString>,
}

impl EventEmitter<MergeEvent> for MergeView {}

impl MergeView {
    pub fn new(
        path: PathBuf,
        [base, ours, theirs]: [&str; 3],
        [ours_title, theirs_title]: [String; 2],
        cx: &mut Context<Self>,
    ) -> Self {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let documents = [ours, "", theirs].map(|text| Document::with_title(&name, text));
        let merge = Merge::new(base, ours, theirs);
        let mut this = Self {
            focus: cx.focus_handle(),
            titles: [ours_title.into(), "Risultato".into(), theirs_title.into()],
            current: 0,
            documents,
            merge,
            rows: Vec::new(),
            editing: None,
            touched: false,
            scroll: UniformListScrollHandle::new(),
            scroll_left: px(0.),
            widest: px(0.),
            message: None,
            path,
        };
        this.compute(cx);
        this.current = this.steps().first().copied().unwrap_or(0);
        this.reveal(cx);
        this
    }

    fn compute(&mut self, cx: &mut Context<Self>) {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        self.documents[1] = Document::with_title(&name, &self.merge.text());
        self.rows.clear();
        let mut at = [0; 3];
        for (index, chunk) in self.merge.chunks.iter().enumerate() {
            let lengths = [chunk.ours.len(), chunk.result().len(), chunk.theirs.len()];
            for line in 0..lengths.into_iter().max().unwrap_or(0) {
                self.rows.push(Row {
                    chunk: index,
                    lines: std::array::from_fn(|side| {
                        (line < lengths[side]).then_some(at[side] + line)
                    }),
                    first: line == 0,
                });
            }
            for side in 0..3 {
                at[side] += lengths[side];
            }
        }
        let documents = self.documents.each_ref();
        self.widest = Look::new(&documents, px(0.), cx).widest(&documents);
        cx.notify();
    }

    /// I conflitti aperti o, risolti tutti, ogni gruppo diverso.
    fn steps(&self) -> Vec<usize> {
        let chunks = self.merge.chunks.iter().enumerate();
        let open = self.merge.open_conflicts() > 0;
        chunks
            .filter(|(_, chunk)| match open {
                true => chunk.is_open(),
                false => chunk.kind != ChunkKind::Stable,
            })
            .map(|(index, _)| index)
            .collect()
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let steps = self.steps();
        if steps.is_empty() {
            return;
        }
        self.current = match steps.iter().position(|step| *step == self.current) {
            Some(index) => steps[cycled(index, steps.len(), forward)],
            None if forward => {
                *(steps.iter().find(|step| **step > self.current)).unwrap_or(&steps[0])
            }
            None => *(steps.iter().rfind(|step| **step < self.current))
                .unwrap_or(&steps[steps.len() - 1]),
        };
        self.reveal(cx);
    }

    fn reveal(&mut self, cx: &mut Context<Self>) {
        let first = self.rows.iter().position(|row| row.chunk == self.current);
        self.scroll
            .scroll_to_item_strict(first.unwrap_or(0), ScrollStrategy::Center);
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.touched = true;
        self.message = None;
        self.compute(cx);
    }

    fn toggle(&mut self, chunk: usize, side: Side, cx: &mut Context<Self>) {
        self.merge.chunks[chunk].toggle(side);
        self.current = chunk;
        self.changed(cx);
    }

    /// Per tutti i conflitti ancora aperti.
    fn accept_all(&mut self, side: Side, cx: &mut Context<Self>) {
        for chunk in self.merge.chunks.iter_mut().filter(|chunk| chunk.is_open()) {
            chunk.toggle(side);
        }
        self.changed(cx);
    }

    fn edit(&mut self, chunk: usize, window: &mut Window, cx: &mut Context<Self>) {
        let source = &self.merge.chunks[chunk];
        // Da un conflitto aperto si parte con entrambe le versioni.
        let lines = match source.is_open() {
            true => [source.ours.clone(), source.theirs.clone()].concat(),
            false => source.result(),
        };
        let editor = cx.new(|cx| Editor::field(&lines.join("\n"), cx));
        window.focus(&editor.focus_handle(cx), cx);
        self.editing = Some((chunk, editor));
        self.current = chunk;
        cx.notify();
    }

    fn finish_edit(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((chunk, editor)) = self.editing.take() else {
            return;
        };
        window.focus(&self.focus, cx);
        cx.notify();
        if keep {
            let text = editor.read(cx).document.text();
            // Nessun testo significa nessuna riga, non una riga vuota.
            let lines = match text.is_empty() {
                true => Vec::new(),
                false => text.split('\n').map(str::to_owned).collect(),
            };
            self.merge.chunks[chunk].edited = Some(lines);
            self.changed(cx);
        }
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_edit(true, window, cx);
        match self.merge.open_conflicts() {
            0 => cx.emit(MergeEvent::Apply(self.merge.text())),
            _ => {
                self.message = Some("Scegli prima cosa tenere in ogni conflitto".into());
                self.step(true, cx);
            }
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.touched {
            cx.emit(MergeEvent::Closed);
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "Abbandonare le scelte fatte?",
            Some("Il file resta in conflitto e potrai ricominciare."),
            &[
                PromptButton::Ok("Abbandona".into()),
                PromptButton::Cancel("Continua".into()),
            ],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Ok(0) = answer.await {
                this.update(cx, |_, cx| cx.emit(MergeEvent::Closed)).ok();
            }
        })
        .detach();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "escape" if self.editing.is_some() => self.finish_edit(false, window, cx),
            "escape" => self.close(window, cx),
            "f7" => self.step(!keystroke.modifiers.shift, cx),
            "enter" if self.editing.is_some() && keystroke.modifiers.secondary(cx) => {
                self.finish_edit(true, window, cx)
            }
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
        let rows = &self.rows[range.clone()];
        let highlighted: [_; 3] = std::array::from_fn(|side| {
            tokens(
                &self.documents[side],
                rows.iter().map(|row| row.lines[side]),
            )
        });
        let mut drawn = Vec::new();
        for row in rows {
            let index = row.chunk;
            let chunk = &self.merge.chunks[index];
            let tint = match chunk.kind {
                ChunkKind::Stable => None,
                ChunkKind::Conflict if chunk.is_open() => Some(colors.error),
                ChunkKind::Conflict => Some(colors.muted),
                ChunkKind::One(_) => Some(colors.modified),
                ChunkKind::Same => Some(colors.added),
            };
            // Una parte non cambiata non ha nulla da accettare.
            let offers = |side| match chunk.kind {
                ChunkKind::Conflict => true,
                ChunkKind::One(changed) => changed == side,
                _ => false,
            };
            let gutter = |side: Side| {
                let accepted = chunk.edited.is_none() && chunk.chosen.contains(&side);
                let (name, source) = match side {
                    Side::Ours => ("ours", icons::ACCEPT_RIGHT),
                    Side::Theirs => ("theirs", icons::ACCEPT_LEFT),
                };
                let (source, tint_button, title) = match accepted {
                    true => (icons::CHECK, colors.added, "Accettata: un clic la toglie"),
                    false => (source, colors.text, "Accetta questa parte"),
                };
                let accept = (row.first && offers(side)).then(|| {
                    icon_button((name, index), source, tint_button, 18., colors)
                        .debug_selector(|| format!("accept-{name}-{index}"))
                        .tooltip(hint(title.into()))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle(index, side, cx)))
                });
                let strong = if index == self.current { 0.5 } else { 0.25 };
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .w(GUTTER)
                    .h_full()
                    .when_some(tint, |gutter, tint| gutter.bg(faded(tint, strong)))
                    .children(accept)
            };
            let cell = |side: usize| {
                let lines = &highlighted[side];
                look.cell(&self.documents[side], row.lines[side], lines, &[], tint)
            };
            let write = (row.first && chunk.kind != ChunkKind::Stable).then(|| {
                icon_button(("write", index), icons::EDIT, colors.muted, 18., colors)
                    .debug_selector(|| format!("write-{index}"))
                    .absolute()
                    .right_1()
                    .top_0()
                    .tooltip(hint("Scrivi a mano".into()))
                    .on_click(cx.listener(move |this, _, window, cx| this.edit(index, window, cx)))
            });
            drawn.push(
                look.row()
                    .child(cell(0))
                    .child(gutter(Side::Ours))
                    .child(cell(1).children(write))
                    .child(gutter(Side::Theirs))
                    .child(cell(2))
                    .into_any_element(),
            );
        }
        drawn
    }

    fn edit_panel(
        &self,
        editor: &Entity<Editor>,
        colors: Colors,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .p_3()
            .border_t_1()
            .border_color(colors.outline())
            .child(field(editor, colors, window, cx).h(px(150.)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(button("edit-cancel", "Annulla", colors).on_click(
                        cx.listener(|this, _, window, cx| this.finish_edit(false, window, cx)),
                    ))
                    .child(
                        button("edit-confirm", "Usa questo testo", colors)
                            .debug_selector(|| "edit-confirm".into())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.finish_edit(true, window, cx)
                            })),
                    ),
            )
    }
}

impl Focusable for MergeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for MergeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let open = self.merge.open_conflicts();
        let count = match open {
            0 => "Conflitti risolti".to_owned(),
            1 => "1 conflitto da risolvere".to_owned(),
            open => format!("{open} conflitti da risolvere"),
        };
        let (backdrop, popup) = overlay(colors);
        let list = uniform_list(
            "merge",
            self.rows.len(),
            cx.processor(|this, range, _, cx| this.rows(range, cx)),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let editing = self.editing.as_ref().map(|(_, editor)| editor.clone());
        let panel = editing.map(|editor| self.edit_panel(&editor, colors, window, cx));
        let accept = |id: &'static str, title: &'static str, side| {
            button(id, title, colors)
                .debug_selector(|| id.into())
                .on_click(cx.listener(move |this, _, _, cx| this.accept_all(side, cx)))
        };
        let (left, right) = (
            accept("accept-left", "Accetta sinistra", Side::Ours),
            accept("accept-right", "Accetta destra", Side::Theirs),
        );
        backdrop.child(
            popup
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::key_down))
                .child(
                    title_bar(format!("Conflitti in {name}"), colors)
                        .child(arrows(colors, cx, Self::step))
                        .child(
                            div()
                                .text_color(if open > 0 { colors.error } else { colors.added })
                                .child(count),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(colors.error)
                                .children(self.message.clone()),
                        )
                        .when(open > 0, |bar| bar.child(left).child(right))
                        .child(
                            primary_button("merge-apply", "Applica", colors)
                                .debug_selector(|| "merge-apply".into())
                                .when(open > 0, |button| button.opacity(0.5))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.apply(window, cx)),
                                ),
                        )
                        .child(
                            icon_button("merge-close", icons::CLOSE, colors.muted, 26., colors)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.close(window, cx)),
                                ),
                        ),
                )
                .child(headers(&self.titles, colors))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .bg(colors.background)
                        .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                            this.scroll_left = this.look(cx).scrolled(event, this.widest);
                            cx.notify();
                        }))
                        .child(list),
                )
                .children(panel),
        )
    }
}
