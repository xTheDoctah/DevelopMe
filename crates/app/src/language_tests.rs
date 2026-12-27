//! Il dialogo con i server dei linguaggi, con un server finto.

use std::{fs, path::PathBuf, sync::mpsc, time::Duration};

use async_channel::Sender;
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{
    commands::Save,
    lsp::{self, Client, Incoming},
    settings::Settings,
    tests::{all_plugins, click, open, press, temporary, text, wait_until},
    workspace::Workspace,
};

/// Un progetto con `a.ts` aperto e un server finto già pronto.
struct Bench {
    workspace: Entity<Workspace>,
    root: PathBuf,
    sent: mpsc::Receiver<Value>,
    server: Sender<Incoming>,
    _folders: [TempDir; 2],
}

impl Bench {
    fn new<'a>(
        source: &str,
        capabilities: Value,
        cx: &'a mut TestAppContext,
    ) -> (Self, &'a mut VisualTestContext) {
        let (config, folder) = (temporary(), temporary());
        fs::write(folder.path().join("a.ts"), source).unwrap();
        let (workspace, cx) = open(Some(folder.path()), all_plugins(), &config, cx);
        let root = workspace.read_with(cx, |workspace, cx| workspace.project(cx).unwrap());
        // Un server vero, se c'è nel sistema, non deve entrare nei test.
        cx.update(|_, cx| cx.global::<Settings>().trust(&root, false).unwrap());
        let (client, sent) = Client::fake();
        let (server, events) = async_channel::unbounded();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_path(&root.join("a.ts"), false, window, cx);
            workspace.connect_language(&root, client, events, window, cx);
        });
        let bench = Self {
            workspace,
            root,
            sent,
            server,
            _folders: [config, folder],
        };
        let hello = bench.next("initialize", cx);
        assert_eq!(hello["params"]["locale"], "it");
        assert_eq!(bench.status(cx).unwrap(), "TypeScript: avvio…");
        bench.answer(&hello, json!({ "capabilities": capabilities }), cx);
        bench.next("initialized", cx);
        (bench, cx)
    }

    /// Il prossimo messaggio per il server, che dev'essere questo.
    fn next(&self, method: &str, cx: &mut VisualTestContext) -> Value {
        cx.run_until_parked();
        let message = self.sent.try_recv();
        let message = message.unwrap_or_else(|_| panic!("manca {method}"));
        assert_eq!(message["method"], method, "{message}");
        message
    }

    fn nothing(&self, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        if let Ok(message) = self.sent.try_recv() {
            panic!("di troppo: {message}");
        }
    }

    fn say(&self, message: Value, cx: &mut VisualTestContext) {
        self.server.try_send(Incoming::Message(message)).unwrap();
        cx.run_until_parked();
    }

    fn answer(&self, request: &Value, result: Value, cx: &mut VisualTestContext) {
        self.say(json!({ "id": request["id"], "result": result }), cx);
    }

    fn uri(&self) -> String {
        lsp::uri_of(&self.root.join("a.ts"))
    }

    fn publish(&self, version: i64, found: Value, cx: &mut VisualTestContext) {
        let params = json!({ "uri": self.uri(), "version": version, "diagnostics": found });
        let method = "textDocument/publishDiagnostics";
        self.say(json!({ "method": method, "params": params }), cx);
    }

    fn status(&self, cx: &VisualTestContext) -> Option<String> {
        self.workspace
            .read_with(cx, |workspace, cx| workspace.language_status(cx))
    }

    fn problems(&self, cx: &VisualTestContext) -> Vec<String> {
        self.workspace.read_with(cx, |workspace, cx| {
            let editor = workspace.editor().read(cx);
            let found = editor.diagnostics.iter();
            let found = found.map(|one| editor.document.slice(one.range.clone()));
            found.collect()
        })
    }
}

fn pause(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(250));
    cx.run_until_parked();
}

fn at(line: usize, from: usize, to: usize) -> Value {
    json!({
        "start": { "line": line, "character": from },
        "end": { "line": line, "character": to },
    })
}

