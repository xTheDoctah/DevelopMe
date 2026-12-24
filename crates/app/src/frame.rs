//! Cornice della finestra dove il sistema non la fornisce, come GNOME su Wayland.

use gpui::{
    AnyElement, App, CursorStyle, Decorations, MouseButton, ResizeEdge, Rgba, SharedString, Window,
    div, prelude::*, px,
};

use crate::theme::Colors;

pub fn needs_frame(window: &Window) -> bool {
    matches!(window.window_decorations(), Decorations::Client { .. })
}

/// Zona trascinabile con il titolo, seguita dai pulsanti della finestra.
/// `on_close` decide se chiudere: possono esserci modifiche non salvate.
pub fn title(
    title: SharedString,
    window: &Window,
    colors: Colors,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let controls = window.window_controls();
    let hover = colors.hover;
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count == 2 {
                window.zoom_window();
            } else {
                window.start_window_move();
            }
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px_4()
                .truncate()
                .text_color(colors.muted)
                .child(title),
        )
        .when(controls.minimize, |bar| {
            bar.child(button("minimize", "–", hover, |window, _| {
                window.minimize_window()
            }))
        })
        .when(controls.maximize, |bar| {
            bar.child(button("maximize", "□", hover, |window, _| {
                window.zoom_window()
            }))
        })
        .child(button("close", "×", hover, on_close))
}

fn button(
    id: &'static str,
    label: &'static str,
    hover: Rgba,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded_md()
        .hover(move |button| button.bg(hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(label)
}

/// Strisce invisibili sui bordi per ridimensionare la finestra.
pub fn resize_handles(window: &Window) -> Vec<AnyElement> {
    if window.is_maximized() || window.is_fullscreen() {
        return Vec::new();
    }
    let thickness = px(5.);
    let corner = px(12.);
    let strip = || div().absolute().occlude();
    [
        (
            strip().top_0().left_0().right_0().h(thickness),
            ResizeEdge::Top,
        ),
        (
            strip().bottom_0().left_0().right_0().h(thickness),
            ResizeEdge::Bottom,
        ),
        (
            strip().top_0().bottom_0().left_0().w(thickness),
            ResizeEdge::Left,
        ),
        (
            strip().top_0().bottom_0().right_0().w(thickness),
            ResizeEdge::Right,
        ),
        (
            strip().top_0().left_0().w(corner).h(thickness),
            ResizeEdge::TopLeft,
        ),
        (
            strip().top_0().right_0().w(corner).h(thickness),
            ResizeEdge::TopRight,
        ),
        (
            strip().bottom_0().left_0().w(corner).h(thickness),
            ResizeEdge::BottomLeft,
        ),
        (
            strip().bottom_0().right_0().w(corner).h(thickness),
            ResizeEdge::BottomRight,
        ),
    ]
    .into_iter()
    .map(|(strip, edge)| {
        strip
            .cursor(match edge {
                ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
                ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
                ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
                ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
            })
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(edge);
            })
            .into_any_element()
    })
    .collect()
}
