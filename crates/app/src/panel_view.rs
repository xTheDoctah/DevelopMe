//! Disegna il pannello descritto da un plugin: righe, campo di testo e pulsanti.

use std::{collections::HashMap, ops::Range, path::PathBuf, rc::Rc};

use developme_core::EditKind;
use developme_plugin_api::{PanelContent, PanelEvent, Summary};
use gpui::{
    Context, Entity, EventEmitter, FollowMode, KeyDownEvent, ListAlignment, ListState, MouseButton,
    MouseDownEvent, Pixels, Point, Window, div, list, prelude::*, px, relative, uniform_list,
};

use crate::{
    chat_view,
    commands::Newline,
    editor::Editor,
    theme::{self, Colors},
    widgets::{self, checkbox, field, primary_button},
};

pub enum PanelViewEvent {
    Plugin(PanelEvent),
    /// Esc: il cursore torna all'editor.
    Leave,
    Menu(PathBuf, Point<Pixels>),
}

pub struct PanelView {
    content: PanelContent,
    /// Solo le caselle cambiate dall'utente: le altre seguono il plugin.
    toggled: HashMap<String, bool>,
    input: Entity<Editor>,
    /// La posizione nella conversazione, se il pannello ne mostra una.
    messages: ListState,
    /// Il pannello si è aperto prima di avere un contenuto: il cursore va nel suo campo.
    focus_input: bool,
}

impl EventEmitter<PanelViewEvent> for PanelView {}

impl PanelView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            content: PanelContent::default(),
            toggled: HashMap::new(),
            focus_input: false,
            input: cx.new(|cx| Editor::field("", cx)),
            messages: {
                let messages = ListState::new(0, ListAlignment::Top, px(400.));
                messages.set_follow_mode(FollowMode::Tail);
                messages
            },
        }
    }

    pub fn is_chat(&self) -> bool {
        self.content.chat.is_some()
    }

    /// Rimisura solo i messaggi cambiati, così chi legge più in alto non perde il segno.
    fn update_messages(&self, content: &PanelContent) {
        let entries = |content: &PanelContent| {
            let chat = content.chat.as_ref();
            chat.map(|chat| chat.entries.clone()).unwrap_or_default()
        };
        let (old, new) = (entries(&self.content), entries(content));
        let same = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        if same < old.len() || same < new.len() {
            self.messages.splice(same..old.len(), new.len() - same);
        }
    }

    pub fn set_content(
        &mut self,
        content: PanelContent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Se il campo sparisce con il cursore dentro, le scorciatoie non funzionerebbero più.
        if content.input.is_none() && self.input.read(cx).focus.is_focused(window) {
            cx.emit(PanelViewEvent::Leave);
        }
        // Un file uscito dall'elenco e poi tornato riparte dalla scelta del plugin.
        self.toggled
            .retain(|value, _| content.rows.iter().any(|row| row.value == *value));
        self.update_messages(&content);
        self.content = content;
        if std::mem::take(&mut self.focus_input) {
            self.focus(window, cx);
        }
        cx.notify();
    }

    pub fn clear_input(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.document.select_all();
            input.document.insert("", EditKind::Other);
            input.changed(window, cx);
        });
    }

    /// Avvisa il plugin che il pannello si vede.
    pub fn announce(&mut self, cx: &mut Context<Self>) {
        cx.emit(PanelViewEvent::Plugin(PanelEvent::Shown));
    }

    pub fn shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.announce(cx);
        self.focus_input = self.content.input.is_none();
        self.focus(window, cx);
    }

    fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.content.input.is_some() {
            let focus = self.input.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
    }

    fn is_checked(&self, index: usize) -> Option<bool> {
        let row = &self.content.rows[index];
        let default = row.checked?;
        Some(self.toggled.get(&row.value).copied().unwrap_or(default))
    }

    fn toggle(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(checked) = self.is_checked(index) {
            self.toggled
                .insert(self.content.rows[index].value.clone(), !checked);
            cx.notify();
        }
    }

    fn press(&mut self, button: usize, cx: &mut Context<Self>) {
        if let Some(button) = self.content.buttons.get(button) {
            self.send(button.value.clone(), cx);
        }
    }

    fn send(&mut self, button: String, cx: &mut Context<Self>) {
        let checked = (0..self.content.rows.len())
            .filter(|index| self.is_checked(*index) == Some(true))
            .map(|index| self.content.rows[index].value.clone())
            .collect();
        cx.emit(PanelViewEvent::Plugin(PanelEvent::ButtonPressed {
            button,
            input: self.input.read(cx).document.text(),
            checked,
        }));
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "escape" => cx.emit(PanelViewEvent::Leave),
            "enter" if keystroke.modifiers.secondary(cx) && !self.is_chat() => self.press(0, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// In una conversazione Invio spedisce. Mentre l'altro lavora non fa nulla: il primo
    /// pulsante serve a fermarlo.
    fn enter(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        match &self.content.chat {
            Some(chat) if chat.busy.is_none() => self.press(0, cx),
            Some(_) => {}
            None => return cx.propagate(),
        }
        cx.stop_propagation();
    }

    fn conversation(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let press = cx.listener(|this, button: &String, _, cx| this.send(button.clone(), cx));
        let press: chat_view::Press = Rc::new(press);
        list(
            self.messages.clone(),
            cx.processor(move |this, index: usize, _, cx| {
                let entry = (this.content.chat.as_ref()).and_then(|chat| chat.entries.get(index));
                match entry {
                    Some(entry) => chat_view::entry(index, entry, press.clone(), cx),
                    None => div().into_any_element(),
                }
            }),
        )
        .flex_1()
        .min_h_0()
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement + use<>> {
        let colors = theme::colors(cx);
        range
            .map(|index| {
                let row = &self.content.rows[index];
                let selector = format!("row-{}", row.value);
                let checkbox = self.is_checked(index).map(|checked| {
                    let selector = format!("check-{}", row.value);
                    checkbox(("check", index), checked, colors)
                        .debug_selector(|| selector)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle(index, cx);
                        }))
                });
                div()
                    .id(index)
                    .debug_selector(|| selector)
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(24.))
                    .w_full()
                    .px_3()
                    .cursor_pointer()
                    .hover(move |row| row.bg(colors.hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(row) = this.content.rows.get(index) {
                            let event = PanelEvent::RowActivated(row.value.clone());
                            cx.emit(PanelViewEvent::Plugin(event));
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let row = this.content.rows.get(index);
                            if let Some(file) = row.and_then(|row| row.file.clone()) {
                                cx.emit(PanelViewEvent::Menu(file, event.position));
                            }
                        }),
                    )
                    .children(checkbox)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(colors.mark(row.mark))
                            .child(row.title.clone()),
                    )
                    .child(
                        div()
                            .max_w(gpui::relative(0.5))
                            .truncate()
                            .text_color(colors.muted)
                            .child(row.detail.clone()),
                    )
            })
            .collect()
    }
}

