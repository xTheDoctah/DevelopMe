//! Pannello Debug: stack, variabili e output del programma sotto esame.

mod breakpoint_list;

use std::ops::Range;

use developme_core::Document;
use gpui::{
    AnyElement, Context, Entity, KeyDownEvent, MouseButton, MouseDownEvent, Rgba, SharedString,
    Subscription, Window, div, prelude::*, px, uniform_list,
};

use crate::{
    commands::{self, FocusEditor, Newline, VariableMenu, WatchExpression},
    console::append,
    debug_session::{DebugEvent, Debugger, Session, State},
    docks::hint,
    editor::Editor,
    icons::{self, icon},
    settings::Settings,
    theme::{self, Colors},
    widgets::{field, icon_button},
};

pub struct DebugPanel {
    debugger: Entity<Debugger>,
    output: Entity<Editor>,
    /// L'espressione da valutare.
    pub input: Entity<Editor>,
    /// Una parte sotto l'altra, quando il pannello è di lato.
    pub vertical: bool,
    _subscriptions: [Subscription; 3],
}

impl DebugPanel {
    pub fn new(debugger: Entity<Debugger>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let breakpoints = debugger.read(cx).breakpoints().clone();
        Self {
            _subscriptions: [
                cx.subscribe_in(&debugger, window, Self::debug_event),
                cx.observe(&debugger, |_, _, cx| cx.notify()),
                cx.observe(&breakpoints, |_, _, cx| cx.notify()),
            ],
            debugger,
            output: cx.new(Editor::log),
            input: cx.new(|cx| Editor::field("", cx)),
            vertical: false,
        }
    }

    #[cfg(test)]
    pub fn output(&self, cx: &gpui::App) -> String {
        self.output.read(cx).document.text()
    }

