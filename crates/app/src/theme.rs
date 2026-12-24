//! Colori dell'interfaccia e formato dei file dei temi.

use std::collections::BTreeMap;

use developme_plugin_api::MarkKind;
use gpui::{App, Rgba, rgba};
use serde::Deserialize;

use crate::settings::Settings;

pub const FONT_SIZE: f32 = 14.;
pub const LINE_HEIGHT: f32 = 21.;

macro_rules! colors {
    ($($name:ident: $dark:literal, $light:literal;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct Colors {
            $(pub $name: Rgba,)*
        }

        impl Colors {
            fn dark() -> Self {
                Self { $($name: rgba($dark),)* }
            }

            fn light() -> Self {
                Self { $($name: rgba($light),)* }
            }

            /// Restituisce `false` se il colore non esiste.
            fn set(&mut self, name: &str, value: Rgba) -> bool {
                match name {
                    $(stringify!($name) => self.$name = value,)*
                    _ => return false,
                }
                true
            }
        }
    };
}

// nome: scuro, chiaro (RRGGBBAA)
colors! {
    background: 0x1b1d23ff, 0xffffffff;
    panel: 0x23262eff, 0xf2f3f5ff;
    border: 0x343843ff, 0xd5d8deff;
    text: 0xd7dae0ff, 0x24292fff;
    muted: 0x8a91a0ff, 0x68707cff;
    accent: 0x6cb6ffff, 0x0b66d0ff;
    error: 0xff8080ff, 0xc62828ff;
    selection: 0x4a90e255, 0x4a90e244;
    current_line: 0x22252dff, 0xf5f7faff;
    hover: 0x343843ff, 0xe2e5eaff;
    added: 0x7fc98bff, 0x1f7a34ff;
    modified: 0x7ab4ffff, 0x0b57b8ff;
    conflict: 0xff9e64ff, 0xb5460fff;
}

impl Colors {
    /// Il colore di un file nell'albero e nei pannelli.
    pub fn mark(&self, kind: Option<MarkKind>) -> Rgba {
        match kind {
            None => self.text,
            Some(MarkKind::Added) => self.added,
            Some(MarkKind::Modified) => self.modified,
            Some(MarkKind::Conflict) => self.conflict,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub name: String,
    pub colors: Colors,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Appearance {
    #[default]
    Dark,
    Light,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeFile {
    name: String,
    /// Da dove vengono i colori non elencati.
    #[serde(default)]
    appearance: Appearance,
    #[serde(default)]
    colors: BTreeMap<String, Rgba>,
}

impl Theme {
    pub fn builtin() -> [Self; 2] {
        [
            Self {
                name: "DevelopMe scuro".into(),
                colors: Colors::dark(),
            },
            Self {
                name: "DevelopMe chiaro".into(),
                colors: Colors::light(),
            },
        ]
    }

    pub fn parse(json: &str) -> Result<Self, String> {
        let file: ThemeFile = serde_json::from_str(json).map_err(|error| error.to_string())?;
        if file.name.trim().is_empty() {
            return Err("il tema non ha un nome".into());
        }
        let mut colors = match file.appearance {
            Appearance::Dark => Colors::dark(),
            Appearance::Light => Colors::light(),
        };
        for (name, value) in file.colors {
            if !colors.set(&name, value) {
                return Err(format!("colore sconosciuto: {name}"));
            }
        }
        Ok(Self {
            name: file.name,
            colors,
        })
    }
}

pub fn colors(cx: &App) -> Colors {
    cx.global::<Settings>().theme().colors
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