#[gpui::test]
fn text_is_sent_and_problems_come_back(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::new("let a = 1;\n", json!({ "textDocumentSync": 2 }), cx);
    let opened = bench.next("textDocument/didOpen", cx);
    let document = &opened["params"]["textDocument"];
    assert_eq!(document["uri"], bench.uri());
    assert_eq!(document["languageId"], "typescript");
    assert_eq!(document["text"], "let a = 1;\n");
    assert_eq!(bench.status(cx).unwrap(), "Nessun errore");

    let error = json!({ "range": at(0, 4, 5), "severity": 1, "message": "no", "code": 1 });
    let warning = json!({ "range": at(0, 8, 9), "severity": 2, "message": "mah" });
    let hint = json!({ "range": at(0, 0, 3), "severity": 4, "message": "const" });
    bench.publish(1, json!([error, warning, hint]), cx);
    assert_eq!(bench.problems(cx), ["a", "1"]);
    assert_eq!(bench.status(cx).unwrap(), "1 errore · 1 avviso");

    // Più tasti, un solo invio.
    cx.simulate_input("//");
    bench.nothing(cx);
    // Si riferisce al testo di prima: le posizioni sarebbero sbagliate.
    bench.publish(1, json!([]), cx);
    assert_eq!(bench.problems(cx).len(), 2);
    pause(cx);
    let changed = bench.next("textDocument/didChange", cx);
    assert_eq!(changed["params"]["textDocument"]["version"], 2);
    let text = &changed["params"]["contentChanges"][0]["text"];
    assert_eq!(text, "//let a = 1;\n");
    bench.nothing(cx);
    bench.publish(1, json!([]), cx);
    assert_eq!(bench.problems(cx).len(), 2);
    bench.publish(2, json!([]), cx);
    assert_eq!(bench.status(cx).unwrap(), "Nessun errore");

    cx.dispatch_action(Save);
    bench.next("textDocument/didSave", cx);
    let watched = bench.next("workspace/didChangeWatchedFiles", cx);
    assert_eq!(watched["params"]["changes"][0]["type"], 2);

    press("file.close", cx);
    let closed = bench.next("textDocument/didClose", cx);
    assert_eq!(closed["params"]["textDocument"]["uri"], bench.uri());
    assert_eq!(bench.status(cx), None);
}

#[gpui::test]
fn problems_are_asked_when_the_server_wants(cx: &mut TestAppContext) {
    let can = json!({ "diagnosticProvider": { "interFileDependencies": true } });
    let (bench, cx) = Bench::new("let a;\n", can, cx);
    bench.next("textDocument/didOpen", cx);
    let asked = bench.next("textDocument/diagnostic", cx);
    let error = json!({ "range": at(0, 4, 5), "severity": 1, "message": "no" });
    let report = json!({ "kind": "full", "items": [error] });
    bench.answer(&asked, report.clone(), cx);
    assert_eq!(bench.problems(cx), ["a"]);

    cx.simulate_input(" ");
    pause(cx);
    bench.next("textDocument/didChange", cx);
    let late = bench.next("textDocument/diagnostic", cx);
    cx.simulate_input(" ");
    bench.answer(&late, json!({ "kind": "full", "items": [] }), cx);
    assert_eq!(bench.problems(cx), ["a"], "una risposta superata non conta");
    pause(cx);
    bench.next("textDocument/didChange", cx);
    bench.next("textDocument/diagnostic", cx);

    // Le richieste del server hanno sempre una risposta.
    let ask = |id: i64, method: &str, params: Value| json!({ "id": id, "method": method, "params": params });
    bench.say(ask(7, "workspace/diagnostic/refresh", Value::Null), cx);
    let answer = bench.sent.try_recv().unwrap();
    assert_eq!(
        (&answer["id"], &answer["result"]),
        (&json!(7), &Value::Null)
    );
    bench.next("textDocument/diagnostic", cx);
    let items = json!({ "items": [{}, {}] });
    bench.say(ask(8, "workspace/configuration", items), cx);
    let answer = bench.sent.try_recv().unwrap();
    assert_eq!(answer["result"], json!([null, null]));
    bench.say(ask(9, "altro", Value::Null), cx);
    assert_eq!(bench.sent.try_recv().unwrap()["error"]["code"], -32601);
}

