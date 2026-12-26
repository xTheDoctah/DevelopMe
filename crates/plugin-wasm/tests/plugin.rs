//! Un plugin vero, compilato in `.wasm`, attraverso lo stesso [`PluginHost`] dell'editor.

mod build;

use std::{collections::BTreeMap, fs, path::PathBuf, sync::LazyLock, time::Instant};

use developme_plugin_api::{
    Action, DocumentSnapshot, Event, PanelEvent, PluginHost, ProcessOutput, Response,
    external::Permission,
};
use developme_plugin_wasm::{Health, MAX_DOCUMENT, WasmPlugin};
use tempfile::TempDir;

static MODULE: LazyLock<Vec<u8>> = LazyLock::new(|| build::build("developme-plugin-fixture", &[]));

struct Setup {
    folder: TempDir,
    host: PluginHost,
    document: DocumentSnapshot,
    health: Health,
}

impl Setup {
    fn run(&mut self, command: &str) -> Result<Vec<Action>, String> {
        self.host.run_command("prova", command, &self.document)
    }

    fn emit(&mut self, event: Event) -> Vec<Result<Vec<Action>, String>> {
        let mut responses = Vec::new();
        self.host.emit(event, self.document.clone(), |_, response| {
            responses.push(response);
            self.document.clone()
        });
        responses
    }

    fn project(&self) -> PathBuf {
        self.folder.path().join("progetto")
    }

    /// Il motivo per cui il plugin si è fermato, che l'utente deve leggere.
    fn assert_stopped(&self, response: Result<Vec<Action>, String>, reason: &str) {
        let actions = response.unwrap();
        let Some(Action::ShowError(shown)) = actions.last() else {
            panic!("{actions:?}");
        };
        assert!(shown.starts_with("Prova esterna si è fermato"), "{shown}");
        assert!(shown.contains(reason), "{shown}");
        assert!(actions.contains(&Action::SetStatus(None)));
        assert!(self.health.borrow().as_ref().unwrap().contains(reason));
    }
}

fn setup() -> Setup {
    setup_with(&BTreeMap::new())
}

fn setup_with(memory: &BTreeMap<String, String>) -> Setup {
    use developme_plugin_api::Plugin;
    let folder = tempfile::tempdir().unwrap();
    let project = folder.path().join("progetto");
    fs::create_dir_all(project.join(".git/hooks")).unwrap();
    fs::write(project.join("dati.txt"), "perché").unwrap();
    fs::write(folder.path().join("fuori.txt"), "segreto").unwrap();
    let mut plugin = WasmPlugin::load(&MODULE, project.join("configurazione")).unwrap();
    let permissions = plugin.permissions().to_vec();
    plugin.grant(&permissions).unwrap();
    plugin.restore(memory);
    let health = plugin.health();
    let mut host = PluginHost::default();
    host.register(Box::new(plugin)).unwrap();
    let document = DocumentSnapshot {
        path: Some(project.join("dati.txt")),
        text: "perché «no»".into(),
        selection: 0..7,
        project: Some(project),
        unsaved_files: 2,
    };
    Setup {
        folder,
        host,
        document,
        health,
    }
}

fn message(response: Result<Vec<Action>, String>) -> String {
    match response.as_deref() {
        Ok([Action::ShowMessage(text)]) => text.clone(),
        _ => panic!("{response:?}"),
    }
}

