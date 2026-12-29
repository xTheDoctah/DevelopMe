//! Registro dei comandi: da qui nascono palette, menu e scorciatoie.
//!
//! Le scorciatoie predefinite seguono la keymap di IntelliJ IDEA.

use developme_core::Movement;
use developme_plugin_api::PluginHost;
use gpui::{
    Action, App, Global, KeyBinding, KeyBindingContextPredicate, Keystroke, Menu, MenuItem,
    NoAction, OperatingSystem, actions,
};

use crate::{
    clone_project::Source, sdk::Kind, settings::Settings, start_screen::existing_projects,
    workspace::folder_name,
};

actions!(
    editor,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Complete,
        NextProblem,
        PreviousProblem,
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
        MoveLineDown,
        ToggleBreakpoint
    ]
);
actions!(
    workspace,
    [
        New,
        Open,
        NewProject,
        RecentProjects,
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
        Find,
        FindNext,
        FindPrevious,
        Replace,
        SearchInProject,
        ReplaceInProject,
        Format,
        OpenSdks,
        OpenSettings,
        RunSelected,
        DebugSelected,
        ChooseProcess,
        Resume,
        StepOver,
        StepInto,
        StepOut,
        Pause,
        ChooseShell,
        ChooseRun,
        StopRun,
        EditRunConfigurations,
        RestartAnalysis,
        ToggleAnalysis,
        FocusEditor,
        Quit,
        CheckUpdates,
        EditBreakpointCondition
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
pub struct DebugConfigurationNamed {
    pub name: String,
}

/// Collega il debugger a un processo già avviato.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct AttachProcess {
    pub id: u32,
    pub name: String,
    pub adapter: &'static str,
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

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct CloneProject {
    pub source: Source,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct OpenRecent {
    pub path: std::path::PathBuf,
}

/// Lo toglie dall'elenco dei recenti; i file restano.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct ForgetProject {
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

/// Mostra le versioni di Java, di Node o di npm.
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

/// Apre la finestra che scarica una versione, con `version` già scelta se si può.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct DownloadSdk {
    pub kind: Kind,
    pub version: Option<String>,
}

/// Chiede una cartella con un JDK o un Node già installato.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct AddSdk {
    pub kind: Kind,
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

/// Clic destro nel margine dei breakpoint. La riga parte da 0.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct BreakpointMenu {
    pub position: gpui::Point<gpui::Pixels>,
    pub path: std::path::PathBuf,
    pub line: usize,
}

#[derive(Clone, Copy, PartialEq)]
pub enum BreakpointAction {
    /// Lo mette, o lo toglie se c'è già.
    Toggle,
    ToggleEnabled,
    Condition,
    Go,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct BreakpointCommand {
    pub action: BreakpointAction,
    pub path: std::path::PathBuf,
    pub line: usize,
}

/// Clic destro su una riga delle variabili nel pannello Debug.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct VariableMenu {
    pub position: gpui::Point<gpui::Pixels>,
    pub row: u64,
}

/// Chiede il nuovo valore di una variabile del programma fermo.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct EditVariable {
    pub row: u64,
}