#[gpui::test]
fn completions_replace_the_dot_and_add_imports(cx: &mut TestAppContext) {
    let can = json!({
        "completionProvider": { "triggerCharacters": [".", " ", "*"], "resolveProvider": true },
    });
    let (bench, cx) = Bench::new("", can, cx);
    bench.next("textDocument/didOpen", cx);

    cx.simulate_input("conto.");
    let mut asked = Vec::new();
    cx.run_until_parked();
    while let Ok(message) = bench.sent.try_recv() {
        if message["method"] == "textDocument/completion" {
            asked.push(message);
        }
    }
    // La richiesta per la parola non impedisce quella dopo il punto.
    let asked = asked.pop().unwrap();
    assert_eq!(asked["params"]["position"]["character"], 6);
    assert_eq!(asked["params"]["context"]["triggerKind"], 2);
    // Intanto si continua a scrivere.
    cx.simulate_input("sa");
    let edit = json!({ "range": at(0, 5, 6), "newText": ".saldo" });
    let item = json!({ "label": "saldo", "kind": 5, "filterText": ".saldo", "textEdit": edit });
    bench.answer(
        &asked,
        json!({ "isIncomplete": false, "items": [item] }),
        cx,
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&bench.workspace, cx), "conto.saldo");

    // Un import si aggiunge in cima, e il cursore resta dov'è.
    let accept = |cx: &mut VisualTestContext| {
        while bench.sent.try_recv().is_ok() {}
        cx.simulate_input("\n");
        cx.simulate_input("apri");
        cx.run_until_parked();
        let mut asked = None;
        while let Ok(message) = bench.sent.try_recv() {
            if message["method"] == "textDocument/completion" {
                asked = Some(message);
            }
        }
        let asked = asked.unwrap();
        let origin = json!({ "description": "./conto" });
        let item = json!({ "label": "apriConto", "kind": 3, "labelDetails": origin });
        bench.answer(&asked, json!([item]), cx);
        cx.simulate_keystrokes("enter");
        let resolve = bench.next("completionItem/resolve", cx);
        assert_eq!(resolve["params"]["label"], "apriConto");
        resolve
    };
    let import = "import { apriConto } from './conto';\n";
    let edits = json!([{ "range": at(0, 0, 0), "newText": import }]);
    let more = json!({ "label": "apriConto", "additionalTextEdits": edits });
    let resolve = accept(cx);
    bench.answer(&resolve, more.clone(), cx);
    cx.simulate_input("()");
    let expected = format!("{import}conto.saldo\napriConto()");
    assert_eq!(text(&bench.workspace, cx), expected);

    // Il testo sopra è cambiato: l'import finirebbe nel posto sbagliato.
    let resolve = accept(cx);
    let editor = bench
        .workspace
        .read_with(cx, |workspace, _| workspace.editor().clone());
    editor.update_in(cx, |editor, window, cx| {
        let edit = developme_core::TextEdit {
            range: 0..0,
            text: "// ".into(),
        };
        editor.document.apply_edits(vec![edit]).unwrap();
        editor.changed(window, cx);
    });
    bench.answer(&resolve, more, cx);
    assert_eq!(text(&bench.workspace, cx).matches("import").count(), 1);
    assert!((bench.workspace).read_with(cx, |workspace, _| workspace.shows_error()));
}

#[gpui::test]
fn a_dead_server_is_not_restarted_alone(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::new("let a;\n", json!({}), cx);
    bench.next("textDocument/didOpen", cx);
    let error = json!({ "range": at(0, 4, 5), "severity": 1, "message": "no" });
    bench.publish(1, json!([error]), cx);
    bench
        .server
        .try_send(Incoming::Closed("rotto".into()))
        .unwrap();
    cx.run_until_parked();
    assert!(bench.problems(cx).is_empty());
    assert_eq!(bench.status(cx).unwrap(), "TypeScript: fermo");
    assert!((bench.workspace).read_with(cx, |workspace, _| workspace.shows_error()));
    bench.next("shutdown", cx);
    bench.next("exit", cx);
    (bench.workspace).update_in(cx, |workspace, window, cx| {
        workspace.refresh_all(window, cx)
    });
    cx.simulate_input("x");
    pause(cx);
    assert_eq!(bench.status(cx).unwrap(), "TypeScript: fermo");

    click("language", cx);
    click("item-code.restart", cx);
    cx.run_until_parked();
    assert_ne!(bench.status(cx).as_deref(), Some("TypeScript: fermo"));
}

