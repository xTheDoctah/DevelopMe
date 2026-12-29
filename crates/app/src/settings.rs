//! Preferenze, temi e sessione, salvati nella cartella di configurazione dell'utente.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

use developme_core::write_file;
use gpui::{App, Global, Pixels, px};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::breakpoints;
use crate::docks::Layout;
use crate::theme::{self, Theme};

const MAX_RECENT: usize = 30;

/// Contenuto di `settings.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub theme: Option<String>,
    pub ui_font_size: f32,
    pub status_bar: bool,
    /// `None` sceglie il primo font adatto installato.
    pub editor_font: Option<String>,
    pub editor_font_size: f32,
    /// Altezza della riga rispetto al font.
    pub line_height: f32,
    pub tab_width: usize,
    /// Il programma del terminale. `None` usa la shell del sistema.
    pub shell: Option<String>,
    pub line_numbers: bool,
    pub highlight_current_line: bool,
    pub completion: bool,
    pub autosave: bool,
    pub autosave_seconds: f32,
    /// Solo quando salva l'utente: può eseguire programmi del progetto.
    pub format_on_save: bool,
    pub reopen_project: bool,
    pub local_history: bool,
    /// Una volta al giorno chiede a GitHub se c'è una nuova versione.
    pub check_updates: bool,
    pub disabled_plugins: BTreeSet<String>,
    /// Ciò che ogni plugin ha chiesto di ricordare.
    pub plugin_settings: BTreeMap<String, BTreeMap<String, String>>,
    /// Solo le scorciatoie cambiate. `null` significa "nessuna scorciatoia".
    pub keybindings: BTreeMap<String, Option<String>>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: None,
            ui_font_size: 13.,
            status_bar: true,
            editor_font: None,
            editor_font_size: 14.,
            line_height: 1.5,
            tab_width: 4,
            shell: None,
            line_numbers: true,
            highlight_current_line: true,
            completion: true,
            autosave: true,
            autosave_seconds: 2.,
            format_on_save: false,
            reopen_project: true,
            local_history: true,
            check_updates: true,
            disabled_plugins: BTreeSet::new(),
            plugin_settings: BTreeMap::new(),
            keybindings: BTreeMap::new(),
        }
    }
}

impl Preferences {
    /// Il file si può scrivere a mano: valori assurdi renderebbero l'editor inutilizzabile.
    fn clamped(mut self) -> Self {
        self.ui_font_size = self.ui_font_size.clamp(10., 20.);
        self.editor_font_size = self.editor_font_size.clamp(8., 40.);
        self.line_height = self.line_height.clamp(1., 3.);
        self.tab_width = self.tab_width.clamp(1, 16);
        self.autosave_seconds = self.autosave_seconds.clamp(0.5, 60.);
        // I temi inclusi portavano il vecchio nome dell'app.
        if let Some(variant) =
            (self.theme.as_deref()).and_then(|name| name.strip_prefix("DevelopMe "))
            && ["scuro", "chiaro"].contains(&variant)
        {
            self.theme = Some(format!("Fucina {variant}"));
        }
        self
    }

    pub fn editor_line_height(&self) -> Pixels {
        px((self.editor_font_size * self.line_height).round())
    }
}

/// Contenuto di `session.json`: cosa riaprire al prossimo avvio.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub folder: Option<PathBuf>,
    pub files: Vec<PathBuf>,
    pub active: usize,
    pub layout: Layout,
    pub selected_run: Option<String>,
}

struct LoadedTheme {
    theme: Theme,
    /// Assente per i temi inclusi.
    path: Option<PathBuf>,
}

pub struct Settings {
    directory: PathBuf,
    preferences: Preferences,
    /// `settings.json` esiste ma non si legge: non va sovrascritto.
    unreadable: bool,
    themes: Vec<LoadedTheme>,
    /// Font dell'editor se le preferenze non ne indicano uno.
    default_font: String,
    /// Identificatore e nome di ogni plugin incluso, anche se disattivato.
    pub plugins: Vec<(String, String)>,
    /// Problemi trovati al caricamento, da mostrare all'utente.
    pub problems: Vec<String>,
}

impl Global for Settings {}

/// Dove finirà un tema importato.
pub enum ImportTarget {
    New(PathBuf),
    Replace(PathBuf),
}

pub fn default_directory() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("developme")
}

impl Settings {
    #[cfg(test)]
    pub fn empty() -> Self {
        Self {
            directory: PathBuf::new(),
            preferences: Preferences::default(),
            unreadable: true,
            themes: Vec::new(),
            default_font: String::new(),
            plugins: Vec::new(),
            problems: Vec::new(),
        }
    }

    pub fn load(directory: PathBuf, cx: &App) -> Self {
        let mut problems = Vec::new();
        let (preferences, unreadable) =
            match read_json::<Preferences>(&directory.join("settings.json")) {
                Ok(preferences) => (
                    preferences.map_or_else(Preferences::default, Preferences::clamped),
                    false,
                ),
                Err(error) => {
                    problems.push(format!("settings.json: {error}"));
                    (Preferences::default(), true)
                }
            };
        let mut settings = Self {
            directory,
            preferences,
            unreadable,
            themes: Vec::new(),
            default_font: theme::monospace_font(cx),
            plugins: Vec::new(),
            problems,
        };
        settings.reload_themes();
        if let Some(name) = &settings.preferences.theme
            && settings.find_theme(name).is_none()
        {
            settings.problems.push(format!("tema non trovato: {name}"));
        }
        settings
    }

