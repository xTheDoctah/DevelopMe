//! Registro dei comandi: da qui nascono palette, menu e scorciatoie.
//!
//! Le scorciatoie predefinite seguono la keymap di IntelliJ IDEA.

use developme_core::Movement;
use developme_plugin_api::PluginHost;
use gpui::{
    Action, App, Global, KeyBinding, KeyBindingContextPredicate, Keystroke, Menu, MenuItem,
    NoAction, OperatingSystem, actions,
};

use crate::{sdk::Kind, settings::Settings};

actions!(
    editor,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Complete,
        Newline,
        NewlineBelow,
        Indent,
        Outdent,
        SelectAll,
        Cut,
        Copy,
        Paste,
        Undo,
        Redo,
        DuplicateLine,
        DeleteLine,
        MoveLineUp,
        MoveLineDown
    ]
);
actions!(
    workspace,
    [
        New,
        Open,
        NewProject,
        OpenFolder,
        CloseFolder,
        DetectProject,
        Save,
        SaveAs,
        SaveAll,
        CloseTab,
        NextTab,
        PreviousTab,
        CommandPalette,
        SearchEverywhere,
        OpenSettings,
        RunSelected,
        ChooseShell,
        ChooseRun,
        StopRun,
        EditRunConfigurations,
        FocusEditor,
        Quit
    ]
);

#[derive(Clone, PartialEq, Action)]
#[action(namespace = editor, no_json)]
pub struct Move {
    pub movement: Movement,
    pub extend: bool,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = editor, no_json)]
