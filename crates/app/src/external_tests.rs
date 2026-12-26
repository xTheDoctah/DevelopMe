//! I plugin esterni nell'editor vero: installazione, permessi, aggiornamento e rimozione.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::LazyLock,
};

use developme_plugin_api::{API_VERSION, Action, DocumentSnapshot, Manifest, Plugin, PluginHost};
use gpui::{Entity, TestAppContext, VisualTestContext};
use tempfile::TempDir;

use crate::{
    commands::{self, RunPluginCommand},
    external_plugins,
    settings::Settings,
    tests::{click, press, temporary, text},
    workspace::Workspace,
};

#[path = "../../plugin-wasm/tests/build/mod.rs"]
mod build;

static FIRST: LazyLock<Vec<u8>> = LazyLock::new(|| build::build("developme-plugin-fixture", &[]));
static UPDATED: LazyLock<Vec<u8>> =
    LazyLock::new(|| build::build("developme-plugin-fixture", &["updated"]));

/// Apre l'editor come fa `main`, con i soli plugin inclusi in `host`.
fn start<'a>(
    host: impl FnOnce(&mut Settings) -> PluginHost,
    project: &Path,
    config: &TempDir,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    let host = cx.update(|cx| {
        let mut settings = Settings::load(config.path().to_owned(), cx);
        let mut host = host(&mut settings);
        cx.set_global(settings);
        external_plugins::start(&mut host, cx);
        commands::init(&host, cx);
        host
    });
    let project = project.to_owned();
    cx.add_window_view(|window, cx| Workspace::new(Some(project), host, window, cx))
}

fn project() -> TempDir {
    let folder = temporary();
    fs::write(folder.path().join("dati.txt"), "perché").unwrap();
    folder
}

fn file(folder: &TempDir, name: &str, module: &[u8]) -> PathBuf {
    let path = folder.path().join(name);
    fs::write(&path, module).unwrap();
    path
}

