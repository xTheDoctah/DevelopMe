//! I breakpoint del progetto nel pannello Debug, anche senza una sessione.

use std::{ops::Range, path::PathBuf};

use gpui::{AnyElement, Context, MouseButton, MouseDownEvent, div, prelude::*, px, uniform_list};

use super::DebugPanel;
use crate::{
    breakpoints::Breakpoint,
    commands::{BreakpointAction, BreakpointCommand, BreakpointMenu},
    docks::hint,
    icons::{self, icon},
    settings::Settings,
    theme,
};

const ROW: f32 = 22.;
/// Quanti vederne insieme sotto lo stack: gli altri si raggiungono scorrendo.
const MOST_BELOW: usize = 4;

struct Listed {
    path: PathBuf,
    breakpoint: Breakpoint,
    problem: Option<String>,
}

impl DebugPanel {
    /// Tutto lo spazio, oppure solo ciò che serve se sopra c'è lo stack.
    pub(super) fn breakpoints(&self, below: bool, cx: &Context<Self>) -> AnyElement {
        let colors = theme::colors(cx);
        let breakpoints = self.debugger.read(cx).breakpoints().read(cx);
        let count: usize = breakpoints.files().values().map(Vec::len).sum();
        if count == 0 {
            let text = "Nessun breakpoint: si mettono con un clic a sinistra dei numeri di riga";
            return div()
                .px_2()
                .text_color(colors.muted)
                .when(!below, |empty| empty.child(text))
                .into_any_element();
        }
        let list = uniform_list(
            "debug-breakpoints",
            count,
            cx.processor(|this, range, _, cx| this.breakpoint_rows(range, cx)),
        );
        div()
            .map(|part| match below {
                true => part
                    .flex_none()
                    .h(px(ROW * count.min(MOST_BELOW) as f32 + 1.))
                    .border_t_1()
                    .border_color(colors.outline()),
                false => part.size_full(),
            })
            .child(list.size_full())
            .into_any_element()
    }

    fn breakpoint_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let debugger = self.debugger.read(cx);
        let breakpoints = debugger.breakpoints().read(cx);
        let listed = breakpoints.files().iter().flat_map(|(path, found)| {
            let problems = match debugger.session() {
                Some(session) => session.problems(path, found),
                None => vec![None; found.len()],
            };
            found
                .iter()
                .zip(problems)
                .map(|(breakpoint, problem)| Listed {
                    path: path.clone(),
                    breakpoint: breakpoint.clone(),
                    problem,
                })
        });
        let listed: Vec<_> = listed
            .enumerate()
            .skip(range.start)
            .take(range.len())
            .collect();
        let rows = listed.into_iter();
        rows.map(|(index, listed)| self.breakpoint_row(index, listed, cx))
            .collect()
    }

    fn breakpoint_row(&self, index: usize, listed: Listed, cx: &Context<Self>) -> AnyElement {
        let colors = theme::colors(cx);
        let font = cx.global::<Settings>().editor_font().to_owned();
        let Listed {
            path,
            breakpoint,
            problem,
        } = listed;
        let (line, enabled) = (breakpoint.line, breakpoint.enabled);
        let command = |action| BreakpointCommand {
            action,
            path: path.clone(),
            line,
        };
        let (go, toggle, remove) = (
            command(BreakpointAction::Go),
            command(BreakpointAction::ToggleEnabled),
            command(BreakpointAction::Toggle),
        );
        let problem = problem.map(|reason| match reason.as_str() {
            "" => "il debugger non lo ha accettato".to_owned(),
            _ => reason,
        });
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let mut explanation = format!("{}:{}", path.display(), line + 1);
        if let Some(condition) = &breakpoint.condition {
            explanation += &format!("\nSe {condition}");
        }
        if let Some(problem) = &problem {
            explanation += &format!("\nNon funziona: {problem}");
        }
        if !enabled {
            explanation += "\nDisattivato";
        }
        let dot = div()
            .size(px(10.))
            .rounded_full()
            .border_1()
            .border_color(colors.error)
            .when(enabled, |dot| dot.bg(colors.error));
        let menu = path.clone();
        div()
            .id(("debug-breakpoint", index))
            .debug_selector(|| format!("debug-breakpoint-{index}"))
            .flex()
            .items_center()
            .gap_1()
            .h(px(ROW))
            .w_full()
            .px_2()
            .cursor_pointer()
            .hover(move |row| row.bg(colors.hover))
            .tooltip(hint(explanation))
            .on_click(move |_, window, cx| window.dispatch_action(Box::new(go.clone()), cx))
            .on_mouse_down(
                MouseButton::Right,
                move |event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let menu = BreakpointMenu {
                        position: event.position,
                        path: menu.clone(),
                        line,
                    };
                    window.dispatch_action(Box::new(menu), cx);
                },
            )
            .child(
                div()
                    .id("enabled")
                    .debug_selector(|| format!("debug-breakpoint-enabled-{index}"))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(18.))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        window.dispatch_action(Box::new(toggle.clone()), cx);
                    })
                    .child(dot),
            )
            .child(
                div()
                    .flex_none()
                    .when(!enabled, |name| name.text_color(colors.muted))
                    .child(format!("{name}:{}", line + 1)),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .children(breakpoint.condition.map(|condition| {
                        div()
                            .flex_initial()
                            .min_w_0()
                            .truncate()
                            .font_family(font)
                            .text_color(colors.muted)
                            .child(format!("se {condition}"))
                    }))
                    .children(problem.map(|problem| {
                        div()
                            .debug_selector(|| format!("debug-rejected-{index}"))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(colors.error)
                            .child(problem)
                    })),
            )
            .child(
                div()
                    .id("remove")
                    .debug_selector(|| format!("debug-breakpoint-remove-{index}"))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(18.))
                    .rounded(px(4.))
                    .hover(move |button| button.bg(colors.pressed()))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        window.dispatch_action(Box::new(remove.clone()), cx);
                    })
                    .child(icon(icons::CLOSE, 12., colors.muted)),
            )
            .into_any_element()
    }
}