pub struct MovePage {
    pub down: bool,
    pub extend: bool,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct RunPluginCommand {
    pub plugin: String,
    pub command: String,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct ToggleTool {
    pub id: String,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct RunConfigurationNamed {
    pub name: String,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct MoveTool {
    pub id: String,
    pub side: developme_plugin_api::DockSide,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct OpenFile {
    pub path: std::path::PathBuf,
}

/// Clic destro in un editor o in un campo di testo.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = editor, no_json)]
pub struct EditorMenu {
    pub position: gpui::Point<gpui::Pixels>,
    pub read_only: bool,
    pub has_selection: bool,
    /// È l'editor di una scheda.
    pub is_file: bool,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct CopyText {
    pub text: String,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct RunFile {
    pub path: std::path::PathBuf,
}

/// Un comando di plugin su un file scelto con il clic destro.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct FilePluginCommand {
    pub plugin: String,
    pub command: String,
    pub path: std::path::PathBuf,
}

/// Mostra le versioni di Node o di Java.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct ChooseSdk {
    pub kind: Kind,
}

/// Sceglie una versione per il progetto. `None` toglie la scelta.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct UseSdk {
    pub kind: Kind,
    pub version: Option<String>,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct InstallSdk {
    pub kind: Kind,
    pub version: String,
}

/// Senza `shell` usa quella preferita, altrimenti la ricorda. Senza `directory`, nel progetto.
#[derive(Clone, Default, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct NewTerminal {
    pub shell: Option<String>,
    pub directory: Option<std::path::PathBuf>,
}

/// Clic destro in un terminale.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct TerminalMenu {
    pub position: gpui::Point<gpui::Pixels>,
    pub has_selection: bool,
}

/// Senza `path`, del file aperto.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct ShowLocalHistory {
    pub path: Option<std::path::PathBuf>,
}

/// Senza `folder`, in tutto il progetto.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct RecoverDeleted {
    pub folder: Option<std::path::PathBuf>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum FileAction {
    NewFile,
    NewFolder,
    Rename,
    Delete,
    Reveal,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct FileCommand {
    pub action: FileAction,
    pub path: std::path::PathBuf,
}

#[derive(Clone, Copy, PartialEq)]
pub enum TabAction {
    Close,
    CloseOthers,
    CloseAll,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct TabCommand {
    pub action: TabAction,
    pub editor: gpui::EntityId,
}

/// La risposta dell'utente a una domanda di un plugin.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct AnswerPlugin {
    pub plugin: String,
    pub callback: String,
    pub text: String,
}

const EDITOR: Option<&str> = Some("Editor");

pub struct Command {
    /// Identificatore usato in `settings.json`.
    pub id: String,
    pub title: String,
    pub group: String,
    default_keys: Option<String>,
    context: Option<&'static str>,
    pub action: Box<dyn Action>,
}

struct Registry(Vec<Command>);

impl Global for Registry {}

pub fn all(cx: &App) -> &[Command] {
    &cx.global::<Registry>().0
}

fn builtin() -> Vec<Command> {
    let mac = cfg!(target_os = "macos");
    let mut commands = Vec::new();
    let mut add = |id: &str,
                   title: &str,
                   group: &str,
                   keys: Option<&'static str>,
                   mac_keys: Option<&'static str>,
                   action: Box<dyn Action>| {
        commands.push(Command {
            id: id.into(),
            title: title.into(),
            group: group.into(),
            default_keys: if mac { mac_keys } else { keys }.map(str::to_owned),
            context: if group == "Modifica" { EDITOR } else { None },
            action,
        });
    };
    let both = |keys: &'static str| (Some(keys), Some(keys));

    add(
        "file.new",
        "Nuovo file",
        "File",
        Some("alt-insert"),
        Some("cmd-n"),
        Box::new(New),
    );
    add(
        "file.open",
        "Apri file…",
        "File",
        Some("ctrl-o"),
        Some("cmd-o"),
        Box::new(Open),
    );
    add(
        "file.new-project",
        "Nuovo progetto…",
        "File",
        None,
        None,
        Box::new(NewProject),
    );
    add(
        "file.open-folder",
        "Apri progetto…",
        "File",
        None,
        None,
        Box::new(OpenFolder),
    );
    add(
        "file.close-folder",
        "Chiudi progetto",
        "File",
        None,
        None,
        Box::new(CloseFolder),
    );
    add(
        "file.detect-project",
        "Rileva di nuovo il tipo di progetto",
        "File",
        None,
        None,
        Box::new(DetectProject),
    );
    add("file.save", "Salva", "File", None, None, Box::new(Save));
    add(
        "file.save-as",
        "Salva con nome…",
        "File",
        None,
        None,
        Box::new(SaveAs),
    );
    add(
        "file.save-all",
        "Salva tutto",
        "File",
        Some("ctrl-s"),
        Some("cmd-s"),
        Box::new(SaveAll),
    );
    add(
        "file.close",
        "Chiudi scheda",
        "File",
        Some("ctrl-f4"),
        Some("cmd-w"),
        Box::new(CloseTab),
    );
    add(
        "file.local-history",
        "Cronologia locale…",
        "File",
        None,
        None,
        Box::new(ShowLocalHistory { path: None }),
    );
    add(
        "file.recover-deleted",
        "Recupera file eliminati…",
        "File",
        None,
        None,
        Box::new(RecoverDeleted { folder: None }),
    );
    add(
        "app.settings",
        "Impostazioni…",
        "File",
        Some("ctrl-alt-s"),
        Some("cmd-,"),
        Box::new(OpenSettings),
    );
    add(
        "app.quit",
        "Esci",
        "File",
        None,
        Some("cmd-q"),
        Box::new(Quit),
    );

    add(
        "edit.undo",
        "Annulla",
        "Modifica",
        Some("ctrl-z"),
        Some("cmd-z"),
        Box::new(Undo),
    );
    add(
        "edit.redo",
        "Ripeti",
        "Modifica",
        Some("ctrl-shift-z"),
        Some("cmd-shift-z"),
        Box::new(Redo),
    );
    add(
        "edit.cut",
        "Taglia",
        "Modifica",
        Some("ctrl-x"),
        Some("cmd-x"),
        Box::new(Cut),
    );
    add(
        "edit.copy",
        "Copia",
        "Modifica",
        Some("ctrl-c"),
        Some("cmd-c"),
        Box::new(Copy),
    );
    add(
        "edit.paste",
        "Incolla",
        "Modifica",
        Some("ctrl-v"),
        Some("cmd-v"),
        Box::new(Paste),
    );
    add(
        "edit.select-all",
        "Seleziona tutto",
        "Modifica",
        Some("ctrl-a"),
        Some("cmd-a"),
        Box::new(SelectAll),
    );
    add(
        "edit.duplicate",
        "Duplica riga o selezione",
        "Modifica",
        Some("ctrl-d"),
        Some("cmd-d"),
        Box::new(DuplicateLine),
    );
    add(
        "edit.delete-line",
        "Elimina riga",
        "Modifica",
        Some("ctrl-y"),
        Some("cmd-backspace"),
        Box::new(DeleteLine),
    );
    let (keys, mac_keys) = both("alt-shift-up");
    add(
        "edit.move-up",
        "Sposta riga su",
        "Modifica",
        keys,
        mac_keys,
        Box::new(MoveLineUp),
    );
    let (keys, mac_keys) = both("alt-shift-down");
    add(
        "edit.move-down",
        "Sposta riga giù",
        "Modifica",
        keys,
        mac_keys,
        Box::new(MoveLineDown),
    );
    add(
        "edit.complete",
        "Mostra i suggerimenti",
        "Modifica",
        Some("ctrl-space"),
        Some("ctrl-space"),
        Box::new(Complete),
    );
    let (keys, mac_keys) = both("shift-enter");
    add(
        "edit.newline-below",
        "Nuova riga sotto",
        "Modifica",
        keys,
        mac_keys,
        Box::new(NewlineBelow),
    );
    add(
        "edit.delete-word-left",
        "Elimina parola a sinistra",
        "Modifica",
        Some("ctrl-backspace"),
        Some("alt-backspace"),
        Box::new(DeleteWordLeft),
    );
    add(
        "edit.delete-word-right",
        "Elimina parola a destra",
        "Modifica",
        Some("ctrl-delete"),
        Some("alt-delete"),
        Box::new(DeleteWordRight),
    );

    let (keys, mac_keys) = both("shift shift");
    add(
        "view.search-everywhere",
        "Cerca ovunque…",
        "Vista",
        keys,
        mac_keys,
        Box::new(SearchEverywhere),
    );
    add(
        "view.palette",
        "Trova azione…",
        "Vista",
        Some("ctrl-shift-a"),
        Some("cmd-shift-a"),
        Box::new(CommandPalette),
    );
    add(
        "view.project",
        "Pannello Progetto",
        "Vista",
        Some("alt-1"),
        Some("cmd-1"),
        Box::new(ToggleTool {
            id: crate::docks::PROJECT.into(),
        }),
    );
    add(
        "view.next-tab",
        "Scheda successiva",
        "Vista",
        Some("alt-right"),
        Some("cmd-shift-]"),
        Box::new(NextTab),
    );
    add(
        "view.previous-tab",
        "Scheda precedente",
        "Vista",
        Some("alt-left"),
        Some("cmd-shift-["),
        Box::new(PreviousTab),
    );
    add(
        "view.run",
        "Pannello Esecuzione",
        "Vista",
        Some("alt-4"),
        Some("cmd-4"),
        Box::new(ToggleTool {
            id: crate::docks::RUN.into(),
        }),
    );
    add(
        "view.terminal",
        "Pannello Terminale",
        "Vista",
        Some("alt-f12"),
        Some("alt-f12"),
        Box::new(ToggleTool {
            id: crate::docks::TERMINAL.into(),
        }),
    );
    add(
        "terminal.new",
        "Nuovo terminale",
        "Terminale",
        None,
        None,
        Box::<NewTerminal>::default(),
    );
    add(
        "terminal.shell",
        "Shell del terminale…",
        "Terminale",
        None,
        None,
        Box::new(ChooseShell),
    );
    add(
        "run.run",
        "Esegui",
        "Esegui",
        Some("shift-f10"),
        Some("ctrl-r"),
        Box::new(RunSelected),
    );
    add(
        "run.choose",
        "Scegli cosa eseguire…",
        "Esegui",
        Some("alt-shift-f10"),
        Some("ctrl-alt-r"),
        Box::new(ChooseRun),
    );
    add(
        "run.stop",
        "Ferma",
        "Esegui",
        Some("ctrl-f2"),
        Some("cmd-f2"),
        Box::new(StopRun),
    );
    add(
        "run.edit",
        "Modifica configurazioni…",
        "Esegui",
        None,
        None,
        Box::new(EditRunConfigurations),
    );
    add(
        "run.java",
        "Versione di Java…",
        "Esegui",
        None,
        None,
        Box::new(ChooseSdk { kind: Kind::Java }),
    );
    add(
        "run.node",
        "Versione di Node…",
        "Esegui",
        None,
        None,
        Box::new(ChooseSdk { kind: Kind::Node }),
    );
    commands
}

/// Tasti di base della scrittura, che non si possono riassegnare.
fn fixed() -> Vec<(String, Box<dyn Action>)> {
    let mut movements = vec![
        ("left", Movement::Left),
        ("right", Movement::Right),
        ("up", Movement::Lines(-1)),
        ("down", Movement::Lines(1)),
        ("home", Movement::LineStart),
        ("end", Movement::LineEnd),
    ];
    movements.extend(if cfg!(target_os = "macos") {
        vec![
            ("alt-left", Movement::WordLeft),
            ("alt-right", Movement::WordRight),
            ("cmd-up", Movement::DocumentStart),
            ("cmd-down", Movement::DocumentEnd),
            ("cmd-left", Movement::LineStart),
            ("cmd-right", Movement::LineEnd),
        ]
    } else {
        vec![
            ("ctrl-left", Movement::WordLeft),
            ("ctrl-right", Movement::WordRight),
            ("ctrl-home", Movement::DocumentStart),
            ("ctrl-end", Movement::DocumentEnd),
        ]
    });
    let mut bindings: Vec<(String, Box<dyn Action>)> = vec![
        ("backspace".into(), Box::new(Backspace)),
        ("shift-backspace".into(), Box::new(Backspace)),
        ("delete".into(), Box::new(Delete)),
        ("enter".into(), Box::new(Newline)),
        ("tab".into(), Box::new(Indent)),
        ("shift-tab".into(), Box::new(Outdent)),
    ];
    for (keys, movement) in movements {
        bindings.push((
            keys.into(),
            Box::new(Move {
                movement,
                extend: false,
            }),
        ));
        bindings.push((
            format!("shift-{keys}"),
            Box::new(Move {
                movement,
                extend: true,
            }),
        ));
    }
    for (keys, down) in [("pageup", false), ("pagedown", true)] {
        bindings.push((
            keys.into(),
            Box::new(MovePage {
                down,
                extend: false,
            }),
        ));
        bindings.push((
            format!("shift-{keys}"),
            Box::new(MovePage { down, extend: true }),
        ));
    }
    bindings
}

/// Richiede che [`Settings`] sia già caricato.
pub fn init(plugins: &PluginHost, cx: &mut App) {
    let mut commands = builtin();
    commands.extend(plugins.commands().map(|(manifest, command)| Command {
        id: format!("plugin.{}.{}", manifest.id, command.id),
        title: command.title.clone(),
        group: manifest.name.clone(),
        default_keys: command.default_keys.clone(),
        context: EDITOR,
        action: Box::new(RunPluginCommand {
            plugin: manifest.id.clone(),
            command: command.id.clone(),
        }),
    }));
    commands.extend(plugins.panels().map(|(manifest, panel)| Command {
        id: format!("panel.{}.{}", manifest.id, panel.id),
        title: format!("Pannello {}", panel.title),
        group: "Vista".into(),
        default_keys: panel.default_keys.clone(),
        context: None,
        action: Box::new(ToggleTool {
            id: format!("{}.{}", manifest.id, panel.id),
        }),
    }));
    cx.set_global(Registry(commands));
    apply(cx);
}

/// Riregistra scorciatoie e menu dopo un cambio delle preferenze.
pub fn apply(cx: &mut App) {
    let mut bindings = Vec::new();
    let mut problems = Vec::new();
    for (keys, action) in fixed() {
        bindings.push(binding(&keys, action, EDITOR, cx).expect("scorciatoia fissa valida"));
    }
    for command in all(cx) {
        if let Some(keys) = keys_of(command, cx) {
            match binding(&keys, command.action.boxed_clone(), command.context, cx) {
                Ok(binding) => bindings.push(binding),
                Err(error) => problems.push(format!("{}: {error}", command.title)),
            }
        }
    }
    // Nel terminale questi tasti sono della shell: Ctrl+S, Ctrl+O e simili non devono
    // arrivare all'editor.
    let letters = ('a'..='z').map(|letter| format!("ctrl-{letter}"));
    for keys in letters.chain(["alt-left", "alt-right"].map(str::to_owned)) {
        let action = Box::new(NoAction {});
        bindings.push(binding(&keys, action, Some("Terminal"), cx).expect("tasti validi"));
    }
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
    cx.global_mut::<Settings>().problems.extend(problems);

    let menus: Vec<_> = menus(cx)
        .into_iter()
        .map(|(title, commands)| {
            Menu::new(title).items(commands.into_iter().map(|command| match command {
                None => MenuItem::separator(),
                Some(command) => MenuItem::Action {
                    name: command.title.clone().into(),
                    action: command.action.boxed_clone(),
                    os_action: None,
                    checked: false,
                    disabled: false,
                },
            }))
        })
        .collect();
    cx.set_menus(menus);
}

fn binding(
    keys: &str,
    action: Box<dyn Action>,
    context: Option<&str>,
    cx: &App,
) -> Result<KeyBinding, String> {
    let context = context.map(|context| {
        KeyBindingContextPredicate::parse(context)
            .expect("contesto valido")
            .into()
    });
    KeyBinding::load(keys, action, context, false, None, cx)
        .map_err(|_| format!("scorciatoia non valida «{keys}»"))
}

/// Titolo e voci di ogni menu; `None` è un separatore.
pub fn menus(cx: &App) -> Vec<(String, Vec<Option<&Command>>)> {
    const LAYOUT: [(&str, &[&str]); 4] = [
        (
            "File",
            &[
                "file.new-project",
                "file.open-folder",
                "file.close-folder",
                "file.detect-project",
                "-",
                "file.new",
                "file.open",
                "-",
                "file.save",
                "file.save-as",
                "file.save-all",
                "-",
                "file.local-history",
                "file.recover-deleted",
                "-",
                "file.close",
                "-",
                "app.settings",
                "-",
                "app.quit",
            ],
        ),
        (
            "Modifica",
            &[
                "edit.undo",
                "edit.redo",
                "-",
                "edit.cut",
                "edit.copy",
                "edit.paste",
                "edit.select-all",
                "-",
                "edit.duplicate",
                "edit.delete-line",
                "edit.move-up",
                "edit.move-down",
            ],
        ),
        (
            "Esegui",
            &[
                "run.run",
                "run.choose",
                "run.stop",
                "-",
                "run.edit",
                "run.java",
                "run.node",
            ],
        ),
        (
            "Vista",
            &[
                "view.search-everywhere",
                "view.palette",
                "-",
                "view.next-tab",
                "view.previous-tab",
                "-",
                "view.project",
                "view.run",
                "view.terminal",
                "terminal.new",
                "terminal.shell",
            ],
        ),
    ];
    let commands = all(cx);
    let mut menus: Vec<_> = LAYOUT
        .into_iter()
        .map(|(title, ids)| {
            let items: Vec<_> = ids
                .iter()
                .map(|id| match *id {
                    "-" => None,
                    id => Some(commands.iter().find(|command| command.id == id).expect(id)),
                })
                .collect();
            (title.to_owned(), items)
        })
        .collect();
    let panels: Vec<_> = commands
        .iter()
        .filter(|command| command.id.starts_with("panel."))
        .map(Some)
        .collect();
    if let Some((_, view)) = menus.last_mut()
        && !panels.is_empty()
    {
        view.extend(panels);
    }
    // Un solo menu per tutti i plugin, con una linea tra l'uno e l'altro.
    let mut items: Vec<Option<&Command>> = Vec::new();
    for command in commands
        .iter()
        .filter(|command| command.id.starts_with("plugin."))
    {
        if let Some(Some(previous)) = items.last()
            && previous.group != command.group
        {
            items.push(None);
        }
        items.push(Some(command));
    }
    if !items.is_empty() {
        menus.push(("Plugin".into(), items));
    }
    menus
}

/// La scorciatoia in vigore per un comando.
pub fn keys_of(command: &Command, cx: &App) -> Option<String> {
    match cx.global::<Settings>().keybinding(&command.id) {
        Some(keys) => keys.map(str::to_owned),
        None => command.default_keys.clone(),
    }
}

/// La scorciatoia in vigore, da mostrare all'utente.
pub fn shortcut(command: &Command, cx: &App) -> Option<String> {
    keys_of(command, cx).map(|keys| label(&keys, cx.platform_info().os))
}

pub fn rebind(id: &str, keystroke: &Keystroke, cx: &mut App) -> Result<(), String> {
    let modifiers = keystroke.modifiers;
    let function_key = keystroke
        .key
        .strip_prefix('f')
        .is_some_and(|number| number.parse::<u8>().is_ok());
    if !(modifiers.control || modifiers.alt || modifiers.platform || function_key) {
        return Err("usa almeno ctrl, alt o cmd, oppure un tasto funzione".into());
    }
    let keys = keystroke.unparse(cx.platform_info().os);
    check_free(id, &keys, cx)?;
    cx.global_mut::<Settings>().set_keybinding(id, Some(keys))?;
    apply(cx);
    Ok(())
}

pub fn unbind(id: &str, cx: &mut App) -> Result<(), String> {
    cx.global_mut::<Settings>().set_keybinding(id, None)?;
    apply(cx);
    Ok(())
}

pub fn reset(id: &str, cx: &mut App) -> Result<(), String> {
    let default = all(cx)
        .iter()
        .find(|command| command.id == id)
        .and_then(|command| command.default_keys.clone());
    if let Some(keys) = default {
        check_free(id, &keys, cx)?;
    }
    cx.global_mut::<Settings>().reset_keybinding(id)?;
    apply(cx);
    Ok(())
}

/// Errore se `keys` appartiene a un comando diverso da `id`.
fn check_free(id: &str, keys: &str, cx: &App) -> Result<(), String> {
    let os = cx.platform_info().os;
    let parse = |keys: &str| {
        keys.split_whitespace()
            .map(|keys| {
                let keystroke = Keystroke::parse_with_os(keys, os).ok()?;
                Some((keystroke.modifiers, keystroke.key))
            })
            .collect::<Option<Vec<_>>>()
    };
    let wanted = parse(keys).ok_or_else(|| format!("scorciatoia non valida «{keys}»"))?;
    let taken_by = |other: &str| parse(other).as_ref() == Some(&wanted);
    if fixed().iter().any(|(other, _)| taken_by(other)) {
        return Err(format!(
            "{} serve a scrivere e a spostarsi nel testo",
            label(keys, os)
        ));
    }
    let owner = all(cx).iter().find(|command| {
        command.id != id && keys_of(command, cx).is_some_and(|keys| taken_by(&keys))
    });
    match owner {
        Some(command) => Err(format!("{} è già di «{}»", label(keys, os), command.title)),
        None => Ok(()),
    }
}

/// Per esempio `ctrl-shift-a` diventa `Ctrl+Shift+A`, e `shift shift` diventa `Shift Shift`.
fn label(keys: &str, os: OperatingSystem) -> String {
    let labels: Vec<_> = keys
        .split_whitespace()
        .map(|keys| keystroke_label(keys, os))
        .collect();
    labels.join(" ")
}

fn keystroke_label(keys: &str, os: OperatingSystem) -> String {
    let Ok(Keystroke { modifiers, key, .. }) = Keystroke::parse_with_os(keys, os) else {
        return keys.to_owned();
    };
    let mut parts = Vec::new();
    for (active, name) in [
        (modifiers.control, "Ctrl"),
        (modifiers.alt, "Alt"),
        (modifiers.shift, "Shift"),
        (
            modifiers.platform,
            if os == OperatingSystem::Mac {
                "Cmd"
            } else {
                "Super"
            },
        ),
    ] {
        if active {
            parts.push(name.to_owned());
        }
    }
    parts.push(match key.as_str() {
        "left" => "←".into(),
        "right" => "→".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        key => {
            let mut chars = key.chars();
            chars.next().map_or(String::new(), |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    });
    parts.join("+")
}
