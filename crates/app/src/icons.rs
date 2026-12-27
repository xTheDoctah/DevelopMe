//! Icone SVG incluse. Prendono il colore del testo.

use std::path::Path;

use gpui::{Hsla, IntoElement, Rgba, Styled, px, rgba, svg};

use crate::theme::Colors;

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
pub const PLUS: &str = icon!("M8 3.2v9.6", "M3.2 8h9.6");
pub const TERMINAL: &str = icon!(
    "M1.8 2.8h12.4v10.4H1.8z",
    "M4.3 6l2.2 2-2.2 2",
    "M8.3 10.3h3"
);
pub const PLAY: &str = icon!("M4.5 2.8v10.4L13 8z");
pub const STOP: &str = icon!("M3.8 3.8h8.4v8.4H3.8z");
pub const RERUN: &str = icon!("M13 8a5 5 0 1 1-1.6-3.7", "M13.2 1.8v3h-3");
pub const EDIT: &str = icon!("M2.6 13.4l.7-3L10.9 2.8l2.3 2.3-7.6 7.6z");
pub const MORE: &str = icon!("M8 3.5v.01", "M8 8v.01", "M8 12.5v.01");
pub const BRANCH: &str = icon!(
    "M6.2 3.6a1.7 1.7 0 1 1-3.4 0a1.7 1.7 0 0 1 3.4 0z",
    "M6.2 12.4a1.7 1.7 0 1 1-3.4 0a1.7 1.7 0 0 1 3.4 0z",
    "M13.2 5.2a1.7 1.7 0 1 1-3.4 0a1.7 1.7 0 0 1 3.4 0z",
    "M4.5 5.3v5.4",
    "M11.5 6.9c0 2.6-7 1.2-7 3.8"
);
pub const GITHUB: &str = icon!(
    "M6 14v-2.2c-2.5.6-3-1.2-3.8-1.5",
    "M10 14v-2.4c0-.7-.1-1-.4-1.4 2-.2 3.7-1 3.7-3.9a3 3 0 0 0-.8-2.1c.1-.4.3-1.1-.1-2 0 0-.8-.2-2.4.9a8 8 0 0 0-4 0C4.4 2 3.6 2.2 3.6 2.2c-.4.9-.2 1.6-.1 2a3 3 0 0 0-.8 2.1c0 2.9 1.7 3.7 3.7 3.9-.3.3-.4.8-.4 1.6"
);
pub const GITLAB: &str = icon!(
    "M8 14L1.8 9.3 3.7 2.5l1.8 4.3h5l1.8-4.3 1.9 6.8z",
    "M5.5 6.8L8 14l2.5-7.2"
);
/// Per i plugin che non ne hanno una.
pub const PLUGIN: &str = icon!(
    "M8 1.8l5.4 3.1v6.2L8 14.2l-5.4-3.1V4.9z",
    "M2.6 4.9L8 8l5.4-3.1",
    "M8 8v6.2"
);

pub const CHEVRON_RIGHT: &str = icon!("M6 3.8L10.2 8 6 12.2");
pub const CHEVRON_DOWN: &str = icon!("M3.8 6L8 10.2 12.2 6");
pub const CLOSE: &str = icon!("M4 4l8 8", "M12 4l-8 8");
pub const MINIMIZE: &str = icon!("M3.5 8h9");
pub const MAXIMIZE: &str = icon!("M3.8 3.8h8.4v8.4H3.8z");
pub const CHECK: &str = icon!("M3.5 8.3l3 3 6-6.4");
pub const ACCEPT_RIGHT: &str = icon!("M3.5 3.8L7.7 8l-4.2 4.2", "M8.3 3.8L12.5 8l-4.2 4.2");
pub const ACCEPT_LEFT: &str = icon!("M12.5 3.8L8.3 8l4.2 4.2", "M7.7 3.8L3.5 8l4.2 4.2");
pub const COPY: &str = icon!("M5.8 5.8h7.4v7.4H5.8z", "M10.2 5.8V2.8H2.8v7.4h3");
pub const UP: &str = icon!("M8 13V3", "M4 7l4-4 4 4");
pub const DOWN: &str = icon!("M8 3v10", "M4 9l4 4 4-4");
pub const SEARCH: &str = icon!(
    "M11.4 6.9a4.5 4.5 0 1 1-9 0a4.5 4.5 0 0 1 9 0z",
    "M10.2 10.2l3.6 3.6"
);
pub const SETTINGS: &str = icon!(
    "M8 1.6l5.5 3.2v6.4L8 14.4l-5.5-3.2V4.8z",
    "M10.2 8a2.2 2.2 0 1 1-4.4 0a2.2 2.2 0 0 1 4.4 0z"
);

