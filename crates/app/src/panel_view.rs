//! Disegna il pannello descritto da un plugin: righe, campo di testo e pulsanti.

use std::{collections::HashMap, ops::Range};

use developme_core::EditKind;
use developme_plugin_api::{PanelContent, PanelEvent};
use gpui::{
    Context, Entity, EventEmitter, KeyDownEvent, MouseButton, Window, div, prelude::*, px,
    uniform_list,
};

use crate::{editor::Editor, theme};

pub enum PanelViewEvent {
    Plugin(PanelEvent),
    /// Esc: il cursore torna all'editor.
    Leave,
}

pub struct PanelView {
    content: PanelContent,
    /// Solo le caselle cambiate dall'utente: le altre seguono il plugin.
    toggled: HashMap<String, bool>,
    input: Entity<Editor>,
}

impl EventEmitter<PanelViewEvent> for PanelView {}

impl PanelView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            content: PanelContent::default(),
            toggled: HashMap::new(),
            input: cx.new(|cx| Editor::field("", cx)),
        }
    }

    pub fn set_content(&mut self, content: PanelContent, window: &Window, cx: &mut Context<Self>) {
        // Se il campo sparisce con il cursore dentro, le scorciatoie non funzionerebbero più.
        if content.input.is_none() && self.input.read(cx).focus.is_focused(window) {
            cx.emit(PanelViewEvent::Leave);
        }
        // Un file uscito dall'elenco e poi tornato riparte dalla scelta del plugin.
        self.toggled
            .retain(|value, _| content.rows.iter().any(|row| row.value == *value));
        self.content = content;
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
        let Some(button) = self.content.buttons.get(button) else {
            return;
        };
        let checked = (0..self.content.rows.len())
            .filter(|index| self.is_checked(*index) == Some(true))
            .map(|index| self.content.rows[index].value.clone())
            .collect();
        cx.emit(PanelViewEvent::Plugin(PanelEvent::ButtonPressed {
            button: button.value.clone(),
            input: self.input.read(cx).document.text(),
            checked,
        }));
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "escape" => cx.emit(PanelViewEvent::Leave),
            "enter" if keystroke.modifiers.secondary(cx) => self.press(0, cx),
            _ => return,
        }
        cx.stop_propagation();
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
                    div()
                        .id(("check", index))
                        .debug_selector(|| selector)
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(15.))
                        .rounded_sm()
                        .border_1()
                        .border_color(colors.muted)
                        .text_size(px(11.))
                        .when(checked, |checkbox| checkbox.bg(colors.selection).child("✓"))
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

impl Render for PanelView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let buttons = self
            .content
            .buttons
            .iter()
            .enumerate()
            .map(|(index, button)| {
                let selector = format!("button-{}", button.value);
                div()
                    .id(("button", index))
                    .debug_selector(|| selector)
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(colors.border)
                    .cursor_pointer()
                    .when(index == 0, |button| button.bg(colors.selection))
                    .hover(move |button| button.bg(colors.hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.press(index, cx)))
                    .child(button.title.clone())
            });
        let buttons: Vec<_> = buttons.collect();
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::key_down))
            .when(self.content.rows.is_empty(), |panel| {
                panel.child(
                    div()
                        .flex_1()
                        .px_3()
                        .py_2()
                        .text_color(colors.muted)
                        .child(self.content.empty.clone()),
                )
            })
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
                        .child(
                            div()
                                .h(px(90.))
                                .border_1()
                                .border_color(colors.border)
                                .child(self.input.clone()),
                        ),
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
