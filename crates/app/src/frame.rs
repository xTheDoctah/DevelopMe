//! Cornice della finestra dove il sistema non la fornisce, come GNOME su Wayland.

use gpui::{
    AnyElement, App, CursorStyle, Decorations, MouseButton, ResizeEdge, Window, div, prelude::*, px,
};

use crate::{icons, theme::Colors, widgets::icon_button};

pub fn needs_frame(window: &Window) -> bool {
    matches!(window.window_decorations(), Decorations::Client { .. })
}

/// Zona vuota della barra in alto, per trascinare la finestra.
pub fn drag_area() -> impl IntoElement {
    div()
        .flex_1()
        .min_w(px(40.))
        .h_full()
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count == 2 {
                window.zoom_window();
            } else {
                window.start_window_move();
            }
        })
}

/// I pulsanti della finestra.
/// `on_close` decide se chiudere: possono esserci modifiche non salvate.
pub fn controls(
    window: &Window,
    colors: Colors,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let controls = window.window_controls();
    let button = |id: &'static str, source| icon_button(id, source, colors.text, 30., colors);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .when(controls.minimize, |bar| {
            bar.child(
                button("minimize", icons::MINIMIZE)
                    .on_click(|_, window, _| window.minimize_window()),
            )
        })
        .when(controls.maximize, |bar| {
            bar.child(
                button("maximize", icons::MAXIMIZE).on_click(|_, window, _| window.zoom_window()),
            )
        })
        .child(button("close", icons::CLOSE).on_click(move |_, window, cx| on_close(window, cx)))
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