    fn debug_event(
        &mut self,
        _: &Entity<Debugger>,
        event: &DebugEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DebugEvent::Started => self.output.update(cx, |output, cx| {
                output.set_document(Document::log(), window, cx)
            }),
            DebugEvent::Output(text) => append(&self.output, text, window, cx),
            DebugEvent::Moved
            | DebugEvent::Refused(_)
            | DebugEvent::Ended(_)
            | DebugEvent::Terminal(_) => {}
        }
    }

    fn evaluate(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let expression = self.input.read(cx).document.text();
        (self.debugger).update(cx, |debugger, _| debugger.evaluate(&expression));
        self.select_input(cx);
    }

    /// Aggiunge ciò che è scritto nel campo alle espressioni osservate.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let expression = self.input.read(cx).document.text();
        let watches = self.debugger.read(cx).watches().clone();
        watches.update(cx, |watches, cx| watches.add(&expression, cx));
        self.select_input(cx);
    }

    fn select_input(&mut self, cx: &mut Context<Self>) {
        // Pronta da riscrivere o da valutare di nuovo.
        self.input.update(cx, |input, cx| {
            input.document.select_all();
            cx.notify();
        });
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.key == "escape" {
            cx.stop_propagation();
            window.dispatch_action(Box::new(FocusEditor), cx);
        } else if keystroke.key == "enter"
            && keystroke.modifiers.secondary(cx)
            && self.input.read(cx).focus.is_focused(window)
        {
            cx.stop_propagation();
            self.watch(cx);
        }
    }

    // --- Disegno ---

    fn tools(&self, state: State, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        let tool = |id: &'static str, source: &'static str, enabled: bool, tint: Rgba| {
            let command = commands::all(cx).iter().find(|command| command.id == id);
            let title = command.map_or(String::new(), |command| {
                match commands::shortcut(command, cx) {
                    Some(keys) => format!("{} ({keys})", command.title),
                    None => command.title.clone(),
                }
            });
            div()
                .id(id)
                .debug_selector(|| format!("debug-{id}"))
                .flex()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded_sm()
                .tooltip(hint(title))
                .map(|button| match enabled {
                    true => (button.cursor_pointer()).hover(move |button| button.bg(colors.hover)),
                    false => button.opacity(0.35),
                })
                .child(icon(source, 16., tint))
        };
        let stopped = state == State::Stopped;
        let running = state == State::Running;
        // Riprendi e Pausa non servono mai insieme.
        let first = match running {
            true => tool("run.pause", icons::PAUSE, true, colors.text).on_click(cx.listener(
                |this, _, _, cx| this.debugger.update(cx, |debugger, cx| debugger.pause(cx)),
            )),
            false => tool("run.resume", icons::RESUME, stopped, colors.added).on_click(
                cx.listener(|this, _, _, cx| {
                    (this.debugger).update(cx, |debugger, cx| debugger.resume("continue", cx))
                }),
            ),
        };
        let steps = [
            ("run.step-over", icons::STEP_OVER, "next"),
            ("run.step-into", icons::STEP_INTO, "stepIn"),
            ("run.step-out", icons::STEP_OUT, "stepOut"),
        ];
        let steps = steps.map(|(id, source, command)| {
            tool(id, source, stopped, colors.text).on_click(cx.listener(move |this, _, _, cx| {
                (this.debugger).update(cx, |debugger, cx| debugger.resume(command, cx))
            }))
        });
        let active = state != State::Idle;
        let stop =
            tool("run.stop", icons::STOP, active, colors.error).on_click(cx.listener(
                |this, _, _, cx| this.debugger.update(cx, |debugger, cx| debugger.stop(cx)),
            ));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .map(|tools| match self.vertical {
                true => tools.px_2(),
                false => tools.flex_col().w(px(34.)),
            })
            .child(first)
            .children(steps)
            .child(stop)
    }

    fn threads(&self, session: &Session, cx: &Context<Self>) -> Option<AnyElement> {
        if session.threads.len() < 2 {
            return None;
        }
        let colors = theme::colors(cx);
        let (shown, missing) = session.shown_threads();
        let threads = shown.into_iter().map(|thread| {
            let id = thread.id;
            div()
                .id(SharedString::from(format!("debug-thread-{id}")))
                .debug_selector(|| format!("debug-thread-{id}"))
                .flex_none()
                .px_2()
                .rounded(px(4.))
                .cursor_pointer()
                .when(session.thread == Some(id), |tab| tab.bg(colors.pressed()))
                .hover(move |tab| tab.bg(colors.hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    (this.debugger).update(cx, |debugger, cx| debugger.select_thread(id, cx))
                }))
                .child(thread.name.clone())
        });
        let threads: Vec<_> = threads.collect();
        let threads = div()
            .id("debug-threads")
            .flex()
            .flex_none()
            .gap_1()
            .pb_1()
            .overflow_x_scroll()
            .children(threads)
            .when(missing > 0, |threads| {
                let text = match missing {
                    1 => "e un altro".to_owned(),
                    _ => format!("e altri {missing}"),
                };
                let text = div()
                    .flex_none()
                    .px_2()
                    .text_color(colors.muted)
                    .child(text);
                threads.child(text.debug_selector(|| "debug-threads-missing".into()))
            });
        Some(threads.into_any_element())
    }

    fn stack(&self, session: &Session, cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(self.threads(session, cx))
            .child(
                uniform_list(
                    "debug-frames",
                    session.frames.len() + usize::from(session.has_more_frames),
                    cx.processor(|this, range, _, cx| this.frames(range, cx)),
                )
                .flex_1()
                .min_h_0(),
            )
            .child(self.breakpoints(true, cx))
    }

    fn frames(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = theme::colors(cx);
        let debugger = self.debugger.read(cx);
        let Some(session) = debugger.session() else {
            return Vec::new();
        };
        let line = || div().h(px(22.)).w_full().px_2().truncate();
        let row = |index: usize| {
            let Some(frame) = session.frames.get(index) else {
                let text = format!("Mostrati i primi {index}");
                let last = line().text_color(colors.muted).child(text);
                return last.into_any_element();
            };
            let place = frame.place.as_ref().map(|(path, line)| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                format!("  {name}:{}", line + 1)
            });
            line()
                .id(("debug-frame", index))
                .debug_selector(|| format!("debug-frame-{index}"))
                .flex()
                .cursor_pointer()
                .when(session.frame == Some(index), |row| row.bg(colors.selection))
                .when(frame.place.is_none(), |row| row.text_color(colors.muted))
                .hover(move |row| row.bg(colors.hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    (this.debugger).update(cx, |debugger, cx| debugger.select_frame(index, cx))
                }))
                .child(frame.name.clone())
                .child(div().text_color(colors.muted).children(place))
                .into_any_element()
        };
        range.map(row).collect()
    }

    fn rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = theme::colors(cx);
        let font = cx.global::<Settings>().editor_font().to_owned();
        let rows = self
            .debugger
            .read(cx)
            .rows()
            .get(range)
            .unwrap_or_default()
            .iter();
        let rows = rows.map(|row| {
            let id = row.id;
            let opens = row.has_children();
            let chevron = match row.open {
                true => icons::CHEVRON_DOWN,
                false => icons::CHEVRON_RIGHT,
            };
            let name = SharedString::from(row.name.clone());
            let separator = !row.name.is_empty() && !row.value.is_empty();
            let value = match (row.failed, row.name.is_empty()) {
                (true, _) => colors.error,
                (false, true) => colors.muted,
                (false, false) => colors.string,
            };
            div()
                .id(("debug-row", id))
                .debug_selector(|| format!("debug-row-{}", row.name))
                .flex()
                .items_center()
                .h(px(22.))
                .w_full()
                .pl(px(8. + 14. * row.depth as f32))
                .pr_2()
                .font_family(font.clone())
                .on_mouse_down(
                    MouseButton::Right,
                    move |event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        let position = event.position;
                        window.dispatch_action(Box::new(VariableMenu { position, row: id }), cx);
                    },
                )
                .when(!row.kind.is_empty(), |line| {
                    line.tooltip(hint(row.kind.clone()))
                })
                .when(opens, |line| {
                    line.cursor_pointer()
                        .hover(move |line| line.bg(colors.hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            (this.debugger).update(cx, |debugger, cx| debugger.toggle_row(id, cx))
                        }))
                })
                .child(
                    div()
                        .flex_none()
                        .w(px(16.))
                        .when(opens, |arrow| arrow.child(icon(chevron, 12., colors.muted))),
                )
                .child(div().flex_none().child(name))
                .when(separator, |line| {
                    line.child(div().flex_none().text_color(colors.muted).child(" = "))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(value)
                        .child(row.value.clone()),
                )
                .when(row.watched, |line| {
                    let unwatch = WatchExpression {
                        expression: row.name.clone(),
                        watched: false,
                    };
                    let button = icon_button("unwatch", icons::CLOSE, colors.muted, 18., colors)
                        .debug_selector(|| format!("debug-unwatch-{}", row.name))
                        .tooltip(hint("Non osservare più".into()))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            window.dispatch_action(Box::new(unwatch.clone()), cx);
                        });
                    line.child(button)
                })
                .into_any_element()
        });
        rows.collect()
    }

    fn variables(
        &self,
        count: usize,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        let line_height = cx.global::<Settings>().preferences().editor_line_height();
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .child(div().flex_none().text_color(colors.muted).child("Valuta"))
                    .child(
                        field(&self.input, colors, window, cx)
                            .debug_selector(|| "debug-input".into())
                            .flex_1()
                            .min_w_0()
                            .h(line_height + px(6.)),
                    )
                    .child(
                        icon_button("debug-watch", icons::PLUS, colors.text, 22., colors)
                            .debug_selector(|| "debug-watch".into())
                            .tooltip(hint(match cfg!(target_os = "macos") {
                                true => "Osserva questa espressione (Cmd+Invio)".into(),
                                false => "Osserva questa espressione (Ctrl+Invio)".into(),
                            }))
                            .on_click(cx.listener(|this, _, _, cx| this.watch(cx))),
                    )
                    .capture_action(cx.listener(Self::evaluate)),
            )
            .child(
                uniform_list(
                    "debug-rows",
                    count,
                    cx.processor(|this, range, _, cx| this.rows(range, cx)),
                )
                .flex_1()
                .min_h_0(),
            )
    }
}

