use gpui::{App, Rgba, rgb, rgba};

pub const FONT_SIZE: f32 = 14.;
pub const LINE_HEIGHT: f32 = 21.;

pub fn background() -> Rgba {
    rgb(0x1b1d23)
}
pub fn panel() -> Rgba {
    rgb(0x23262e)
}
pub fn border() -> Rgba {
    rgb(0x343843)
}
pub fn text() -> Rgba {
    rgb(0xd7dae0)
}
pub fn muted() -> Rgba {
    rgb(0x8a91a0)
}
pub fn accent() -> Rgba {
    rgb(0x6cb6ff)
}
pub fn error() -> Rgba {
    rgb(0xff8080)
}
pub fn selection() -> Rgba {
    rgba(0x4a90e255)
}
pub fn current_line() -> Rgba {
    rgb(0x22252d)
}
pub fn hover() -> Rgba {
    rgb(0x343843)
}

/// Il primo font a larghezza fissa installato.
pub fn monospace_font(cx: &App) -> String {
    const PREFERRED: [&str; 10] = [
        "JetBrains Mono",
        "Cascadia Code",
        "SF Mono",
        "Menlo",
        "Consolas",
        "Adwaita Mono",
        "Noto Sans Mono",
        "DejaVu Sans Mono",
        "Liberation Mono",
        "Courier New",
    ];
    let installed = cx.text_system().all_font_names();
    PREFERRED
        .into_iter()
        .find(|name| installed.iter().any(|font| font == name))
        .unwrap_or("monospace")
        .to_owned()
}