#[gpui::test]
fn nothing_runs_without_permission(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let package = folder.path().join("node_modules/typescript");
    fs::create_dir_all(package.join("bin")).unwrap();
    fs::write(package.join("package.json"), r#"{ "version": "7.0.0" }"#).unwrap();
    // Finisce subito: per il test basta sapere che è partito.
    fs::write(package.join("bin/tsc"), "").unwrap();
    fs::write(folder.path().join("a.ts"), "let a;").unwrap();
    // Dove Node manca, un programma finto che non si avvia.
    let programs = temporary();
    let node = programs
        .path()
        .join(format!("node{}", std::env::consts::EXE_SUFFIX));
    fs::write(&node, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let (workspace, cx) = open(Some(folder.path()), all_plugins(), &config, cx);
    let root = workspace.read_with(cx, |workspace, cx| workspace.project(cx).unwrap());
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.formatters = vec![programs.path().to_owned()];
        workspace.open_path(&root.join("a.ts"), false, window, cx);
    });
    cx.run_until_parked();
    let status = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| workspace.language_status(cx).unwrap())
    };
    let trusted =
        |cx: &mut VisualTestContext| cx.update(|_, cx| cx.global::<Settings>().trusted(&root));
    assert!(cx.has_pending_prompt());
    assert_eq!(status(cx), "TypeScript: da attivare");
    cx.simulate_prompt_answer("Non per questo progetto");
    cx.run_until_parked();
    assert_eq!(status(cx), "TypeScript: spento");
    assert_eq!(trusted(cx), Some(false));
    assert!(config.path().join("trusted.json").is_file());
    let names = fs::read_dir(&root).unwrap();
    let names = names.map(|entry| entry.unwrap().file_name());
    assert!(
        names
            .into_iter()
            .all(|name| name != "trusted.json" && name != ".devme")
    );

    // Non si chiede più; si cambia idea con il comando.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.refresh_all(window, cx);
        workspace.reconcile_languages(window, cx);
    });
    cx.run_until_parked();
    assert!(!cx.has_pending_prompt());
    click("language", cx);
    click("item-code.toggle", cx);
    assert_eq!(trusted(cx), Some(true));
    wait_until(cx, |cx| status(cx) == "TypeScript: fermo");
}

/// Con un server vero: `FUCINA_TS_PROJECT` contiene `src/conto.ts`, che esporta `apriConto`.
#[gpui::test]
#[ignore = "serve un progetto con TypeScript installato"]
fn a_real_server_finds_problems_and_imports(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let project = PathBuf::from(std::env::var_os("FUCINA_TS_PROJECT").unwrap());
    let config = temporary();
    let (workspace, cx) = open(Some(&project), all_plugins(), &config, cx);
    let root = workspace.read_with(cx, |workspace, cx| workspace.project(cx).unwrap());
    cx.update(|_, cx| cx.global::<Settings>().trust(&root, true).unwrap());
    // Un file nuovo: sul disco resta vuoto, e alla fine sparisce.
    let file = tempfile::Builder::new()
        // Quelli che cominciano con un punto non fanno parte del progetto.
        .prefix("prova")
        .suffix(".ts")
        .tempfile_in(root.join("src"))
        .unwrap();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(file.path(), false, window, cx)
    });
    let status =
        |cx: &VisualTestContext| workspace.read_with(cx, |this, cx| this.language_status(cx));
    wait_until(cx, |cx| status(cx).as_deref() == Some("Nessun errore"));
    cx.simulate_input("let a: number = 'x';");
    wait_until(cx, |cx| {
        pause(cx);
        status(cx).as_deref() == Some("1 errore")
    });
    cx.simulate_keystrokes("enter");
    cx.simulate_input("apriCont");
    wait_until(cx, |cx| {
        workspace.read_with(cx, |workspace, cx| {
            let completion = &workspace.editor().read(cx).completion;
            (completion.as_ref()).is_some_and(|found| found.items[0].label == "apriConto")
        })
    });
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| {
        text(&workspace, cx).starts_with("import { apriConto }")
    });
    assert!(text(&workspace, cx).ends_with("apriConto"));
}