fn status(debugger: &Debugger, colors: Colors) -> impl IntoElement + use<> {
    let text = match (debugger.state(), debugger.session()) {
        (State::Idle, _) => "Nessun programma in debug".to_owned(),
        (State::Starting, None) => {
            let waiting = debugger.waiting();
            waiting.unwrap_or("Cerco il debugger…").to_owned()
        }
        (State::Starting, Some(_)) => "Avvio…".to_owned(),
        (State::Stopped, Some(session)) => session.reason.clone(),
        (State::Running | State::Stopped, _) => "In esecuzione".to_owned(),
    };
    div()
        .debug_selector(|| "debug-status".into())
        .flex_none()
        .px_2()
        .pb_1()
        .truncate()
        .text_color(colors.muted)
        .child(text)
}

impl Render for DebugPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let vertical = self.vertical;
        let debugger = self.debugger.read(cx);
        let (state, session) = (debugger.state(), debugger.session());
        let count = debugger.rows().len();
        let stack = match session {
            Some(session) => self.stack(session, cx).into_any_element(),
            None => self.breakpoints(false, cx),
        };
        let status = status(debugger, colors);
        let part = move || {
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .when(!vertical, |part| part.border_l_1())
                .when(vertical, |part| part.border_t_1())
                .border_color(colors.outline())
        };
        div()
            .size_full()
            .flex()
            .when(vertical, |panel| panel.flex_col())
            .on_key_down(cx.listener(Self::key_down))
            .child(self.tools(state, cx))
            .child(
                part()
                    .flex()
                    .flex_col()
                    .child(status)
                    .child(div().flex_1().min_h_0().child(stack)),
            )
            .child(part().child(self.variables(count, window, cx)))
            .child(part().child(self.output.clone()))
    }
}
