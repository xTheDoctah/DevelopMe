//! Elementi comuni a pannelli e finestre: pulsanti, caselle, campi di testo.

use gpui::{
    App, Div, ElementId, Entity, Rgba, SharedString, Stateful, Window, div, prelude::*, px,
    transparent_black,
};

use crate::{
    editor::Editor,
    icons::{self, icon},
    theme::Colors,
};

/// gpui accetta un solo stile per il passaggio del mouse: lo aggiunge chi chiama.
fn plain_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    colors: Colors,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(26.))
        .px_3()
        .rounded(px(4.))
        .border_1()
        .border_color(colors.outline())
        .cursor_pointer()
        .child(label.into())
}

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    colors: Colors,
) -> Stateful<Div> {
    plain_button(id, label, colors).hover(move |button| button.bg(colors.hover))
}

/// Il pulsante dell'azione principale.
pub fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    colors: Colors,
) -> Stateful<Div> {
    plain_button(id, label, colors)
        .bg(colors.accent)
        .border_color(transparent_black())
        .text_color(colors.on_accent())
        .hover(move |button| button.bg(colors.accent).opacity(0.85))
}

/// Un quadrato con un'icona, senza bordo.
pub fn icon_button(
    id: impl Into<ElementId>,
    source: &str,
    tint: Rgba,
    size: f32,
    colors: Colors,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(size / 5.))
        .cursor_pointer()
        .hover(move |button| button.bg(colors.pressed()))
        .child(icon(source, 16., tint))
}

pub fn checkbox(id: impl Into<ElementId>, checked: bool, colors: Colors) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded(px(3.))
        .border_1()
        .border_color(colors.muted)
        .cursor_pointer()
        .when(checked, |checkbox| {
            checkbox
                .bg(colors.accent)
                .border_color(colors.accent)
                .child(icon(icons::CHECK, 14., colors.on_accent()))
        })
}

/// Una scelta tra poche alternative tutte in vista: quella attiva ha il pallino pieno.
pub fn radio(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    colors: Colors,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .h(px(24.))
        .cursor_pointer()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(16.))
                .rounded_full()
                .border_1()
                .border_color(if selected {
                    colors.accent
                } else {
                    colors.muted
                })
                .when(selected, |circle| {
                    circle.child(div().size(px(8.)).rounded_full().bg(colors.accent))
                }),
        )
        .child(label.into())
}

/// Il riquadro di un campo di testo, con il bordo acceso quando ha il cursore.
/// L'altezza la decide chi lo usa.
pub fn field(editor: &Entity<Editor>, colors: Colors, window: &Window, cx: &App) -> Div {
    let focused = editor.read(cx).focus.is_focused(window);
    div()
        .p(px(2.))
        .rounded(px(4.))
        .border_1()
        .border_color(if focused {
            colors.accent
        } else {
            colors.outline()
        })
        .bg(colors.background)
        .child(editor.clone())
}

/// Lo sfondo di menu e finestre sovrapposte.
pub fn popup(colors: Colors) -> Div {
    div()
        .rounded(px(8.))
        .border_1()
        .border_color(colors.outline())
        .bg(colors.panel)
        .shadow_lg()
}
