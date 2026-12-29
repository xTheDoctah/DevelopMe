//! Richiesta di un testo, per esempio un messaggio di commit.

use developme_core::Selection;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    SharedString, Window, div, prelude::*, px, relative,
};

use crate::{
    commands::Newline,
    editor::Editor,
    settings::Settings,
    theme,
    widgets::{button, field, popup, primary_button},
};

pub enum TextPromptEvent {
    Dismissed,
    Confirmed(String),
}

pub struct TextPrompt {
    title: SharedString,
    multiline: bool,
    editor: Entity<Editor>,
}

impl EventEmitter<TextPromptEvent> for TextPrompt {}

impl TextPrompt {
    pub fn new(title: String, multiline: bool, text: &str, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = Editor::field(text, cx);
            // Di un nome si riscrive di solito la parte prima dell'estensione.
            let stem = text.rfind('.').filter(|dot| *dot > 0).unwrap_or(text.len());
            editor.document.set_selection(Selection {
                anchor: 0,
                head: stem,
            });
            editor
        });
        Self {
            title: title.into(),
            multiline,
            editor,
        }
    }

    /// Per ciò che non è il nome di un file.
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            editor.document.select_all();
            cx.notify();
        });
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).document.text();
        cx.emit(TextPromptEvent::Confirmed(text));
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "escape" => cx.emit(TextPromptEvent::Dismissed),
            "enter" if keystroke.modifiers.secondary(cx) => self.confirm(cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Focusable for TextPrompt {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Render for TextPrompt {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let line_height = cx.global::<Settings>().preferences().editor_line_height();
        let confirm = match (self.multiline, cfg!(target_os = "macos")) {
            (false, _) => "Conferma (Invio)",
            (true, false) => "Conferma (Ctrl+Invio)",
            (true, true) => "Conferma (Cmd+Invio)",
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(80.))
            .child(
                popup(colors)
                    .flex()
                    .flex_col()
                    .gap_3()
                    .w(px(600.))
                    .max_w(relative(0.9))
                    .p_4()
                    .on_key_down(cx.listener(Self::key_down))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(!self.multiline, |prompt| {
                        prompt.capture_action(cx.listener(|this, _: &Newline, _, cx| {
                            cx.stop_propagation();
                            this.confirm(cx);
                        }))
                    })
                    .child(self.title.clone())
                    .child(
                        field(&self.editor, colors, window, cx)
                            .h(line_height * if self.multiline { 8. } else { 1. } + px(6.)),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(button("dismiss", "Annulla (Esc)", colors).on_click(
                                cx.listener(|_, _, _, cx| cx.emit(TextPromptEvent::Dismissed)),
                            ))
                            .child(
                                primary_button("confirm", confirm, colors)
                                    .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                            ),
                    ),
            )
    }
}
