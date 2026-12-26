//! Palette dei comandi: quelli dell'editor e quelli dei plugin.

use gpui::{
    Action, App, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    SharedString, Window, div, prelude::*, px, relative,
};

use crate::{
    commands::OpenFile,
    icons::{self, icon},
    theme,
    widgets::popup,
};

const MAX_VISIBLE: usize = 10;

pub struct PaletteItem {
    pub title: SharedString,
    /// Gruppo e scorciatoia, mostrati a destra.
    pub source: SharedString,
    pub action: Box<dyn Action>,
}

pub enum PaletteEvent {
    Dismissed,
    Confirmed(Box<dyn Action>),
}

pub struct Palette {
    focus: FocusHandle,
    pub items: Vec<PaletteItem>,
    query: String,
    selected: usize,
    placeholder: SharedString,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Palette {
    pub fn new(
        items: Vec<PaletteItem>,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus: cx.focus_handle(),
            items,
            query: String::new(),
            selected: 0,
            placeholder: placeholder.into(),
        }
    }

    pub fn extend(&mut self, items: Vec<PaletteItem>, cx: &mut Context<Self>) {
        self.items.extend(items);
        cx.notify();
    }

    /// Indici delle voci che contengono tutte le parole cercate. Prima quelle il cui
    /// titolo inizia con la ricerca, poi quelle che la contengono nel titolo.
    fn matches(&self) -> Vec<usize> {
        let query = self.query.to_lowercase();
        let query = query.trim();
        let mut matches: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let title = item.title.to_lowercase();
                let source = item.source.to_lowercase();
                let found = query
                    .split_whitespace()
                    .all(|word| title.contains(word) || source.contains(word));
                let rank = match title.find(query) {
                    Some(0) => 0,
                    Some(_) => 1,
                    None => 2,
                };
                found.then_some((rank, index))
            })
            .collect();
        matches.sort();
        matches.into_iter().map(|(_, index)| index).collect()
    }

    fn confirm(&mut self, position: usize, cx: &mut Context<Self>) {
        if let Some(&index) = self.matches().get(position) {
            let item = self.items.swap_remove(index);
            cx.emit(PaletteEvent::Confirmed(item.action));
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let count = self.matches().len();
        match keystroke.key.as_str() {
            "escape" => cx.emit(PaletteEvent::Dismissed),
            "enter" => self.confirm(self.selected, cx),
            "down" if count > 0 => self.selected = (self.selected + 1) % count,
            "up" if count > 0 => self.selected = (self.selected + count - 1) % count,
            "backspace" => {
                self.query.pop();
                self.selected = 0;
            }
            _ => {
                let modifiers = keystroke.modifiers;
                // AltGr arriva come ctrl+alt su alcuni sistemi: lì il carattere è voluto.
                let shortcut = modifiers.platform || (modifiers.control && !modifiers.alt);
                match &keystroke.key_char {
                    Some(text) if !shortcut && !text.chars().any(char::is_control) => {
                        self.query.push_str(text);
                        self.selected = 0;
                    }
                    _ => return,
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Focusable for Palette {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let matches = self.matches();
        let first = (self.selected + 1).saturating_sub(MAX_VISIBLE);
        let rows = matches
            .iter()
            .enumerate()
            .skip(first)
            .take(MAX_VISIBLE)
            .map(|(position, &index)| {
                let item = &self.items[index];
                let file = item.action.as_any().downcast_ref::<OpenFile>();
                let file = file.map(|file| icons::file_icon(&file.path, colors));
                div()
                    .id(position)
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|row| row.bg(colors.hover))
                    .when(position == self.selected, |row| row.bg(colors.selection))
                    .on_click(cx.listener(move |this, _, _, cx| this.confirm(position, cx)))
                    .children(file.map(|(source, tint)| icon(source, 16., tint)))
                    .child(div().flex_none().child(item.title.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_right()
                            .truncate()
                            .text_color(colors.muted)
                            .child(item.source.clone()),
                    )
            });
        let rows: Vec<_> = rows.collect();

        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(48.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Dismissed)),
            )
            .child(
                popup(colors)
                    .key_context("Palette")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key_down))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w(px(640.))
                    .max_w(relative(0.9))
                    .p(px(6.))
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .mb_1()
                            .flex()
                            .items_center()
                            .border_b_1()
                            .border_color(colors.outline())
                            .child(div().mr_2().child(icon(icons::SEARCH, 16., colors.muted)))
                            .when(self.query.is_empty(), |input| {
                                input
                                    .child(div().w(px(2.)).h(px(18.)).bg(colors.text))
                                    .child(
                                        div()
                                            .text_color(colors.muted)
                                            .child(self.placeholder.clone()),
                                    )
                            })
                            .when(!self.query.is_empty(), |input| {
                                input
                                    .child(self.query.clone())
                                    .child(div().w(px(2.)).h(px(18.)).bg(colors.text))
                            }),
                    )
                    .children(rows)
                    .when(matches.is_empty(), |palette| {
                        palette.child(
                            div()
                                .px_3()
                                .py_1()
                                .text_color(colors.muted)
                                .child("Nessun risultato"),
                        )
                    }),
            )
    }
}