const TEXT: &str = icon!("M3 3h10", "M3 6.3h10", "M3 9.7h10", "M3 13h6");
const CODE: &str = icon!(
    "M4.8 4.5L1.5 8l3.3 3.5",
    "M11.2 4.5L14.5 8l-3.3 3.5",
    "M9.3 3L6.7 13"
);
const BRACES: &str = icon!(
    "M6 2.5c-2 0-2 1-2 2.5s0 2.5-1.7 3C4 8.5 4 9.5 4 11s0 2.5 2 2.5",
    "M10 2.5c2 0 2 1 2 2.5s0 2.5 1.7 3C12 8.5 12 9.5 12 11s0 2.5-2 2.5"
);
const CLASS: &str = icon!(
    "M14 8a6 6 0 1 1-12 0a6 6 0 0 1 12 0z",
    "M9.9 6.2a2.5 2.5 0 1 0 0 3.6"
);
const MARKDOWN: &str = icon!(
    "M1.5 12V4.5L5 8.5l3.5-4V12",
    "M12.4 4.5V12",
    "M10.4 9.9l2 2.1 2-2.1"
);
const IMAGE: &str = icon!(
    "M2 3h12v10H2z",
    "M2 11.2l3.5-3.6 3 3 2-2 3.5 3.2",
    "M10.6 5.8h.01"
);
const IGNORED: &str = icon!(
    "M13.5 8a5.5 5.5 0 1 1-11 0a5.5 5.5 0 0 1 11 0z",
    "M4.2 4.2l7.6 7.6"
);

/// Icona e colore di un file, secondo il nome.
pub fn file_icon(path: &Path, colors: Colors) -> (&'static str, Rgba) {
    let pick = |dark, light| rgba(if colors.is_dark() { dark } else { light });
    let blue = pick(0x548af7ff, 0x3574f0ff);
    let green = pick(0x5fad65ff, 0x208a3cff);
    let orange = pick(0xc77d55ff, 0xc2570cff);
    let yellow = pick(0xd6ae58ff, 0xa46704ff);
    let purple = pick(0xa571e6ff, 0x834df0ff);

    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name.starts_with(".git") || name == ".dockerignore" {
        return (IGNORED, colors.muted);
    }
    if name == ".devme" {
        return (SETTINGS, blue);
    }
    if name == "Dockerfile" {
        return (CODE, blue);
    }
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    match extension.to_lowercase().as_str() {
        "rs" => (CODE, orange),
        "java" | "cs" => (CLASS, blue),
        "kt" | "kts" | "gradle" | "groovy" | "scala" => (CLASS, purple),
        "py" | "ts" | "tsx" | "mts" | "cts" | "c" | "h" | "cc" | "cpp" | "hpp" | "go" | "swift"
        | "dart" => (CODE, blue),
        "js" | "jsx" | "mjs" | "cjs" => (CODE, yellow),
        "html" | "htm" | "xml" | "vue" | "svelte" => (CODE, orange),
        "css" | "scss" | "less" | "php" => (CODE, purple),
        "rb" => (CODE, colors.error),
        "json" | "yaml" | "yml" | "toml" => (BRACES, yellow),
        "md" | "markdown" => (MARKDOWN, blue),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp" => (IMAGE, green),
        "sh" | "bash" | "zsh" | "fish" | "bat" | "cmd" | "ps1" => (TERMINAL, green),
        _ => (TEXT, colors.muted),
    }
}

pub fn icon(source: &str, size: f32, color: impl Into<Hsla>) -> impl IntoElement {
    svg()
        .data(source.as_bytes())
        .flex_none()
        .size(px(size))
        .text_color(color.into())
}
