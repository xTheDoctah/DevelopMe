//! Un elenco a tendina: una riga con la scelta fatta, che si apre su tutte le altre e, in fondo,
//! su azioni come «Scarica JDK…».

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent,
    Pixels, Point, ScrollHandle, SharedString, Window, anchored, deferred, div, prelude::*, px,
    relative,
};

use crate::{
    theme::{self, Colors},
    widgets::popup,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    pub value: String,
    pub title: SharedString,
    /// Accanto al titolo, meno in vista.
    pub detail: SharedString,
    /// Non è una scelta: si esegue e la scelta resta quella di prima.
    pub action: bool,
    /// Con una linea sopra.
    pub apart: bool,
}

impl Row {
    pub fn choice(
        value: impl Into<String>,
        title: impl Into<SharedString>,
        detail: impl Into<SharedString>,
    ) -> Self {
        Self {
            value: value.into(),
            title: title.into(),
            detail: detail.into(),
            ..Self::default()
        }
    }

    pub fn action(value: &str, title: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            title: title.into(),
            action: true,
            ..Self::default()
        }
    }
}

/// Il valore scelto dall'utente.
pub struct Picked(pub String);

pub struct Dropdown {
    /// Il nome con cui i test trovano la riga e, con il valore in fondo, le voci.
    selector: &'static str,
    pub rows: Vec<Row>,
    selected: usize,
    /// La voce evidenziata, quando è aperto.
    open: Option<usize>,
    pub focus: FocusHandle,
    scroll: ScrollHandle,
    /// Il clic che ha chiuso l'elenco, che se è sulla riga non deve riaprirlo.
    closed_at: Option<Point<Pixels>>,
}

impl EventEmitter<Picked> for Dropdown {}

impl Dropdown {
    pub fn new(selector: &'static str, cx: &mut Context<Self>) -> Self {
        Self {
            selector,
            rows: Vec::new(),
            selected: 0,
            open: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            closed_at: None,
        }
    }

    /// Cambia le voci. Se `value` non c'è, vale la prima.
    pub fn show(&mut self, rows: Vec<Row>, value: &str, cx: &mut Context<Self>) {
        self.selected = rows.iter().position(|row| row.value == value).unwrap_or(0);
        self.rows = rows;
        // Le voci possono cambiare mentre è aperto.
        self.open = self.open.map(|_| self.selected);
        cx.notify();
    }

    pub fn value(&self) -> &str {
        let row = self.rows.get(self.selected).filter(|row| !row.action);
        row.map_or("", |row| &row.value)
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        if !self.rows.is_empty() {
            self.open = Some(self.selected);
            self.scroll.scroll_to_item(self.selected);
            cx.notify();
        }
    }

    fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        self.open = None;
        if let Some(row) = self.rows.get(index) {
            if !row.action {
                self.selected = index;
            }
            cx.emit(Picked(row.value.clone()));
        }
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let step = match key {
            "up" | "left" => -1,
            "down" | "right" => 1,
            _ => 0,
        };
        match (self.open, key) {
            (None, "space") => self.open(cx),
            (None, "down" | "up") if event.keystroke.modifiers.alt => self.open(cx),
            (None, _) if step != 0 => {
                // Senza aprirlo si passa solo tra le scelte, che stanno prima delle azioni.
                let next = self.selected.saturating_add_signed(step);
                let choice = self.rows.get(next).is_some_and(|row| !row.action);
                if choice && next != self.selected {
                    self.pick(next, cx);
                }
            }
            (None, _) => return,
            (Some(_), "escape") => self.open = None,
            (Some(_), "tab") => {
                self.open = None;
                cx.notify();
                return;
            }
            (Some(at), "enter" | "space") => self.pick(at, cx),
            (Some(at), _) => {
                let last = self.rows.len().saturating_sub(1);
                let next = match key {
                    "home" => 0,
                    "end" => last,
                    "pageup" => at.saturating_sub(8),
                    "pagedown" => (at + 8).min(last),
                    _ => at.saturating_add_signed(step).min(last),
                };
                self.open = Some(next);
                self.scroll.scroll_to_item(next);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn list(&self, highlighted: usize, colors: Colors, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows.iter().enumerate().map(|(index, row)| {
            let selector = format!("{}-{}", self.selector, row.value);
            // La linea fa parte della voce: così le posizioni restano quelle delle voci.
            div()
                .flex_none()
                .when(row.apart, |row| {
                    row.mt_1()
                        .pt_1()
                        .border_t_1()
                        .border_color(colors.outline())
                })
                .child(
                    div()
                        .id(("row", index))
                        .debug_selector(|| selector)
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .h(px(26.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .map(|line| match index == highlighted {
                            true => line.bg(colors.selection),
                            false => line.hover(move |line| line.bg(colors.hover)),
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.pick(index, cx)))
                        .child(
                            div()
                                .flex_none()
                                .w(px(12.))
                                .when(index == self.selected && !row.action, |mark| {
                                    mark.child("✓")
                                }),
                        )
                        .child(div().flex_none().child(row.title.clone()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(colors.muted)
                                .child(row.detail.clone()),
                        ),
                )
        });
        let rows: Vec<_> = rows.collect();
        popup(colors)
            .id("list")
            .occlude()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .w(px(480.))
            .max_w(relative(0.9))
            .max_h(px(260.))
            .p_1()
            .overflow_y_scroll()
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                this.closed_at = Some(event.position);
                this.open = None;
                cx.notify();
            }))
            .children(rows)
    }
}

impl Focusable for Dropdown {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Dropdown {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let focused = self.focus.is_focused(window);
        if !focused {
            self.open = None;
        }
        let row = self.rows.get(self.selected).filter(|row| !row.action);
        let (title, detail) = row
            .map(|row| (row.title.clone(), row.detail.clone()))
            .unwrap_or_default();
        let selector = self.selector;
        let list = self.open.map(|at| {
            div().absolute().top_full().left_0().child(
                deferred(
                    anchored()
                        .snap_to_window_with_margin(px(8.))
                        .child(self.list(at, colors, cx)),
                )
                .with_priority(2),
            )
        });
        div()
            .relative()
            .w_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .child(
                div()
                    .id("value")
                    .debug_selector(|| selector.into())
                    .flex()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .h(px(28.))
                    .px_2()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(match focused {
                        true => colors.accent,
                        false => colors.outline(),
                    })
                    .bg(colors.background)
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            window.focus(&this.focus, cx);
                            if this.closed_at.take() != Some(event.position) {
                                this.open(cx);
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(div().flex_none().max_w_full().truncate().child(title))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(colors.muted)
                            .child(detail),
                    )
                    .child(div().flex_none().text_color(colors.muted).child("▾")),
            )
            .children(list)
    }
}
