//! Icone SVG incluse. Prendono il colore del testo.

use gpui::{Hsla, IntoElement, Styled, px, svg};

macro_rules! icon {
    ($($path:literal),+) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" "#,
            r#"fill="none" stroke="black" stroke-width="1.3" stroke-linecap="round" "#,
            r#"stroke-linejoin="round">"#,
            $(r#"<path d=""#, $path, r#""/>"#,)+
            "</svg>"
        )
    };
}

pub const PROJECT: &str = icon!("M1.8 12.7V3.3h4.4l1.5 1.9h6.5v7.5z");
pub const RUN_PANEL: &str = icon!(
    "M1.8 2.8h12.4v10.4H1.8z",
    "M4.3 6l2.2 2-2.2 2",
    "M8.3 10.3h3"
);
pub const PLAY: &str = icon!("M4.5 2.8v10.4L13 8z");
pub const STOP: &str = icon!("M3.8 3.8h8.4v8.4H3.8z");
pub const RERUN: &str = icon!("M13 8a5 5 0 1 1-1.6-3.7", "M13.2 1.8v3h-3");
pub const EDIT: &str = icon!("M2.6 13.4l.7-3L10.9 2.8l2.3 2.3-7.6 7.6z");
/// Per i plugin che non ne hanno una.
pub const PLUGIN: &str = icon!(
    "M8 1.8l5.4 3.1v6.2L8 14.2l-5.4-3.1V4.9z",
    "M2.6 4.9L8 8l5.4-3.1",
    "M8 8v6.2"
);

pub fn icon(source: &str, size: f32, color: impl Into<Hsla>) -> impl IntoElement {
    svg()
        .data(source.as_bytes())
        .flex_none()
        .size(px(size))
        .text_color(color.into())
}
