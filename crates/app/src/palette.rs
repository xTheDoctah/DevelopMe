//! Palette dei comandi: quelli dell'editor e quelli dei plugin.

use gpui::{
    Action, App, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    SharedString, Window, div, prelude::*, px, relative,
};

use crate::theme;

const MAX_VISIBLE: usize = 10;

pub enum PaletteCommand {
    Action(Box<dyn Action>),
    Plugin { plugin: String, command: String },
}

pub struct PaletteItem {
    pub title: SharedString,
    /// Chi offre il comando, mostrato a destra.
    pub source: SharedString,
    pub command: PaletteCommand,
}

pub enum PaletteEvent {
    Dismissed,
    Confirmed(PaletteCommand),
}

pub struct Palette {
    focus: FocusHandle,
    items: Vec<PaletteItem>,
    query: String,
    selected: usize,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Palette {
    pub fn new(items: Vec<PaletteItem>, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            items,
            query: String::new(),
            selected: 0,
        }
    }

    /// Indici delle voci che contengono tutte le parole cercate.
    fn matches(&self) -> Vec<usize> {
        let query = self.query.to_lowercase();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                let text = format!("{} {}", item.title, item.source).to_lowercase();
                query.split_whitespace().all(|word| text.contains(word))
            })
            .map(|(index, _)| index)
            .collect()
    }

    fn confirm(&mut self, position: usize, cx: &mut Context<Self>) {
        if let Some(&index) = self.matches().get(position) {
            let item = self.items.swap_remove(index);
            cx.emit(PaletteEvent::Confirmed(item.command));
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
        let matches = self.matches();
        let first = (self.selected + 1).saturating_sub(MAX_VISIBLE);
        let rows = matches
            .iter()
            .enumerate()
            .skip(first)
            .take(MAX_VISIBLE)
            .map(|(position, &index)| {
                let item = &self.items[index];
                div()
                    .id(position)
                    .flex()
                    .justify_between()
                    .gap_4()
                    .px_3()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(position == self.selected, |row| row.bg(theme::selection()))
                    .hover(|row| row.bg(theme::hover()))
                    .on_click(cx.listener(move |this, _, _, cx| this.confirm(position, cx)))
                    .child(item.title.clone())
                    .child(div().text_color(theme::muted()).child(item.source.clone()))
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
                div()
                    .key_context("Palette")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key_down))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w(px(560.))
                    .max_w(relative(0.9))
                    .p_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::panel())
                    .shadow_lg()
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .flex()
                            .items_center()
                            .when(self.query.is_empty(), |input| {
                                input
                                    .child(div().w(px(2.)).h(px(18.)).bg(theme::accent()))
                                    .child(
                                        div().text_color(theme::muted()).child("Cerca un comando"),
                                    )
                            })
                            .when(!self.query.is_empty(), |input| {
                                input
                                    .child(self.query.clone())
                                    .child(div().w(px(2.)).h(px(18.)).bg(theme::accent()))
                            }),
                    )
                    .children(rows)
                    .when(matches.is_empty(), |palette| {
                        palette.child(
                            div()
                                .px_3()
                                .py_1()
                                .text_color(theme::muted())
                                .child("Nessun comando trovato"),
                        )
                    }),
            )
    }
}
