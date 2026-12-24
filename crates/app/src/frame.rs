//! Cornice della finestra dove il sistema non la fornisce, come GNOME su Wayland.

use gpui::{
    AnyElement, App, CursorStyle, Decorations, MouseButton, ResizeEdge, SharedString, Window, div,
    prelude::*, px,
};

use crate::theme;

pub fn needs_frame(window: &Window) -> bool {
    matches!(window.window_decorations(), Decorations::Client { .. })
}

/// `on_close` decide se chiudere: possono esserci modifiche non salvate.
pub fn title_bar(
    title: SharedString,
    window: &Window,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let controls = window.window_controls();
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(36.))
        .px_2()
        .bg(theme::panel())
        .border_b_1()
        .border_color(theme::border())
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count == 2 {
                window.zoom_window();
            } else {
                window.start_window_move();
            }
        })
        .child(div().flex_1().min_w_0().px_2().truncate().child(title))
        .when(controls.minimize, |bar| {
            bar.child(button("minimize", "–", |window, _| {
                window.minimize_window()
            }))
        })
        .when(controls.maximize, |bar| {
            bar.child(button("maximize", "□", |window, _| window.zoom_window()))
        })
        .child(button("close", "×", on_close))
}

fn button(
    id: &'static str,
    label: &'static str,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded_md()
        .hover(|button| button.bg(theme::hover()))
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