    fn save(&self) -> Result<(), String> {
        if self.unreadable {
            return Err("settings.json contiene errori: correggilo e riavvia".into());
        }
        write_json(&self.path(), &self.preferences)
    }

    /// Modifica le preferenze solo se si riesce a salvarle.
    pub fn change(&mut self, change: impl FnOnce(&mut Preferences)) -> Result<(), String> {
        let previous = self.preferences.clone();
        change(&mut self.preferences);
        self.preferences = std::mem::take(&mut self.preferences).clamped();
        self.save().inspect_err(|_| self.preferences = previous)
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn path(&self) -> PathBuf {
        self.directory.join("settings.json")
    }

    pub fn preferences(&self) -> &Preferences {
        &self.preferences
    }

    pub fn editor_font(&self) -> &str {
        self.preferences
            .editor_font
            .as_deref()
            .unwrap_or(&self.default_font)
    }

    /// Rilegge `settings.json` se è cambiato. Con un errore restano i valori in uso.
    pub fn reload(&mut self) -> Result<bool, String> {
        let read = read_json::<Preferences>(&self.path());
        self.unreadable = read.is_err();
        let new = read
            .map_err(|error| format!("settings.json: {error}"))?
            .map_or_else(Preferences::default, Preferences::clamped);
        let changed = new != self.preferences;
        self.preferences = new;
        Ok(changed)
    }

    /// Crea `settings.json` con tutti i valori attuali, così si vede cosa si può cambiare.
    pub fn ensure_file(&self) -> Result<PathBuf, String> {
        let path = self.path();
        if !path.exists() {
            self.save()?;
        }
        Ok(path)
    }

    // --- Temi ---

    pub fn themes_directory(&self) -> PathBuf {
        self.directory.join("themes")
    }

    pub fn themes(&self) -> impl Iterator<Item = &Theme> {
        self.themes.iter().map(|loaded| &loaded.theme)
    }

    fn find_theme(&self, name: &str) -> Option<&LoadedTheme> {
        self.themes.iter().find(|loaded| loaded.theme.name == name)
    }

    pub fn theme(&self) -> &Theme {
        let chosen = self
            .preferences
            .theme
            .as_deref()
            .and_then(|name| self.find_theme(name));
        &chosen.unwrap_or(&self.themes[0]).theme
    }

    pub fn select_theme(&mut self, name: &str) -> Result<(), String> {
        self.change(|preferences| preferences.theme = Some(name.into()))
    }

    fn reload_themes(&mut self) {
        self.themes = Theme::builtin()
            .into_iter()
            .map(|theme| LoadedTheme { theme, path: None })
            .collect();
        let Ok(entries) = fs::read_dir(self.themes_directory()) else {
            return;
        };
        let mut paths: Vec<_> = entries
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect();
        paths.sort();
        for path in paths {
            let theme = fs::read_to_string(&path)
                .map_err(|error| error.to_string())
                .and_then(|json| Theme::parse(&json));
            match theme {
                Ok(theme) if self.find_theme(&theme.name).is_some() => {
                    self.problems
                        .push(format!("tema duplicato: {}", theme.name));
                }
                Ok(theme) => self.themes.push(LoadedTheme {
                    theme,
                    path: Some(path),
                }),
                Err(error) => self.problems.push(format!("{}: {error}", path.display())),
            }
        }
    }

    pub fn import_target(&self, theme: &Theme, source: &Path) -> Result<ImportTarget, String> {
        if let Some(existing) = self.find_theme(&theme.name) {
            return match &existing.path {
                Some(path) => Ok(ImportTarget::Replace(path.clone())),
                None => Err(format!("«{}» è il nome di un tema incluso", theme.name)),
            };
        }
        let stem = source
            .file_stem()
            .map_or("tema".into(), |stem| stem.to_string_lossy());
        let directory = self.themes_directory();
        let path = (1..)
            .map(|number| match number {
                1 => directory.join(format!("{stem}.json")),
                _ => directory.join(format!("{stem}-{number}.json")),
            })
            .find(|path| !path.exists())
            .expect("la sequenza è infinita");
        Ok(ImportTarget::New(path))
    }

    /// Copia il tema tra quelli dell'utente e lo attiva.
    pub fn import_theme(&mut self, name: &str, json: &str, path: &Path) -> Result<(), String> {
        fs::create_dir_all(self.themes_directory()).map_err(|error| error.to_string())?;
        write_file(path, json).map_err(|error| error.to_string())?;
        self.problems.clear();
        self.reload_themes();
        self.select_theme(name)
    }

    // --- Scorciatoie ---

    /// `None` se vale quella predefinita, `Some(None)` se l'utente l'ha tolta.
    pub fn keybinding(&self, command: &str) -> Option<Option<&str>> {
        self.preferences
            .keybindings
            .get(command)
            .map(Option::as_deref)
    }

    pub fn set_keybinding(&mut self, command: &str, keys: Option<String>) -> Result<(), String> {
        self.change(|preferences| {
            preferences.keybindings.insert(command.into(), keys);
        })
    }

    pub fn reset_keybinding(&mut self, command: &str) -> Result<(), String> {
        self.change(|preferences| {
            preferences.keybindings.remove(command);
        })
    }

    /// Dove stanno le copie della cronologia locale.
    pub fn history_directory(&self) -> PathBuf {
        self.directory.join("local-history")
    }

    // --- Sessione ---

    /// Una sessione illeggibile vale come assente: contiene solo comodità.
    pub fn session(&self) -> Session {
        read_json(&self.directory.join("session.json"))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub fn save_session(&self, session: &Session) -> Result<(), String> {
        write_json(&self.directory.join("session.json"), session)
    }

    // --- Progetti fidati ---

    /// Se si possono eseguire i programmi del progetto senza che l'utente li lanci. `None`
    /// se non ha ancora scelto. Sta qui e non nel progetto, che potrebbe decidere da sé.
    pub fn trusted(&self, root: &Path) -> Option<bool> {
        let choices: Option<BTreeMap<PathBuf, bool>> =
            read_json(&self.directory.join("trusted.json")).ok()?;
        choices?.get(root).copied()
    }

    pub fn trust(&self, root: &Path, trusted: bool) -> Result<(), String> {
        let path = self.directory.join("trusted.json");
        // Un file che non si legge non va sovrascritto.
        let choices: Option<BTreeMap<PathBuf, bool>> = read_json(&path)?;
        let mut choices = choices.unwrap_or_default();
        choices.insert(root.to_owned(), trusted);
        write_json(&path, &choices)
    }

    // --- Breakpoint ---

    /// Quelli di un progetto. Stanno qui e non nel progetto, che si condivide con altri.
    pub fn breakpoints(&self, root: &Path) -> Result<breakpoints::Files, String> {
        let projects: Option<BTreeMap<PathBuf, breakpoints::Files>> =
            read_json(&self.directory.join("breakpoints.json"))?;
        Ok(projects
            .and_then(|mut projects| projects.remove(root))
            .unwrap_or_default())
    }

    pub fn save_breakpoints(&self, root: &Path, files: &breakpoints::Files) -> Result<(), String> {
        let path = self.directory.join("breakpoints.json");
        // Un file che non si legge non va sovrascritto.
        let projects: Option<BTreeMap<PathBuf, breakpoints::Files>> = read_json(&path)?;
        let mut projects = projects.unwrap_or_default();
        match files.is_empty() {
            true => projects.remove(root),
            false => projects.insert(root.to_owned(), files.clone()),
        };
        write_json(&path, &projects)
    }

    // --- Espressioni osservate ---

    /// Quelle di un progetto, che come i breakpoint sono di chi lo usa.
    pub fn watches(&self, root: &Path) -> Result<Vec<String>, String> {
        let projects: Option<BTreeMap<PathBuf, Vec<String>>> =
            read_json(&self.directory.join("watches.json"))?;
        Ok(projects
            .and_then(|mut projects| projects.remove(root))
            .unwrap_or_default())
    }

    pub fn save_watches(&self, root: &Path, watches: &[String]) -> Result<(), String> {
        let path = self.directory.join("watches.json");
        // Un file che non si legge non va sovrascritto.
        let projects: Option<BTreeMap<PathBuf, Vec<String>>> = read_json(&path)?;
        let mut projects = projects.unwrap_or_default();
        match watches.is_empty() {
            true => projects.remove(root),
            false => projects.insert(root.to_owned(), watches.to_vec()),
        };
        write_json(&path, &projects)
    }

    // --- Progetti recenti ---

    /// Dal più recente. Come la sessione, un elenco illeggibile vale come vuoto.
    pub fn recent_projects(&self) -> Vec<PathBuf> {
        read_json(&self.directory.join("recent.json"))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub fn remember_project(&self, path: &Path) -> Result<(), String> {
        let mut recent = self.recent_projects();
        if recent.first().is_some_and(|first| first == path) {
            return Ok(());
        }
        recent.retain(|other| other != path);
        recent.insert(0, path.to_owned());
        recent.truncate(MAX_RECENT);
        write_json(&self.directory.join("recent.json"), &recent)
    }

    pub fn forget_project(&self, path: &Path) -> Result<(), String> {
        let mut recent = self.recent_projects();
        recent.retain(|other| other != path);
        write_json(&self.directory.join("recent.json"), &recent)
    }
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    match fs::read_to_string(path) {
        Ok(json) => serde_json::from_str(&json)
            .map(Some)
            .map_err(|error| error.to_string()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let json = serde_json::to_string_pretty(value).map_err(|error| error.to_string())?;
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    write_file(path, &format!("{json}\n")).map_err(|error| format!("{}: {error}", path.display()))
}
