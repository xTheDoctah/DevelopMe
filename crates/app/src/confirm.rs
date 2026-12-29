//! Le domande di conferma, con lo stile delle altre finestre. Quelle del sistema su Linux non ci
//! sono, e il riquadro di riserva di gpui ignora il tema e la tastiera.

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, PromptButton,
    PromptHandle, PromptLevel, PromptResponse, RenderablePromptHandle, SharedString, Window, div,
    prelude::*, px, relative,
};

use crate::{
    icons::{self, icon},
    settings::Settings,
    theme,
    widgets::{button, popup, primary_button},
};

/// Da qui passano tutte le chiamate a `window.prompt`.
pub fn init(cx: &mut App) {
    cx.set_prompt_builder(build);
}

fn build(
    level: PromptLevel,
    message: &str,
    detail: Option<&str>,
    answers: &[PromptButton],
    handle: PromptHandle,
    window: &mut Window,
    cx: &mut App,
) -> RenderablePromptHandle {
    let view = cx.new(|cx| Confirm::new(level, message, detail, answers, cx));
    handle.with_view(view, window, cx)
}

struct Confirm {
    level: PromptLevel,
    message: SharedString,
    detail: Option<SharedString>,
    /// La risposta da dare e il suo nome, da sinistra a destra.
    answers: Vec<(usize, SharedString)>,
    cancel: Option<usize>,
    /// La posizione del pulsante che risponde a Invio.
    selected: usize,
    focus: FocusHandle,
}

impl EventEmitter<PromptResponse> for Confirm {}

impl Focusable for Confirm {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Confirm {
    fn new(
        level: PromptLevel,
        message: &str,
        detail: Option<&str>,
        answers: &[PromptButton],
        cx: &mut Context<Self>,
    ) -> Self {
        let cancel = answers.iter().position(PromptButton::is_cancel);
        // Come nelle altre finestre: prima quelle secondarie, poi Annulla e a destra la principale.
        let mut order: Vec<_> = (0..answers.len()).collect();
        order.sort_by_key(|&index| match index {
            0 => 2,
            _ if Some(index) == cancel => 1,
            _ => 0,
        });
        // Certe domande compaiono da sole mentre si scrive: un Invio di troppo non deve
        // accettare niente.
        let selected = order.iter().position(|&index| Some(index) == cancel);
        let named = |index: usize| (index, answers[index].label().clone());
        Self {
            level,
            message: message.to_owned().into(),
            detail: detail.map(|detail| detail.to_owned().into()),
            answers: order.into_iter().map(named).collect(),
            cancel,
            selected: selected.unwrap_or(0),
            focus: cx.focus_handle(),
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let count = self.answers.len();
        let step = match event.keystroke.key.as_str() {
            "escape" => {
                if let Some(cancel) = self.cancel {
                    cx.emit(PromptResponse(cancel));
                }
                return;
            }
            // Tenuto premuto da prima, non è una risposta.
            "enter" | "space" if !event.is_held => {
                if let Some((answer, _)) = self.answers.get(self.selected) {
                    cx.emit(PromptResponse(*answer));
                }
                return;
            }
            "tab" if event.keystroke.modifiers.shift => count.saturating_sub(1),
            "left" => count.saturating_sub(1),
            "tab" | "right" => 1,
            _ => return,
        };
        self.selected = (self.selected + step) % count.max(1);
        cx.notify();
    }
}

impl Render for Confirm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let (source, tint) = match self.level {
            PromptLevel::Info => (icons::INFO, colors.accent),
            PromptLevel::Warning => (icons::WARNING, colors.conflict),
            PromptLevel::Critical => (icons::WARNING, colors.error),
        };
        let answers = self.answers.iter().enumerate();
        let answers = answers.map(|(position, (answer, label))| {
            let answer = *answer;
            let is_primary = answer == 0;
            let one = match is_primary {
                true => primary_button(("confirm", answer), label.clone(), colors),
                false => button(("confirm", answer), label.clone(), colors),
            };
            one.debug_selector(|| format!("confirm-{answer}"))
                .when(position == self.selected, |button| {
                    button.border_color(if is_primary {
                        colors.text
                    } else {
                        colors.accent
                    })
                })
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(PromptResponse(answer));
                }))
        });
        let answers: Vec<_> = answers.collect();
        div()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .text_color(colors.text)
            .text_size(px(cx.global::<Settings>().preferences().ui_font_size))
            .child(
                popup(colors)
                    .debug_selector(|| "confirm".into())
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key_down))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .w(px(440.))
                    .max_w(relative(0.94))
                    .max_h(relative(0.94))
                    .p_4()
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .gap_3()
                            .child(icon(source, 24., tint))
                            .child(
                                div()
                                    .id("confirm-text")
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_y_scroll()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(self.message.clone()),
                                    )
                                    .children(self.detail.clone().map(|detail| {
                                        div().pt_2().text_color(colors.muted).child(detail)
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .flex_wrap()
                            .justify_end()
                            .gap_2()
                            .children(answers),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, size};

    use super::*;
    use crate::tests::{all_plugins, click, open, temporary, text};

    #[gpui::test]
    fn questions_are_answered_with_keys_and_clicks(cx: &mut TestAppContext) {
        let config = temporary();
        let (workspace, cx) = open(None, all_plugins(), &config, cx);
        cx.update(|_, cx| init(cx));
        let ask = |cx: &mut gpui::VisualTestContext| {
            let buttons = [
                PromptButton::Ok("Salva".into()),
                PromptButton::new("Non salvare"),
                PromptButton::Cancel("Annulla".into()),
            ];
            let detail = "Una riga\n".repeat(60);
            let answer = cx.update(|window, cx| {
                let level = PromptLevel::Warning;
                window.prompt(level, "Salvare?", Some(&detail), &buttons, cx)
            });
            cx.run_until_parked();
            answer
        };
        for (keys, expected) in [
            ("enter", 2),
            ("escape", 2),
            ("tab enter", 0),
            ("right space", 0),
            ("left enter", 1),
            ("shift-tab enter", 1),
            ("tab tab enter", 1),
        ] {
            let mut answer = ask(cx);
            cx.simulate_keystrokes(keys);
            assert_eq!(answer.try_recv(), Ok(Some(expected)), "{keys}");
            cx.run_until_parked();
            assert!(cx.debug_bounds("confirm").is_none());
        }
        // Ciò che si scrive non arriva all'editor sotto, e poi il cursore ci torna.
        let mut answer = ask(cx);
        cx.simulate_input("abc");
        assert_eq!(answer.try_recv(), Ok(None));
        for (window, button) in [
            (size(px(1200.), px(800.)), "confirm-1"),
            (size(px(360.), px(240.)), "confirm-0"),
        ] {
            cx.simulate_resize(window);
            cx.run_until_parked();
            let bounds = cx.debug_bounds(button).unwrap();
            assert!(bounds.bottom() < window.height && bounds.right() < window.width);
            assert!(bounds.left() > px(0.) && bounds.top() > px(0.));
        }
        click("confirm-0", cx);
        assert_eq!(answer.try_recv(), Ok(Some(0)));
        cx.simulate_input("x");
        assert_eq!(text(&workspace, cx), "x");
    }
}