/// Aggiunge un'espressione a quelle osservate, o la toglie.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct WatchExpression {
    pub expression: String,
    pub watched: bool,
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
    /// Il plugin che lo mostra nel suo menu.
    menu: Option<String>,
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
            menu: None,
            default_keys: if mac { mac_keys } else { keys }.map(str::to_owned),
            context: match group == "Modifica" || id == "run.breakpoint" {
                true => EDITOR,
                false => None,
            },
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
        "file.recent",
        "Progetti recenti",
        "File",
        None,
        None,
        Box::new(RecentProjects),
    );
    add(
        "file.clone",
        "Clona da Git, GitHub o GitLab…",
        "File",
        None,
        None,
        Box::new(CloneProject {
            source: Source::Git,
        }),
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
        "app.update",
        "Cerca aggiornamenti…",
        "File",
        None,
        None,
        Box::new(CheckUpdates),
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
    let (keys, mac_keys) = both("f2");
    add(
        "edit.next-problem",
        "Errore successivo",
        "Modifica",
        keys,
        mac_keys,
        Box::new(NextProblem),
    );
    let (keys, mac_keys) = both("shift-f2");
    add(
        "edit.previous-problem",
        "Errore precedente",
        "Modifica",
        keys,
        mac_keys,
        Box::new(PreviousProblem),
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

    add(
        "edit.format",
        "Formatta il file",
        "Modifica",
        Some("ctrl-alt-l"),
        Some("cmd-alt-l"),
        Box::new(Format),
    );
    add(
        "edit.find",
        "Trova…",
        "Modifica",
        Some("ctrl-f"),
        Some("cmd-f"),
        Box::new(Find),
    );
    add(
        "edit.replace",
        "Sostituisci…",
        "Modifica",
        Some("ctrl-r"),
        Some("cmd-r"),
        Box::new(Replace),
    );
    add(
        "edit.find-next",
        "Occorrenza successiva",
        "Modifica",
        Some("f3"),
        Some("cmd-g"),
        Box::new(FindNext),
    );
    add(
        "edit.find-previous",
        "Occorrenza precedente",
        "Modifica",
        Some("shift-f3"),
        Some("cmd-shift-g"),
        Box::new(FindPrevious),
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
        "search.project",
        "Trova nel progetto…",
        "Cerca",
        Some("ctrl-shift-f"),
        Some("cmd-shift-f"),
        Box::new(SearchInProject),
    );
    add(
        "search.replace",
        "Sostituisci nel progetto…",
        "Cerca",
        Some("ctrl-shift-r"),
        Some("cmd-shift-r"),
        Box::new(ReplaceInProject),
    );
    add(
        "code.restart",
        "Riavvia l'analisi del codice",
        "Codice",
        None,
        None,
        Box::new(RestartAnalysis),
    );
    add(
        "code.toggle",
        "Attiva o disattiva l'analisi del codice",
        "Codice",
        None,
        None,
        Box::new(ToggleAnalysis),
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
        "view.debug",
        "Pannello Debug",
        "Vista",
        None,
        None,
        Box::new(ToggleTool {
            id: crate::docks::DEBUG.into(),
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
        "run.debug",
        "Debug",
        "Esegui",
        Some("shift-f9"),
        Some("ctrl-d"),
        Box::new(DebugSelected),
    );
    add(
        "run.attach",
        "Collega il debugger a un processo…",
        "Esegui",
        None,
        None,
        Box::new(ChooseProcess),
    );
    add(
        "run.resume",
        "Riprendi",
        "Esegui",
        Some("f9"),
        Some("cmd-alt-r"),
        Box::new(Resume),
    );
    let (keys, mac_keys) = both("f8");
    add(
        "run.step-over",
        "Passo sopra",
        "Esegui",
        keys,
        mac_keys,
        Box::new(StepOver),
    );
    let (keys, mac_keys) = both("f7");
    add(
        "run.step-into",
        "Passo dentro",
        "Esegui",
        keys,
        mac_keys,
        Box::new(StepInto),
    );
    let (keys, mac_keys) = both("shift-f8");
    add(
        "run.step-out",
        "Esci dalla funzione",
        "Esegui",
        keys,
        mac_keys,
        Box::new(StepOut),
    );
    add("run.pause", "Pausa", "Esegui", None, None, Box::new(Pause));
    add(
        "run.breakpoint",
        "Metti o togli un breakpoint",
        "Esegui",
        Some("ctrl-f8"),
        Some("cmd-f8"),
        Box::new(ToggleBreakpoint),
    );
    add(
        "run.breakpoint-condition",
        "Condizione del breakpoint…",
        "Esegui",
        Some("ctrl-shift-f8"),
        Some("cmd-shift-f8"),
        Box::new(EditBreakpointCondition),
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
    add(
        "run.npm",
        "Versione di npm…",
        "Esegui",
        None,
        None,
        Box::new(ChooseSdk { kind: Kind::Npm }),
    );
    add(
        "run.sdks",
        "Gestisci le versioni di Java e Node…",
        "Esegui",
        None,
        None,
        Box::new(OpenSdks),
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
        menu: manifest.menu.then(|| manifest.id.clone()),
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
        menu: None,
        default_keys: panel.default_keys.clone(),
        context: None,
        action: Box::new(ToggleTool {
            id: format!("{}.{}", manifest.id, panel.id),
        }),
    }));
    free_keys(&mut commands, cx.platform_info().os);
    cx.set_global(Registry(commands));
    apply(cx);
}

/// Toglie ai plugin le scorciatoie predefinite già prese, o che servono a scrivere.
fn free_keys(commands: &mut [Command], os: OperatingSystem) {
    let mut taken: Vec<_> = fixed()
        .iter()
        .filter_map(|(keys, _)| parse_keys(keys, os))
        .collect();
    for command in commands {
        let Some(keys) = command.default_keys.as_deref() else {
            continue;
        };
        let keys = parse_keys(keys, os).unwrap_or_default();
        if command.id.starts_with("plugin.") || command.id.starts_with("panel.") {
            let used = |other: &Keys| other.starts_with(&keys) || keys.starts_with(other);
            let writes = keys.first().is_none_or(|(modifiers, key)| {
                let function_key = key.len() > 1 && key.starts_with('f');
                !(modifiers.control || modifiers.alt || modifiers.platform || function_key)
            });
            if writes || taken.iter().any(used) {
                command.default_keys = None;
                continue;
            }
        }
        taken.push(keys);
    }
}

type Keys = Vec<(gpui::Modifiers, String)>;

/// Le combinazioni da premere, in un formato che si può confrontare.
fn parse_keys(keys: &str, os: OperatingSystem) -> Option<Keys> {
    keys.split_whitespace()
        .map(|keys| {
            let keystroke = Keystroke::parse_with_os(keys, os).ok()?;
            Some((keystroke.modifiers, keystroke.key))
        })
        .collect()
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

    set_system_menus(cx);
}

/// La barra dei menu di macOS. Va rifatta quando cambiano i progetti recenti.
pub fn set_system_menus(cx: &mut App) {
    let recent: Vec<_> = existing_projects(cx)
        .into_iter()
        .map(|path| MenuItem::action(folder_name(&path), OpenRecent { path }))
        .collect();
    let mut recent = Some(recent).filter(|recent| !recent.is_empty());
    let menus: Vec<_> = menus(cx)
        .into_iter()
        .map(|(title, commands)| {
            Menu::new(title).items(commands.into_iter().map(|command| match command {
                None => MenuItem::separator(),
                Some(command) if command.id == "file.recent" && recent.is_some() => {
                    let items = recent.take().unwrap_or_default();
                    MenuItem::submenu(Menu::new(command.title.clone()).items(items))
                }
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
                "file.recent",
                "file.clone",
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
                "app.update",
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
                "edit.format",
                "-",
                "edit.find",
                "edit.replace",
                "edit.find-next",
                "edit.find-previous",
                "edit.next-problem",
                "edit.previous-problem",
                "search.project",
                "search.replace",
                "-",
                "code.restart",
                "code.toggle",
            ],
        ),
        (
            "Esegui",
            &[
                "run.run",
                "run.choose",
                "run.stop",
                "-",
                "run.debug",
                "run.attach",
                "run.resume",
                "run.step-over",
                "run.step-into",
                "run.step-out",
                "run.pause",
                "run.breakpoint",
                "run.breakpoint-condition",
                "-",
                "run.edit",
                "run.java",
                "run.node",
                "run.npm",
                "run.sdks",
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
                "view.debug",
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
    // Un menu per ogni plugin che lo chiede. Gli altri comandi restano nella palette.
    let mut last = None;
    for command in commands.iter().filter(|command| command.menu.is_some()) {
        if last != command.menu.as_ref() {
            menus.push((command.group.clone(), Vec::new()));
            last = command.menu.as_ref();
        }
        if let Some((_, items)) = menus.last_mut() {
            items.push(Some(command));
        }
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
    let wanted = parse_keys(keys, os).ok_or_else(|| format!("scorciatoia non valida «{keys}»"))?;
    let taken_by = |other: &str| parse_keys(other, os).as_ref() == Some(&wanted);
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