/// Un numero per ogni stato e una barra divisa in proporzione.
fn draw_summary(summary: &Summary, colors: Colors) -> impl IntoElement + use<> {
    let total: usize = summary.parts.iter().map(|part| part.count).sum();
    let numbers = summary.parts.iter().map(|part| {
        div()
            .flex_1()
            .min_w_0()
            .p_2()
            .rounded(px(6.))
            .bg(colors.background)
            .child(
                div()
                    .text_size(px(20.))
                    .text_color(colors.mark(part.mark))
                    .child(part.count.to_string()),
            )
            .child(
                div()
                    .truncate()
                    .text_color(colors.muted)
                    .child(part.label.clone()),
            )
    });
    let numbers: Vec<_> = numbers.collect();
    // Ciò che non ha un colore resta lo sfondo della barra.
    let coloured = summary.parts.iter().filter(|part| part.mark.is_some());
    let bar = coloured.map(|part| {
        div()
            .h_full()
            .w(relative(part.count as f32 / total.max(1) as f32))
            .bg(colors.mark(part.mark))
    });
    let bar: Vec<_> = bar.collect();
    div()
        .debug_selector(|| "summary".into())
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .p_2()
        .child(div().truncate().child(summary.title.clone()))
        .child(
            div()
                .flex()
                .h(px(6.))
                .w_full()
                .rounded(px(3.))
                .overflow_hidden()
                .bg(colors.pressed())
                .children(bar),
        )
        .child(div().flex().gap_2().children(numbers))
}

impl Render for PanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let buttons = self
            .content
            .buttons
            .iter()
            .enumerate()
            .map(|(index, button)| {
                let selector = format!("button-{}", button.value);
                let make = if index == 0 {
                    primary_button
                } else {
                    widgets::button
                };
                make(("button", index), button.title.clone(), colors)
                    .debug_selector(|| selector)
                    .on_click(cx.listener(move |this, _, _, cx| this.press(index, cx)))
            });
        let buttons: Vec<_> = buttons.collect();
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::key_down))
            .capture_action(cx.listener(Self::enter))
            .children((self.content.summary.as_ref()).map(|summary| draw_summary(summary, colors)))
            .when(self.messages.item_count() > 0, |panel| {
                panel.child(self.conversation(cx))
            })
            .when_some(
                self.content
                    .chat
                    .as_ref()
                    .and_then(|chat| chat.busy.clone()),
                |panel, busy| {
                    panel.child(
                        div()
                            .flex_none()
                            .px_3()
                            .py_1()
                            .truncate()
                            .text_color(colors.muted)
                            .child(busy),
                    )
                },
            )
            .when(
                self.content.rows.is_empty() && self.messages.item_count() == 0,
                |panel| {
                    panel.child(
                        div()
                            .flex_1()
                            .px_3()
                            .py_2()
                            .text_color(colors.muted)
                            .child(self.content.empty.clone()),
                    )
                },
            )
            .when(!self.content.rows.is_empty(), |panel| {
                panel.child(
                    uniform_list(
                        "rows",
                        self.content.rows.len(),
                        cx.processor(|this, range, _, cx| this.rows(range, cx)),
                    )
                    .flex_1()
                    .min_h_0(),
                )
            })
            .when_some(self.content.input.clone(), |panel, label| {
                panel.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .gap_1()
                        .p_2()
                        .border_t_1()
                        .border_color(colors.border)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(div().text_color(colors.muted).child(label))
                        .child(field(&self.input, colors, window, cx).h(px(94.))),
                )
            })
            .when(!buttons.is_empty(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_wrap()
                        .gap_2()
                        .px_2()
                        .pb_2()
                        .children(buttons),
                )
            })
    }
}