#[test]
fn every_method_reaches_the_plugin() {
    let memory = BTreeMap::from([("chiave".to_owned(), "è".to_owned())]);
    let mut setup = setup_with(&memory);
    let (manifest, _) = setup.host.commands().next().unwrap();
    assert_eq!(manifest.name, "Prova esterna");
    assert_eq!(setup.host.panels().count(), 1);

    // Il documento e la memoria arrivano interi.
    let described = message(setup.run("describe"));
    assert!(described.contains("perché «no»") && described.contains(r#"{"chiave": "è"}"#));
    assert_eq!(setup.run("fail"), Err("Prova esterna: non mi va".into()));

    assert!(!setup.host.wants_typing());
    setup.run("type").unwrap();
    assert!(setup.host.wants_typing());
    let typing = setup.host.typing(&setup.document);
    let suggestion = Action::Suggest("PERCHÉ «NO»".into());
    assert_eq!(typing, [("prova".into(), Ok(vec![suggestion]))]);

    let saved = setup.emit(Event::DocumentSaved);
    assert_eq!(saved, [Ok(vec![Action::SetStatus(Some("salvato".into()))])]);
    assert!(setup.emit(Event::DocumentOpened).is_empty());

    let output = Response::Process(ProcessOutput::default());
    let answer = (setup.host).respond("prova", "fine", output, &setup.document);
    assert!(message(answer).starts_with("Prova esterna: fine: Process("));

    let task = setup.host.assign("prova", "leggi", &setup.document);
    assert_eq!(message(task), "Prova esterna: compito: leggi");
    let task = setup.host.assign("prova", "no", &setup.document);
    assert_eq!(task, Err("Prova esterna: non lo faccio".into()));

    let event = PanelEvent::RowActivated("a".into());
    let panel = (setup.host).panel_event("prova", "panel", event, &setup.document);
    let Ok([Action::SetPanel { content, .. }]) = panel.as_deref() else {
        panic!("{panel:?}");
    };
    assert_eq!(content.empty, r#"RowActivated("a")"#);
}

#[test]
fn files_are_read_only_inside_the_project() {
    let mut setup = setup();
    assert_eq!(
        message(setup.run("read")),
        r#"Prova esterna: Some("perché")"#
    );
    let error = setup.run("read-outside").unwrap_err();
    assert!(error.contains("fuori dal progetto"), "{error}");
    fs::remove_file(setup.project().join("dati.txt")).unwrap();
    assert_eq!(message(setup.run("read")), "Prova esterna: None");
    #[cfg(unix)]
    {
        let link = setup.project().join("dati.txt");
        std::os::unix::fs::symlink(setup.folder.path().join("fuori.txt"), link).unwrap();
        assert!(setup.run("read").unwrap_err().contains("fuori"));
    }
    setup.document.project = None;
    assert!(setup.run("read").unwrap_err().contains("progetto aperto"));
}

#[test]
fn the_editor_configuration_is_never_readable() {
    let mut setup = setup();
    let folder = setup.project().join("configurazione");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("dati.txt"), "x").unwrap();
    // Come aprire per progetto la cartella che la contiene.
    setup.document.project = Some(folder);
    assert!(setup.run("read").unwrap_err().contains("configurazione"));
    assert!(setup.run("write").unwrap_err().contains("configurazione"));
}

#[test]
fn paths_outside_the_project_are_refused() {
    let mut setup = setup();
    let expected = setup.project().join("nuova/a.txt");
    let accepted = setup.run("write").unwrap();
    assert!(matches!(&accepted[..], [Action::WriteFile { path, .. }] if *path == expected));
    for command in [
        "write-outside",
        "open-outside",
        "record-outside",
        "row-outside",
    ] {
        let error = setup.run(command).unwrap_err();
        assert!(error.contains("fuori dal progetto"), "{command}: {error}");
    }
    let error = setup.run("write-hidden").unwrap_err();
    assert!(error.contains("nascosto"), "{error}");
    // Un'azione rifiutata non ferma il plugin.
    assert!(setup.run("describe").is_ok());
}

#[test]
fn undeclared_permissions_are_refused() {
    let mut setup = setup();
    for command in ["run", "converse"] {
        let error = setup.run(command).unwrap_err();
        assert!(error.contains("«Eseguire programmi»"), "{error}");
    }
    assert!(setup.run("flood").unwrap_err().contains("100 azioni"));
    assert!(setup.run("remember").is_ok());
    assert!(setup.run("remember-much").unwrap_err().contains("256 KB"));

    // Senza il consenso dell'utente non vale nemmeno ciò che è dichiarato.
    let mut plugin = WasmPlugin::load(&MODULE, PathBuf::new()).unwrap();
    let error = plugin.grant(&[Permission::ReadProject]).unwrap_err();
    assert!(error.contains("mai accettato"), "{error}");
    let mut host = PluginHost::default();
    host.register(Box::new(plugin)).unwrap();
    for command in ["edit", "write", "assign", "read"] {
        let error = (host.run_command("prova", command, &setup.document)).unwrap_err();
        assert!(error.contains("permesso"), "{command}: {error}");
    }
}

#[test]
fn a_misbehaving_plugin_stops_without_blocking() {
    for (command, reason) in [
        ("panic", "rotto apposta"),
        ("loop", "non ha risposto entro 2 secondi"),
        ("allocate", "più di 128 MB"),
        ("recurse", "si è richiamato all'infinito"),
    ] {
        let mut setup = setup();
        let start = Instant::now();
        let response = setup.run(command);
        assert!(start.elapsed().as_secs() < 5, "{command}");
        setup.assert_stopped(response, reason);
        // Da qui in poi tace, tranne per ciò che l'utente gli chiede.
        assert!(setup.emit(Event::WindowActivated).is_empty());
        assert!(!setup.host.wants_typing());
        assert!(setup.run("describe").unwrap_err().contains("si riattiva"));
    }
}

#[test]
fn a_task_that_breaks_the_plugin_is_refused() {
    let mut setup = setup();
    let task = setup.host.assign("prova", "panic", &setup.document);
    assert!(task.unwrap_err().contains("si è fermato"));
    let response = setup.emit(Event::WindowActivated).remove(0);
    setup.assert_stopped(response, "rotto apposta");
}

#[test]
fn errors_while_restoring_are_shown_later() {
    let memory = BTreeMap::from([("panic".to_owned(), String::new())]);
    let mut setup = setup_with(&memory);
    let response = setup.emit(Event::ProjectChanged).remove(0);
    setup.assert_stopped(response, "memoria rovinata");
}

#[test]
fn a_chain_of_refreshes_is_interrupted() {
    let mut setup = setup();
    setup.run("refresh").unwrap();
    for _ in 0..200 {
        let response = setup.emit(Event::WindowActivated).remove(0);
        if setup.health.borrow().is_some() {
            setup.assert_stopped(response, "sé stesso");
            return;
        }
    }
    panic!("non si ferma");
}

#[test]
fn a_plugin_that_slows_the_editor_is_stopped() {
    let mut setup = setup();
    fs::write(setup.project().join("grande.txt"), "x".repeat(7 << 20)).unwrap();
    for _ in 0..200 {
        let response = setup.run("busy");
        if setup.health.borrow().is_some() {
            let reason = setup.health.borrow().clone().unwrap();
            let expected = ["rallenta", "non ha risposto"];
            assert!(expected.iter().any(|text| reason.contains(text)));
            return setup.assert_stopped(response, &reason);
        }
    }
    panic!("non si ferma");
}

#[test]
fn large_documents_are_not_sent() {
    let mut setup = setup();
    setup.document.text = "\"è\" ".repeat(MAX_DOCUMENT / 5);
    let start = Instant::now();
    assert!(setup.run("edit").is_ok());
    eprintln!("Un documento di {MAX_DOCUMENT} byte: {:?}", start.elapsed());
    setup.document.text = "x".repeat(MAX_DOCUMENT + 1);
    assert!(setup.run("edit").unwrap_err().contains("4 MB"));
    assert!(setup.emit(Event::DocumentSaved).is_empty());
}

#[test]
fn the_example_works() {
    use developme_plugin_api::Plugin;
    let project = tempfile::tempdir().unwrap();
    fs::write(project.path().join("README.md"), "tre parole qui").unwrap();
    let module = build::build("conta-parole", &[]);
    let mut plugin = WasmPlugin::load(&module, PathBuf::new()).unwrap();
    assert_eq!(plugin.permissions(), [Permission::ReadProject]);
    plugin.grant(&[Permission::ReadProject]).unwrap();
    let document = DocumentSnapshot {
        path: None,
        text: String::new(),
        selection: 0..0,
        project: Some(project.path().to_owned()),
        unsaved_files: 0,
    };
    let counted = plugin.run_command("readme", &document);
    assert_eq!(message(counted), "Conta parole: README.md ha 3 parole");
}
