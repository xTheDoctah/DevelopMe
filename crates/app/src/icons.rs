//! Icone SVG incluse, che un tema può sostituire. Prendono il colore del testo.

use std::{path::Path, sync::Arc};

use gpui::{
    App, DevicePixels, Hsla, IntoElement, RenderOnce, Rgba, Styled, SvgRenderer, SvgSize, Window,
    px, rgba, size, svg,
};

use crate::{new_project::Generator, settings::Settings, theme::Colors};

macro_rules! icon {
    ($($path:literal),*) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" "#,
            r#"fill="none" stroke="black" stroke-width="1.3" stroke-linecap="round" "#,
            r#"stroke-linejoin="round">"#,
            $(r#"<path d=""#, $path, r#""/>"#,)*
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
pub const DEBUG: &str = icon!(
    "M11.2 9a3.2 3.8 0 1 1-6.4 0a3.2 3.8 0 0 1 6.4 0z",
    "M6 5.4a2 2 0 0 1 4 0",
    "M1.8 9h3",
    "M11.2 9h3",
    "M2.6 4.6l2.7 2",
    "M13.4 4.6l-2.7 2",
    "M2.6 13.6l2.7-2",
    "M13.4 13.6l-2.7-2"
);
pub const RESUME: &str = icon!("M3.2 3v10", "M6.2 3v10l7-5z");
pub const PAUSE: &str = icon!("M5.5 3v10", "M10.5 3v10");
pub const STEP_OVER: &str = icon!(
    "M2.5 8.5a5.5 5.5 0 0 1 10.6-1.6",
    "M13.4 3.4v3.7H9.7",
    "M8 12.6v.01"
);
pub const STEP_INTO: &str = icon!("M8 2v7", "M4.8 6L8 9.2 11.2 6", "M8 13v.01");
pub const STEP_OUT: &str = icon!("M8 9.4v-7", "M4.8 5.4L8 2.2l3.2 3.2", "M8 13v.01");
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
/// Il disegno è quello di [`STOP`], ma scritto diversamente: un tema li distingue così.
pub const MAXIMIZE: &str = icon!("M3.8 12.2V3.8h8.4v8.4z");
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

pub const WARNING: &str = icon!("M8 2.2L14.4 13.4H1.6z", "M8 6.4v3.4", "M8 11.6v.01");
pub const INFO: &str = icon!(
    "M14 8a6 6 0 1 1-12 0a6 6 0 0 1 12 0z",
    "M8 7.4v3.6",
    "M8 5v.01"
);

// Linguaggi e framework, richiamati con pochi tratti.
pub const JAVA: &str = icon!(
    "M3 7.2h7.6v3.4a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3z",
    "M10.6 8.2h1a1.7 1.7 0 0 1 0 3.4h-1.1",
    "M5.4 2c-1 1.2 1 1.8 0 3",
    "M8.2 2c-1 1.2 1 1.8 0 3"
);
pub const PYTHON: &str = icon!(
    "M8 4.8H3.6c-1.2 0-1.9 1-1.9 2.6s.7 2.8 1.9 2.8h1.2V9.6c0-1 .7-1.6 1.6-1.6h3c.9 0 1.6-.7 1.6-1.6V3.6c0-1.2-1.2-1.9-3-1.9s-3 .7-3 1.9v1.2",
    "M8 11.2h4.4c1.2 0 1.9-1 1.9-2.6s-.7-2.8-1.9-2.8h-1.2",
    "M5 10.2v2.2c0 1.2 1.2 1.9 3 1.9s3-.7 3-1.9v-1.2"
);
pub const JAVASCRIPT: &str = icon!(
    "M2 2h12v12H2z",
    "M7 7v3.7a1.4 1.4 0 0 1-2.7.4",
    "M12 7.8c-.8-1.2-2.8-.9-2.7.4c.1 1.4 2.8.8 2.8 2.3c0 1.4-2.2 1.7-3 .4"
);
pub const TYPESCRIPT: &str = icon!(
    "M2 2h12v12H2z",
    "M3.9 7h3.8",
    "M5.8 7v5",
    "M12 7.8c-.8-1.2-2.8-.9-2.7.4c.1 1.4 2.8.8 2.8 2.3c0 1.4-2.2 1.7-3 .4"
);
pub const RUST: &str = icon!(
    "M13 8a5 5 0 1 1-10 0a5 5 0 0 1 10 0z",
    "M8 1.4V3M8 13v1.6M1.4 8H3M13 8h1.6M3.3 3.3l1.1 1.1M11.6 11.6l1.1 1.1M3.3 12.7l1.1-1.1M11.6 4.4l1.1-1.1",
    "M6.4 10.4V5.8h2a1.3 1.3 0 0 1 0 2.6h-2M8.4 8.4l1.4 2"
);
pub const SPRING: &str = icon!(
    "M13.4 2.2c.9 6-1.5 10.2-6 10.2a4.3 4.3 0 0 1-4.3-4.3c0-4.3 6.3-2.6 10.3-5.9z",
    "M2.4 14c1.8-3 4.4-5.2 7.6-6.4"
);
pub const ANGULAR: &str = icon!(
    "M8 1.5l5.9 2.1-.9 7.5L8 14.5l-5-3.4-.9-7.5z",
    "M5.3 10.6L8 4.5l2.7 6.1",
    "M6.3 8.7h3.4"
);
pub const REACT: &str = icon!(
    "M14.4 8A6.4 2.5 0 1 1 1.6 8A6.4 2.5 0 1 1 14.4 8z",
    "M11.2 13.54A6.4 2.5 60 1 1 4.8 2.46A6.4 2.5 60 1 1 11.2 13.54z",
    "M4.8 13.54A6.4 2.5 -60 1 1 11.2 2.46A6.4 2.5 -60 1 1 4.8 13.54z",
    "M8 8v.01"
);
pub const VUE: &str = icon!("M1.4 2.8h3L8 9l3.6-6.2h3L8 14z", "M6.2 2.8L8 5.9l1.8-3.1");
pub const SVELTE: &str = icon!(
    "M12.3 6.2c.5-3-2.5-4.7-4.7-3.2L4.9 4.8C2.2 6.6 3.9 10 6.8 9.2l3-1.9",
    "M3.7 9.8c-.5 3 2.5 4.7 4.7 3.2l2.7-1.8c2.7-1.8 1-5.2-1.9-4.4l-3 1.9"
);
pub const FASTAPI: &str = icon!(
    "M14.2 8a6.2 6.2 0 1 1-12.4 0a6.2 6.2 0 0 1 12.4 0z",
    "M8.8 4L5.4 8.7h2.4L7.2 12l3.4-4.7H8.2z"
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

/// I nomi con cui un tema indica le icone: non vanno cambiati.
const NAMES: [(&str, &str); 51] = [
    ("folder", PROJECT),
    ("plus", PLUS),
    ("terminal", TERMINAL),
    ("play", PLAY),
    ("stop", STOP),
    ("debug", DEBUG),
    ("resume", RESUME),
    ("pause", PAUSE),
    ("step_over", STEP_OVER),
    ("step_into", STEP_INTO),
    ("step_out", STEP_OUT),
    ("rerun", RERUN),
    ("edit", EDIT),
    ("more", MORE),
    ("branch", BRANCH),
    ("github", GITHUB),
    ("gitlab", GITLAB),
    ("plugin", PLUGIN),
    ("chevron_right", CHEVRON_RIGHT),
    ("chevron_down", CHEVRON_DOWN),
    ("close", CLOSE),
    ("minimize", MINIMIZE),
    ("maximize", MAXIMIZE),
    ("check", CHECK),
    ("accept_right", ACCEPT_RIGHT),
    ("accept_left", ACCEPT_LEFT),
    ("copy", COPY),
    ("up", UP),
    ("down", DOWN),
    ("search", SEARCH),
    ("settings", SETTINGS),
    ("text", TEXT),
    ("code", CODE),
    ("braces", BRACES),
    ("class", CLASS),
    ("markdown", MARKDOWN),
    ("image", IMAGE),
    ("ignored", IGNORED),
    ("warning", WARNING),
    ("info", INFO),
    ("java", JAVA),
    ("python", PYTHON),
    ("javascript", JAVASCRIPT),
    ("typescript", TYPESCRIPT),
    ("rust", RUST),
    ("spring", SPRING),
    ("angular", ANGULAR),
    ("react", REACT),
    ("vue", VUE),
    ("svelte", SVELTE),
    ("fastapi", FASTAPI),
];

/// L'icona inclusa con questo nome.
pub fn by_name(name: &str) -> Option<&'static str> {
    let found = NAMES.iter().find(|(known, _)| *known == name);
    found.map(|(_, source)| *source)
}

/// L'icona scritta in un tema: il nome di una inclusa, un documento SVG o dei tracciati, uno
/// per elemento, nel riquadro 16×16 e con il tratto di quelle incluse.
pub fn parse(parts: &[String]) -> Result<String, String> {
    if let [one] = parts {
        if let Some(source) = by_name(one) {
            return Ok(source.to_owned());
        }
        if one.trim_start().starts_with('<') {
            return visible(one.trim().to_owned());
        }
    }
    let mut source = icon!().trim_end_matches("</svg>").to_owned();
    for path in parts {
        // Così un nome sbagliato si riconosce, e nulla esce dall'attributo.
        let known = |letter: char| "MLHVCSQTAZE".contains(letter.to_ascii_uppercase());
        let allowed = |letter: char| {
            letter.is_ascii_digit() || letter.is_ascii_whitespace() || ".,+-".contains(letter)
        };
        let starts = path.trim_start().starts_with(['M', 'm']);
        if !starts || !path.chars().all(|letter| known(letter) || allowed(letter)) {
            return Err(format!(
                "«{path}» non è il nome di un'icona, un tracciato o un documento SVG"
            ));
        }
        source += &format!(r#"<path d="{path}"/>"#);
    }
    visible(source + "</svg>")
}

/// Rifiuta le icone che non si vedrebbero.
fn visible(source: String) -> Result<String, String> {
    let renderer = SvgRenderer::new(Arc::new(()));
    let side = DevicePixels(16);
    let image = renderer
        .parse_svg(source.as_bytes())
        .and_then(|svg| renderer.render_parsed(&svg, SvgSize::ExactSize(size(side, side))))
        .map_err(|error| format!("SVG non valido: {error}"))?;
    let pixels = image.as_bytes(0).unwrap_or_default();
    match pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0) {
        true => Ok(source),
        false => Err("il disegno è vuoto".into()),
    }
}

/// Icona e colore di un file, secondo il nome e il tema.
pub fn file_icon(path: &Path, cx: &App) -> (String, Rgba) {
    let theme = cx.global::<Settings>().theme();
    let (source, color) = included_file_icon(path, theme.colors);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let chosen = theme.file(&name);
    let chosen_source = chosen.and_then(|file| file.icon.clone());
    (
        chosen_source.unwrap_or_else(|| source.to_owned()),
        chosen.and_then(|file| file.color).unwrap_or(color),
    )
}

/// Icona e colore di una categoria di Nuovo progetto.
pub fn generator_icon(generator: &Generator, colors: Colors) -> (&'static str, Rgba) {
    let pick = |dark, light| rgba(if colors.is_dark() { dark } else { light });
    match generator {
        Generator::Java => (JAVA, pick(0xf0913aff, 0xc2570cff)),
        Generator::Python => (PYTHON, pick(0x5a9fd4ff, 0x306998ff)),
        Generator::JavaScript => (JAVASCRIPT, pick(0xe8d44dff, 0x9a7d00ff)),
        Generator::TypeScript => (TYPESCRIPT, pick(0x5b9be0ff, 0x3178c6ff)),
        Generator::Rust => (RUST, pick(0xdea584ff, 0xa5532bff)),
        Generator::Spring => (SPRING, pick(0x77bc43ff, 0x4f8f22ff)),
        Generator::Angular => (ANGULAR, pick(0xf0506eff, 0xc3002fff)),
        Generator::React => (REACT, pick(0x61dafbff, 0x087ea4ff)),
        Generator::Vue => (VUE, pick(0x42b883ff, 0x2a8a5fff)),
        Generator::Svelte => (SVELTE, pick(0xff6a3dff, 0xd93a00ff)),
        Generator::FastApi => (FASTAPI, pick(0x2bb8a6ff, 0x00796bff)),
        Generator::Empty | Generator::User(_) => (PROJECT, colors.muted),
        Generator::SaveTemplate => (PLUS, colors.muted),
    }
}

fn included_file_icon(path: &Path, colors: Colors) -> (&'static str, Rgba) {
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

/// Un'icona inclusa si può passare così com'è: se il tema la sostituisce, si vede l'altra.
pub fn icon(source: &str, size: f32, color: impl Into<Hsla>) -> Icon {
    Icon {
        source: source.to_owned(),
        size,
        color: color.into(),
    }
}

#[derive(IntoElement)]
pub struct Icon {
    source: String,
    size: f32,
    color: Hsla,
}

impl RenderOnce for Icon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.global::<Settings>().theme();
        svg()
            .data(theme.icon(&self.source).as_bytes())
            .flex_none()
            .size(px(self.size))
            .text_color(self.color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn included_icons_can_be_told_apart() {
        for (index, (name, source)) in NAMES.iter().enumerate() {
            assert!(visible((*source).to_owned()).is_ok(), "{name}");
            for (other, same) in &NAMES[..index] {
                assert!(name != other && source != same, "{name} e {other}");
            }
        }
    }

    #[test]
    fn icons_that_would_not_show_are_refused() {
        let parse = |parts: &[&str]| {
            let parts: Vec<_> = parts.iter().map(|&part| part.to_owned()).collect();
            super::parse(&parts)
        };
        assert_eq!(parse(&["play"]).unwrap(), PLAY);
        assert_eq!(parse(&["M8 3.2v9.6", "M3.2 8h9.6"]).unwrap(), PLUS);
        let circle = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="5"/></svg>"#;
        assert_eq!(parse(&[circle]).unwrap(), circle);
        for wrong in [
            &["plai"][..],
            &[],
            &[""],
            &["M"],
            &["M99 99h1"],
            &["M1 1\"/><image href=\"x"],
            &["<svg"],
            &["<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"],
            &["play", "stop"],
        ] {
            assert!(parse(wrong).is_err(), "{wrong:?}");
        }
    }
}