fn message(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> String {
    workspace.read_with(cx, |workspace, _| {
        workspace.message_text().unwrap_or_default()
    })
}

/// L'esito mostrato nelle impostazioni.
fn outcome(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> String {
    workspace.read_with(cx, |workspace, cx| {
        let (settings, _) = workspace.settings.as_ref().unwrap();
        let message = settings.read(cx).message.as_ref();
        message.map_or(String::new(), |(text, _)| text.to_string())
    })
}

fn open_plugins(cx: &mut VisualTestContext) {
    press("app.settings", cx);
    cx.run_until_parked();
    click("section-Plugin", cx);
    cx.run_until_parked();
    // In fondo all'elenco, che con tutti i plugin inclusi può non entrare nella finestra.
}

/// Sceglie il file e si ferma alla richiesta di consenso.
fn choose(path: &Path, cx: &mut VisualTestContext) {
    click("install-plugin", cx);
    cx.simulate_path_prompt_response(|_| Some(vec![path.to_owned()]));
    cx.run_until_parked();
}

fn accept(cx: &mut VisualTestContext) {
    click("accept-plugin", cx);
    cx.run_until_parked();
}

fn run(plugin: &str, command: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("escape");
    cx.dispatch_action(RunPluginCommand {
        plugin: plugin.into(),
        command: command.into(),
    });
    cx.run_until_parked();
}

fn has(plugin: &str, workspace: &Entity<Workspace>, cx: &VisualTestContext) -> bool {
    workspace.read_with(cx, |workspace, _| {
        let tool = format!("{plugin}.");
        let tools = workspace
            .tools
            .iter()
            .any(|tool_| tool_.id.starts_with(&tool));
        assert_eq!(tools, workspace.plugins.contains(plugin));
        tools
    })
}

fn none(_: &mut Settings) -> PluginHost {
    PluginHost::default()
}

#[gpui::test]
fn a_plugin_is_installed_updated_and_removed_without_restarting(cx: &mut TestAppContext) {
    let (config, downloads, project) = (temporary(), temporary(), project());
    let (workspace, cx) = start(none, project.path(), &config, cx);
    open_plugins(cx);
    let first = file(&downloads, "primo.wasm", &FIRST);
    choose(&first, cx);
    // Finché non accetto non succede nulla.
    assert!(!has("prova", &workspace, cx));
    assert!(!config.path().join("plugins").exists());
    click("refuse-plugin", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("consent").is_none());

    choose(&first, cx);
    // Conta ciò che si è letto, non ciò che il file diventa mentre l'utente decide.
    fs::write(&first, "altro").unwrap();
    accept(cx);
    assert_eq!(outcome(&workspace, cx), "Plugin installato: Prova esterna");
    assert!(has("prova", &workspace, cx));
    let installed = config.path().join("plugins/prova.wasm");
    assert_eq!(fs::read(&installed).unwrap(), *FIRST);

    run("prova", "read", cx);
    assert_eq!(message(&workspace, cx), r#"Prova esterna: Some("perché")"#);
    run("prova", "write", cx);
    assert_eq!(
        fs::read_to_string(project.path().join("nuova/a.txt")).unwrap(),
        "scritto"
    );
    assert!(message(&workspace, cx).contains("written: Process"));
    run("prova", "edit", cx);
    assert_eq!(text(&workspace, cx), "Ciao ");
    run("prova", "remember", cx);
    run("prova", "run", cx);
    assert!(message(&workspace, cx).contains("non ha dichiarato il permesso «Eseguire programmi»"));

    // Un aggiornamento con un permesso in più lo segnala, e chiede di nuovo.
    open_plugins(cx);
    choose(&file(&downloads, "nuovo.wasm", &UPDATED), cx);
    let old = workspace.read_with(cx, |workspace, cx| {
        let (settings, _) = workspace.settings.as_ref().unwrap();
        let candidate = settings.read(cx).candidate.as_ref().unwrap();
        assert_eq!(candidate.manifest.version, "1.1.0");
        assert_eq!(candidate.permissions.len(), 5);
        candidate.installed.clone().unwrap()
    });
    assert_eq!((old.version.as_str(), old.permissions.len()), ("1.0.0", 4));
    accept(cx);
    assert_eq!(outcome(&workspace, cx), "Plugin aggiornato: Prova esterna");
    assert_eq!(fs::read(&installed).unwrap(), *UPDATED);
    // Ricorda ancora ciò che aveva memorizzato la versione di prima.
    run("prova", "describe", cx);
    assert!(message(&workspace, cx).contains(r#"{"chiave": "valore"}"#));

    open_plugins(cx);
    click("remove-prova", cx);
    cx.run_until_parked();
    cx.simulate_prompt_answer("Rimuovi");
    cx.run_until_parked();
    assert!(!has("prova", &workspace, cx) && !installed.exists());
    cx.update(|_, cx| {
        let preferences = cx.global::<Settings>().preferences();
        assert!(!preferences.plugin_settings.contains_key("prova"));
        assert!(
            !commands::all(cx)
                .iter()
                .any(|command| command.id.contains("prova"))
        );
    });
}

#[gpui::test]
fn a_plugin_is_turned_off_and_restarted(cx: &mut TestAppContext) {
    let (config, downloads, project) = (temporary(), temporary(), project());
    let (workspace, cx) = start(none, project.path(), &config, cx);
    open_plugins(cx);
    choose(&file(&downloads, "a.wasm", &FIRST), cx);
    accept(cx);
    click("toggle-prova", cx);
    cx.run_until_parked();
    assert!(!has("prova", &workspace, cx));
    click("toggle-prova", cx);
    cx.run_until_parked();
    assert!(has("prova", &workspace, cx));

    // Fermato da un errore, l'editor continua e l'interruttore lo fa ripartire.
    run("prova", "panic", cx);
    assert!(message(&workspace, cx).contains("rotto apposta"));
    run("prova", "read", cx);
    assert!(message(&workspace, cx).contains("si riattiva"));
    open_plugins(cx);
    click("toggle-prova", cx);
    cx.run_until_parked();
    run("prova", "read", cx);
    assert_eq!(message(&workspace, cx), r#"Prova esterna: Some("perché")"#);

    // Una catena di aggiornamenti senza fine non blocca la finestra.
    run("prova", "refresh", cx);
    assert!(message(&workspace, cx).contains("sé stesso"));
}

#[gpui::test]
fn a_replaced_file_loses_its_permissions(cx: &mut TestAppContext) {
    let (config, downloads, project) = (temporary(), temporary(), project());
    {
        let (_, cx) = start(none, project.path(), &config, cx);
        open_plugins(cx);
        choose(&file(&downloads, "a.wasm", &FIRST), cx);
        accept(cx);
    }
    // All'avvio successivo riparte da solo.
    {
        let (workspace, cx) = start(none, project.path(), &config, cx);
        assert!(has("prova", &workspace, cx));
    }
    let plugins = config.path().join("plugins");
    fs::write(plugins.join("prova.wasm"), &*UPDATED).unwrap();
    fs::write(plugins.join("estraneo.wasm"), "x").unwrap();
    let (workspace, cx) = start(none, project.path(), &config, cx);
    assert!(!has("prova", &workspace, cx));
    assert!(message(&workspace, cx).contains("il file è cambiato"));
    open_plugins(cx);
    assert!(cx.debug_bounds("unknown-0").is_some());
    // Nemmeno riattivarlo basta: bisogna rivederlo e accettarlo.
    click("toggle-prova", cx);
    cx.run_until_parked();
    assert!(!has("prova", &workspace, cx));
    click("review-prova", cx);
    cx.run_until_parked();
    accept(cx);
    assert!(has("prova", &workspace, cx));
}

#[gpui::test]
fn shortcuts_already_taken_stay_with_the_editor(cx: &mut TestAppContext) {
    let (config, downloads, project) = (temporary(), temporary(), project());
    let (_, cx) = start(none, project.path(), &config, cx);
    open_plugins(cx);
    choose(&file(&downloads, "a.wasm", &FIRST), cx);
    accept(cx);
    cx.update(|_, cx| {
        let keys = |id: &str| {
            let command = commands::all(cx).iter().find(|command| command.id == id);
            commands::keys_of(command.unwrap(), cx)
        };
        assert_eq!(keys("plugin.prova.describe"), None);
        assert_eq!(keys("plugin.prova.read"), None);
        assert!(keys("plugin.prova.write").is_some());
        assert!(keys("file.save-all").is_some());
    });
}

#[gpui::test]
fn an_included_plugin_cannot_be_impersonated(cx: &mut TestAppContext) {
    let (config, downloads, project) = (temporary(), temporary(), project());
    let module = build::build("developme-plugin-never-lost-again", &[]);
    let (workspace, cx) = start(crate::plugins, project.path(), &config, cx);
    let path = file(&downloads, "a.wasm", &module);
    let error = cx.update(|_, cx| {
        let external = cx.global::<external_plugins::ExternalPlugins>();
        assert!(external.inspect(Path::new("manca.wasm")).is_err());
        external.inspect(&path).err().unwrap()
    });
    assert!(error.contains("fa parte di Fucina"), "{error}");
    workspace.read_with(cx, |workspace, _| {
        assert!(workspace.plugins.contains("never-lost-again"));
    });
}

/// Al posto di Claude: accetta ogni compito e lo annota.
struct Assistant(Rc<RefCell<Vec<String>>>);

impl Plugin for Assistant {
    fn manifest(&self) -> Manifest {
        Manifest {
            api_version: API_VERSION,
            id: "claude".into(),
            name: "Claude".into(),
            version: "1".into(),
            menu: false,
            commands: Vec::new(),
            panels: Vec::new(),
        }
    }

    fn run_command(&mut self, _: &str, _: &DocumentSnapshot) -> Result<Vec<Action>, String> {
        unreachable!()
    }

    fn on_task(&mut self, text: &str, _: &DocumentSnapshot) -> Result<Vec<Action>, String> {
        self.0.borrow_mut().push(text.into());
        Ok(Vec::new())
    }
}

/// Lo stesso codice del plugin incluso, installato da un file.
#[gpui::test]
fn never_lost_again_works_from_a_file(cx: &mut TestAppContext) {
    let (config, downloads, project) = (temporary(), temporary(), project());
    let todo = project.path().join("TODO.md");
    fs::write(&todo, "- [x] Prima\n- [ ] Seconda è\n").unwrap();
    let tasks = Rc::new(RefCell::new(Vec::new()));
    let assistant = Assistant(tasks.clone());
    let host = |_: &mut Settings| {
        let mut host = PluginHost::default();
        host.register(Box::new(assistant)).unwrap();
        host
    };
    let (workspace, cx) = start(host, project.path(), &config, cx);
    open_plugins(cx);
    let module = build::build("developme-plugin-never-lost-again", &[]);
    choose(&file(&downloads, "a.wasm", &module), cx);
    accept(cx);
    cx.simulate_keystrokes("escape");
    let status = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, _| {
            workspace.status_of("never-lost-again").map(str::to_owned)
        })
    };
    assert_eq!(status(cx).as_deref(), Some("TODO 1/2"));

    click("tool-never-lost-again.todo", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("summary").is_some());
    click("row-0:Seconda è", cx);
    cx.run_until_parked();
    assert_eq!(tasks.borrow().len(), 1);
    assert!(tasks.borrow()[0].contains("Seconda è"));
    let written = fs::read_to_string(&todo).unwrap();
    assert_eq!(written, "- [x] Prima\n- [~] Seconda è\n");

    // Rilegge il file quando l'assistente lo cambia.
    fs::write(&todo, written.replace("[~]", "[x]")).unwrap();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.refresh_all(window, cx)
    });
    cx.run_until_parked();
    assert_eq!(status(cx).as_deref(), Some("TODO 2/2"));
    let memory: BTreeMap<_, _> = cx.update(|_, cx| {
        cx.global::<Settings>()
            .preferences()
            .plugin_settings
            .clone()
    });
    assert!(memory.is_empty());
}
