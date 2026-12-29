//! Colori e icone dell'interfaccia, e formato dei file dei temi.

use std::collections::BTreeMap;

use developme_core::TokenKind;
use developme_plugin_api::MarkKind;
use gpui::{App, Rgba, rgba};
use serde::Deserialize;

use crate::{icons, settings::Settings};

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

// nome: scuro, chiaro (RRGGBBAA). Sono quelli dei temi di IntelliJ IDEA.
colors! {
    background: 0x1e1f22ff, 0xffffffff;
    panel: 0x2b2d30ff, 0xf7f8faff;
    border: 0x1e1f22ff, 0xebecf0ff;
    text: 0xdfe1e5ff, 0x1e1f22ff;
    muted: 0x868a91ff, 0x6c707eff;
    accent: 0x3574f0ff, 0x3574f0ff;
    error: 0xf75464ff, 0xdb3b4bff;
    selection: 0x2e436eff, 0xd4e2ffff;
    search_match: 0x2d543fff, 0xfcd47eff;
    search_current: 0x7a5420ff, 0xffab4dff;
    current_line: 0x26282eff, 0xf5f8feff;
    execution_line: 0x4a4522ff, 0xfff2b3ff;
    hover: 0x393b40ff, 0xebecf0ff;
    added: 0x73bd79ff, 0x208a3cff;
    modified: 0x70aeffff, 0x2e55a3ff;
    conflict: 0xe08855ff, 0xb5460fff;
    keyword: 0xcf8e6dff, 0x0033b3ff;
    string: 0x6aab73ff, 0x067d17ff;
    number: 0x2aacb8ff, 0x1750ebff;
    comment: 0x7a7e85ff, 0x8c8c8cff;
    function: 0x56a8f5ff, 0x00627aff;
    constant: 0xc77dbbff, 0x871094ff;
    annotation: 0xb3ae60ff, 0x9e880dff;
}

fn brightness(color: Rgba) -> f32 {
    0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b
}

impl Colors {
    pub fn is_dark(&self) -> bool {
        brightness(self.background) < 0.5
    }

    /// Contorno di campi, pulsanti e finestre. Si vede anche sui temi in cui
    /// `border` è uguale allo sfondo.
    pub fn outline(&self) -> Rgba {
        Rgba {
            a: 0.2,
            ..self.text
        }
    }

    /// Sfondo di un pulsante premuto o di un pannello aperto.
    pub fn pressed(&self) -> Rgba {
        Rgba {
            a: 0.14,
            ..self.text
        }
    }

    /// Testo leggibile sopra `accent`, che un tema può avere molto chiaro.
    pub fn on_accent(&self) -> Rgba {
        if brightness(self.accent) < 0.6 {
            rgba(0xffffffff)
        } else {
            rgba(0x1e1f22ff)
        }
    }

    /// Il colore di una parte del codice.
    pub fn token(&self, kind: TokenKind) -> Rgba {
        match kind {
            TokenKind::Keyword => self.keyword,
            TokenKind::String => self.string,
            TokenKind::Number => self.number,
            TokenKind::Comment => self.comment,
            TokenKind::Function => self.function,
            TokenKind::Constant => self.constant,
            TokenKind::Annotation => self.annotation,
            TokenKind::Added => self.added,
            TokenKind::Removed => self.error,
        }
    }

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
    /// Al posto di quelle incluse, che fanno da chiave.
    icons: BTreeMap<&'static str, String>,
    /// Per nome del file o estensione, in minuscolo.
    files: BTreeMap<String, FileIcon>,
}

/// Ciò che manca resta com'è senza il tema.
#[derive(Debug, Clone, PartialEq)]
pub struct FileIcon {
    pub icon: Option<String>,
    pub color: Option<Rgba>,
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
    #[serde(default)]
    icons: BTreeMap<String, IconSource>,
    #[serde(default)]
    files: BTreeMap<String, FileEntry>,
}

#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "un'icona è un testo o un elenco di tracciati SVG"
)]
enum IconSource {
    One(String),
    Many(Vec<String>),
}

impl IconSource {
    fn parse(self) -> Result<String, String> {
        match self {
            Self::One(one) => icons::parse(&[one]),
            Self::Many(many) => icons::parse(&many),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileEntry {
    icon: Option<IconSource>,
    color: Option<Rgba>,
}

impl Theme {
    pub fn builtin() -> [Self; 2] {
        [
            Self {
                name: "Fucina scuro".into(),
                colors: Colors::dark(),
                icons: BTreeMap::new(),
                files: BTreeMap::new(),
            },
            Self {
                name: "Fucina chiaro".into(),
                colors: Colors::light(),
                icons: BTreeMap::new(),
                files: BTreeMap::new(),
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
        let mut icons = BTreeMap::new();
        for (name, source) in file.icons {
            let included =
                icons::by_name(&name).ok_or_else(|| format!("icona sconosciuta: {name}"))?;
            let source = (source.parse()).map_err(|error| format!("icona {name}: {error}"))?;
            icons.insert(included, source);
        }
        let mut files = BTreeMap::new();
        for (name, entry) in file.files {
            let icon = entry.icon.map(IconSource::parse).transpose();
            let icon = icon.map_err(|error| format!("icona dei file {name}: {error}"))?;
            let color = entry.color;
            files.insert(name.to_lowercase(), FileIcon { icon, color });
        }
        Ok(Self {
            name: file.name,
            colors,
            icons,
            files,
        })
    }

    /// L'icona da mostrare al posto di `source`, o `source` stessa.
    pub fn icon<'a>(&'a self, source: &'a str) -> &'a str {
        self.icons.get(source).map_or(source, String::as_str)
    }

    /// Vince la corrispondenza più lunga: `app.test.ts`, poi `test.ts`, poi `ts`.
    pub fn file(&self, name: &str) -> Option<&FileIcon> {
        if self.files.is_empty() {
            return None;
        }
        let name = name.to_lowercase();
        let endings = name.match_indices('.').map(|(dot, _)| &name[dot + 1..]);
        std::iter::once(name.as_str())
            .chain(endings)
            .find_map(|ending| self.files.get(ending))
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
