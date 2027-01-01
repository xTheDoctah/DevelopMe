//! La sessione di debug e il suo pannello, con un adapter finto e con quelli veri.

mod values;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
};

use async_channel::Sender;
use developme_plugin_api::DockSide;
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{
    commands::CloseFolder,
    dap::{Client, Incoming},
    debug_session::State,
    run::{self, RunConfiguration},
    tests::{all_plugins, click, open, press, temporary},
    workspace::Workspace,
};

mod page;
mod peers;

fn state(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> State {
    workspace.read_with(cx, |workspace, cx| workspace.debugger.read(cx).state())
}

fn output(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> String {
    workspace.read_with(cx, |workspace, cx| {
        workspace.debug_panel.read(cx).output(cx)
    })
}

/// Le variabili che si vedono, rientrate: `nome = valore`.
fn rows(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<String> {
    workspace.read_with(cx, |workspace, cx| {
        let session = workspace.debugger.read(cx).session();
        let rows = session.map_or(&[][..], |session| &session.rows).iter();
        let rows = rows.map(|row| format!("{}{}={}", " ".repeat(row.depth), row.name, row.value));
        rows.collect()
    })
}

fn message(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> String {
    workspace.read_with(cx, |workspace, _| {
        workspace.message_text().unwrap_or_default()
    })
}

/// Il nome del file attivo e la riga evidenziata, da 0.
fn execution(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> (String, Option<usize>) {
    workspace.read_with(cx, |workspace, cx| {
        let editor = workspace.editor().read(cx);
        let name = editor.document.path().and_then(Path::file_name);
        let name = name.unwrap_or_default().to_string_lossy().into_owned();
        (name, editor.execution_line)
    })
}

fn toggle(workspace: &Entity<Workspace>, path: &Path, line: usize, cx: &mut VisualTestContext) {
    workspace.update(cx, |workspace, cx| {
        (workspace.breakpoints).update(cx, |breakpoints, cx| breakpoints.toggle(path, line, cx))
    });
    cx.run_until_parked();
}

/// Un progetto con due file, un breakpoint in ciascuno e un adapter finto.
struct Bench {
    workspace: Entity<Workspace>,
    paths: [PathBuf; 2],
    sent: mpsc::Receiver<Value>,
    adapter: Sender<Incoming>,
    _folders: [TempDir; 2],
}

impl Bench {
    /// L'adapter ha appena ricevuto `initialize`.
    fn new(cx: &mut TestAppContext) -> (Self, Value, &mut VisualTestContext) {
        Self::with("prova", cx)
    }

    fn with<'a>(
        name: &str,
        cx: &'a mut TestAppContext,
    ) -> (Self, Value, &'a mut VisualTestContext) {
        let (config, folder) = (temporary(), temporary());
        let paths = ["a.py", "b.py"].map(|name| folder.path().join(name));
        for path in &paths {
            fs::write(path, "uno\ndue\ntre\nquattro\n").unwrap();
        }
        let (workspace, cx) = open(Some(folder.path()), all_plugins(), &config, cx);
        toggle(&workspace, &paths[0], 1, cx);
        toggle(&workspace, &paths[1], 2, cx);
        let (client, sent) = Client::fake();
        let (adapter, events) = async_channel::unbounded();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_tool("debug", window, cx);
            workspace.debugger.update(cx, |debugger, cx| {
                debugger.connect(name, json!({"program": "x"}), client, events, cx)
            });
        });
        let bench = Self {
            workspace,
            paths,
            sent,
            adapter,
            _folders: [config, folder],
        };
        let hello = bench.next("initialize", cx);
        assert_eq!(hello["arguments"]["adapterID"], name);
        (bench, hello, cx)
    }

    /// Il programma sta girando, con i breakpoint accettati.
    fn running(cx: &mut TestAppContext) -> (Self, &mut VisualTestContext) {
        let (bench, hello, cx) = Self::new(cx);
        let can = json!({"supportsConfigurationDoneRequest": true});
        bench.answer(&hello, can, cx);
        let launch = bench.next("launch", cx);
        bench.event("initialized", Value::Null, cx);
        for id in [1, 2] {
            let asked = bench.next("setBreakpoints", cx);
            let found = json!({"breakpoints": [{"id": id, "verified": true}]});
            bench.answer(&asked, found, cx);
        }
        let done = bench.next("configurationDone", cx);
        bench.answer(&done, Value::Null, cx);
        bench.answer(&launch, Value::Null, cx);
        assert_eq!(state(&bench.workspace, cx), State::Running);
        (bench, cx)
    }

    /// La prossima richiesta all'adapter, che dev'essere questa.
    fn next(&self, command: &str, cx: &mut VisualTestContext) -> Value {
        cx.run_until_parked();
        let message = self.sent.try_recv();
        let message = message.unwrap_or_else(|_| panic!("manca {command}"));
        assert_eq!(message["command"], command, "{message}");
        message
    }

    fn nothing(&self, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        if let Ok(message) = self.sent.try_recv() {
            panic!("di troppo: {message}");
        }
    }

    fn say(&self, message: Value, cx: &mut VisualTestContext) {
        self.adapter.try_send(Incoming::Message(message)).unwrap();
        cx.run_until_parked();
    }

    fn event(&self, name: &str, body: Value, cx: &mut VisualTestContext) {
        self.say(json!({"type": "event", "event": name, "body": body}), cx);
    }

    fn answer(&self, request: &Value, body: Value, cx: &mut VisualTestContext) {
        let seq = &request["seq"];
        let answer = json!({"type": "response", "request_seq": seq, "success": true, "body": body});
        self.say(answer, cx);
    }

    fn refuse(&self, request: &Value, error: &str, cx: &mut VisualTestContext) {
        let seq = &request["seq"];
        let answer =
            json!({"type": "response", "request_seq": seq, "success": false, "message": error});
        self.say(answer, cx);
    }

    fn frame(&self, id: i64, file: usize, line: usize) -> Value {
        let source = json!({"path": self.paths[file]});
        json!({"id": id, "name": format!("f{id}"), "line": line, "column": 1, "source": source})
    }

    /// Il programma si ferma: restituisce le richieste di thread e stack.
    fn stopped(&self, thread: i64, cx: &mut VisualTestContext) -> [Value; 2] {
        let body = json!({"reason": "breakpoint", "threadId": thread, "allThreadsStopped": true});
        self.event("stopped", body, cx);
        let threads = self.next("threads", cx);
        let stack = self.next("stackTrace", cx);
        assert_eq!(stack["arguments"]["threadId"], thread);
        [threads, stack]
    }

    /// Fermo in `b.py`, chiamato da `a.py`, con una variabile che ne contiene altre.
    fn halted(&self, cx: &mut VisualTestContext) {
        let [threads, stack] = self.stopped(1, cx);
        self.answer(
            &threads,
            json!({"threads": [{"id": 1, "name": "main"}]}),
            cx,
        );
        let frames = [self.frame(10, 1, 3), self.frame(11, 0, 2)];
        self.answer(&stack, json!({ "stackFrames": frames }), cx);
        let scopes = self.next("scopes", cx);
        assert_eq!(scopes["arguments"]["frameId"], 10);
        self.scopes(&scopes, cx);
        let locals = self.next("variables", cx);
        assert_eq!(locals["arguments"]["variablesReference"], 100);
        self.variables(&locals, cx);
    }

    fn scopes(&self, request: &Value, cx: &mut VisualTestContext) {
        let scopes = json!([
            {"name": "Locali", "variablesReference": 100},
            {"name": "Globali", "variablesReference": 101},
        ]);
        self.answer(request, json!({ "scopes": scopes }), cx);
    }

    fn variables(&self, request: &Value, cx: &mut VisualTestContext) {
        let variables = json!([
            {"name": "n", "value": "41", "type": "int", "variablesReference": 0},
            {"name": "io", "value": "Punto\n()", "variablesReference": 102},
        ]);
        self.answer(request, json!({ "variables": variables }), cx);
    }
}

#[gpui::test]
fn the_program_starts_after_the_breakpoints(cx: &mut TestAppContext) {
    let (bench, hello, cx) = Bench::new(cx);
    // Un adapter impaziente: è pronto prima che gli si chieda l'avvio.
    bench.event("initialized", Value::Null, cx);
    bench.nothing(cx);
    let filters = json!([{"filter": "uncaught", "default": true}, {"filter": "raised"}]);
    let can = json!({
        "supportsConfigurationDoneRequest": true,
        "exceptionBreakpointFilters": filters,
    });
    bench.answer(&hello, can, cx);
    let launch = bench.next("launch", cx);
    assert_eq!(launch["arguments"], json!({"program": "x"}));
    for (path, line) in [(&bench.paths[0], 2), (&bench.paths[1], 3)] {
        let sent = bench.next("setBreakpoints", cx);
        assert_eq!(sent["arguments"]["source"]["path"], json!(path));
        assert_eq!(sent["arguments"]["breakpoints"], json!([{ "line": line }]));
    }
    let exceptions = bench.next("setExceptionBreakpoints", cx);
    assert_eq!(exceptions["arguments"]["filters"], json!(["uncaught"]));
    // Anche se a `launch` non ha ancora risposto.
    bench.next("configurationDone", cx);
    bench.nothing(cx);
    assert_eq!(state(&bench.workspace, cx), State::Running);

    let request = json!({"type": "request", "seq": 7, "command": "runInTerminal"});
    bench.say(request, cx);
    let refusal = bench.next("runInTerminal", cx);
    assert_eq!(
        (&refusal["request_seq"], &refusal["success"]),
        (&json!(7), &json!(false))
    );

    bench.refuse(&launch, "manca il modulo", cx);
    bench.next("disconnect", cx);
    assert_eq!(state(&bench.workspace, cx), State::Idle);
    assert!(message(&bench.workspace, cx).contains("non parte: manca il modulo"));
    assert!(output(&bench.workspace, cx).contains("manca il modulo"));
}

#[gpui::test]
fn adapters_can_do_without_the_optional_requests(cx: &mut TestAppContext) {
    let (bench, hello, cx) = Bench::new(cx);
    bench.answer(&hello, json!({}), cx);
    bench.next("launch", cx);
    bench.nothing(cx);
    bench.event("initialized", Value::Null, cx);
    bench.next("setBreakpoints", cx);
    bench.next("setBreakpoints", cx);
    bench.nothing(cx);
}

#[gpui::test]
fn stopping_shows_the_line_and_the_variables(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let workspace = &bench.workspace;
    bench.halted(cx);
    // `b.py` non era aperto.
    assert_eq!(execution(workspace, cx), ("b.py".into(), Some(2)));
    assert_eq!(
        rows(workspace, cx),
        ["Locali=", " n=41", " io=Punto ()", "Globali="]
    );
    assert!(cx.debug_bounds("debug-thread-1").is_none(), "è uno solo");

    // Ciò che è chiuso si chiede aprendolo.
    bench.nothing(cx);
    click("debug-row-io", cx);
    let inside = bench.next("variables", cx);
    assert_eq!(inside["arguments"]["variablesReference"], 102);
    // Chiusa e riaperta mentre aspetta: una richiesta sola.
    click("debug-row-io", cx);
    click("debug-row-io", cx);
    bench.nothing(cx);
    let found = json!({"variables": [{"name": "x", "value": "3", "variablesReference": 0}]});
    bench.answer(&inside, found, cx);
    assert_eq!(rows(workspace, cx)[2..4], [" io=Punto ()", "  x=3"]);
    click("debug-row-Locali", cx);
    assert_eq!(rows(workspace, cx), ["Locali=", "Globali="]);
    click("debug-row-Locali", cx);
    let locals = bench.next("variables", cx);
    bench.variables(&locals, cx);
    // Dentro era rimasta aperta.
    let inside = bench.next("variables", cx);
    assert_eq!(inside["arguments"]["variablesReference"], 102);
    bench.refuse(&inside, "illeggibile", cx);
    assert_eq!(rows(workspace, cx)[3], "  =illeggibile");

    // Il frame che ha chiamato.
    click("debug-frame-1", cx);
    assert_eq!(execution(workspace, cx), ("a.py".into(), Some(1)));
    let scopes = bench.next("scopes", cx);
    assert_eq!(scopes["arguments"]["frameId"], 11);
    let first = workspace.read_with(cx, |workspace, _| workspace.all_editors()[0].clone());
    let line = first.read_with(cx, |editor, _| editor.execution_line);
    assert_eq!(line, None, "una riga sola");

    // Riaprendo il file la riga torna evidenziata.
    press("file.close", cx);
    assert_eq!(execution(workspace, cx).1, None);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(&bench.paths[0], false, window, cx)
    });
    assert_eq!(execution(workspace, cx), ("a.py".into(), Some(1)));

    press("run.step-over", cx);
    assert_eq!(bench.next("next", cx)["arguments"]["threadId"], 1);
    assert_eq!(execution(workspace, cx).1, None);
    assert_eq!(state(workspace, cx), State::Running);
    bench.event("exited", json!({"exitCode": 3}), cx);
    bench.event("terminated", Value::Null, cx);
    bench.next("disconnect", cx);
    assert_eq!(state(workspace, cx), State::Idle);
    assert!(output(workspace, cx).contains("codice di uscita 3"));
    assert!(
        !message(workspace, cx).contains("debugger"),
        "è finito bene"
    );
}

#[gpui::test]
fn the_last_output_of_gdb_is_not_lost(cx: &mut TestAppContext) {
    let (bench, _, cx) = Bench::with("gdb", cx);
    let workspace = &bench.workspace;
    bench.event("exited", json!({"exitCode": 3}), cx);
    bench.event("terminated", Value::Null, cx);
    bench.event("output", json!({"output": "ciao"}), cx);
    cx.run_until_parked();
    assert_ne!(state(workspace, cx), State::Idle);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(state(workspace, cx), State::Idle);
    let output = output(workspace, cx);
    let end = output.find("codice di uscita 3").expect("è finito");
    assert!(output.find("ciao").is_some_and(|at| at < end), "{output}");
}

#[gpui::test]
fn answers_of_an_old_stop_are_dropped(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let workspace = &bench.workspace;
    let [threads, stack] = bench.stopped(1, cx);
    press("run.resume", cx);
    bench.next("continue", cx);
    let two = json!({"threads": [{"id": 1, "name": "a"}, {"id": 2, "name": "b"}]});
    bench.answer(&threads, two.clone(), cx);
    bench.answer(&stack, json!({"stackFrames": [bench.frame(10, 1, 3)]}), cx);
    bench.nothing(cx);
    assert_eq!(state(workspace, cx), State::Running);
    assert_eq!(execution(workspace, cx).1, None);

    // Lo stop dopo, con due thread e la risposta al primo in ritardo.
    let [threads, first] = bench.stopped(1, cx);
    bench.answer(&threads, two, cx);
    click("debug-thread-2", cx);
    let second = bench.next("stackTrace", cx);
    assert_eq!(second["arguments"]["threadId"], 2);
    bench.answer(
        &second,
        json!({"stackFrames": [bench.frame(21, 0, 4), bench.frame(22, 1, 1)]}),
        cx,
    );
    bench.answer(&first, json!({"stackFrames": [bench.frame(11, 1, 1)]}), cx);
    assert_eq!(execution(workspace, cx), ("a.py".into(), Some(3)));

    // Avanti e indietro tra i frame: conta solo l'ultima richiesta.
    let old = bench.next("scopes", cx);
    click("debug-frame-1", cx);
    click("debug-frame-0", cx);
    let middle = bench.next("scopes", cx);
    let last = bench.next("scopes", cx);
    bench.scopes(&old, cx);
    bench.scopes(&middle, cx);
    assert!(rows(workspace, cx).is_empty());
    bench.scopes(&last, cx);
    assert_eq!(rows(workspace, cx).len(), 2);
    let variables = bench.next("variables", cx);
    // L'adapter dice da sé che il programma è ripartito.
    bench.event("continued", json!({"threadId": 1}), cx);
    assert_eq!(state(workspace, cx), State::Stopped, "è un altro thread");
    bench.event(
        "continued",
        json!({"threadId": 1, "allThreadsContinued": true}),
        cx,
    );
    bench.variables(&variables, cx);
    assert!(rows(workspace, cx).is_empty());
    assert_eq!(state(workspace, cx), State::Running);
}

#[gpui::test]
fn a_refused_step_leaves_the_program_where_it_was(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    bench.halted(cx);
    press("run.step-into", cx);
    let step = bench.next("stepIn", cx);
    bench.refuse(&step, "ora no", cx);
    assert!(message(&bench.workspace, cx).contains("ora no"));
    bench.next("threads", cx);
    let stack = bench.next("stackTrace", cx);
    bench.answer(&stack, json!({"stackFrames": [bench.frame(10, 1, 3)]}), cx);
    assert_eq!(execution(&bench.workspace, cx), ("b.py".into(), Some(2)));
}

#[gpui::test]
fn edited_breakpoints_are_sent_again(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let (workspace, path) = (&bench.workspace, &bench.paths[0]);
    toggle(workspace, path, 3, cx);
    let old = bench.next("setBreakpoints", cx);
    assert_eq!(old["arguments"]["source"]["path"], json!(path));
    let lines = json!([{"line": 2}, {"line": 4}]);
    assert_eq!(old["arguments"]["breakpoints"], lines);
    toggle(workspace, path, 1, cx);
    let new = bench.next("setBreakpoints", cx);
    let rejected = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let session = workspace.debugger.read(cx).session().unwrap();
            let rejected = session.rejected();
            let rejected = rejected.map(|(_, line, reason)| (line, reason.to_owned()));
            rejected.collect::<Vec<_>>()
        })
    };
    let one = json!({"breakpoints": [{"id": 5, "verified": false, "message": "riga vuota"}]});
    bench.answer(&new, one, cx);
    bench.refuse(&old, "vecchia", cx);
    assert_eq!(rejected(cx), [(3, "riga vuota".into())]);
    assert!(cx.debug_bounds("debug-rejected-0").is_some());
    // Solo nel pannello, senza messaggi.
    assert_eq!(message(workspace, cx), "");
    let changed = json!({"reason": "changed", "breakpoint": {"id": 5, "verified": true}});
    bench.event("breakpoint", changed, cx);
    assert!(rejected(cx).is_empty());

    // Senza più breakpoint l'elenco è vuoto, non assente.
    toggle(workspace, path, 3, cx);
    let none = bench.next("setBreakpoints", cx);
    assert_eq!(none["arguments"]["breakpoints"], json!([]));
}

#[gpui::test]
fn expressions_are_evaluated_in_the_frame(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let workspace = &bench.workspace;
    click("debug-input", cx);
    cx.simulate_input("n + 1");
    cx.simulate_keystrokes("enter");
    bench.nothing(cx);
    bench.halted(cx);
    click("debug-input", cx);
    cx.simulate_keystrokes("enter");
    let asked = bench.next("evaluate", cx);
    let expected = json!({"expression": "n + 1", "frameId": 10, "context": "watch"});
    assert_eq!(asked["arguments"], expected);
    bench.answer(&asked, json!({"result": "42", "variablesReference": 0}), cx);
    assert_eq!(rows(workspace, cx)[..2], ["n + 1=42", "Locali="]);
    // Di nuovo la stessa: il valore si sostituisce.
    cx.simulate_keystrokes("enter");
    let asked = bench.next("evaluate", cx);
    bench.refuse(&asked, "non si può", cx);
    assert_eq!(rows(workspace, cx)[..2], ["n + 1=non si può", "Locali="]);
    cx.simulate_input("altro");
    cx.simulate_keystrokes("enter");
    let asked = bench.next("evaluate", cx);
    assert_eq!(asked["arguments"]["expression"], "altro");
    click("debug-frame-1", cx);
    bench.next("scopes", cx);
    bench.answer(&asked, json!({"result": "1"}), cx);
    assert!(rows(workspace, cx).is_empty(), "era dell'altro frame");
}

#[gpui::test]
fn commands_are_active_only_when_they_make_sense(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let workspace = &bench.workspace;
    let available = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let ids = [
                "run.debug",
                "run.resume",
                "run.step-out",
                "run.pause",
                "run.stop",
            ];
            ids.map(|id| workspace.is_available(id, cx))
        })
    };
    assert_eq!(available(cx), [false, false, false, true, true]);
    for id in [
        "run.debug",
        "run.resume",
        "run.step-over",
        "run.step-into",
        "run.step-out",
    ] {
        press(id, cx);
    }
    bench.nothing(cx);
    bench.event("thread", json!({"reason": "started", "threadId": 9}), cx);
    click("debug-run.pause", cx);
    let pause = bench.next("pause", cx);
    assert_eq!(pause["arguments"]["threadId"], 9);
    bench.halted(cx);
    assert_eq!(available(cx), [false, true, true, false, true]);
    press("run.step-out", cx);
    bench.next("stepOut", cx);
    press("run.stop", cx);
    let last = bench.next("disconnect", cx);
    assert_eq!(last["arguments"]["terminateDebuggee"], true);
    assert_eq!(available(cx), [true, false, false, false, false]);
    assert_eq!(execution(workspace, cx).1, None);
}

#[gpui::test]
fn a_dead_adapter_is_reported(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    bench.halted(cx);
    bench.event(
        "output",
        json!({"category": "stdout", "output": "\u{1b}[31mciao\r\n"}),
        cx,
    );
    let closed = Incoming::Closed("memoria esaurita".into());
    bench.adapter.try_send(closed).unwrap();
    cx.run_until_parked();
    let workspace = &bench.workspace;
    assert_eq!(state(workspace, cx), State::Idle);
    assert_eq!(execution(workspace, cx), ("b.py".into(), None));
    assert!(message(workspace, cx).contains("si è chiuso: memoria esaurita"));
    let output = output(workspace, cx);
    assert!(output.starts_with("ciao\n"), "{output:?}");
    assert!(output.contains("memoria esaurita"));
}

#[gpui::test]
fn output_does_not_grow_forever(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let megabyte = "x".repeat(1023) + "\n";
    let megabyte = megabyte.repeat(1024);
    for _ in 0..9 {
        bench.event("output", json!({ "output": megabyte }), cx);
    }
    bench.event("output", json!({"output": "fine\n"}), cx);
    let output = output(&bench.workspace, cx);
    assert!(output.len() <= crate::console::OUTPUT_LIMIT);
    assert!(output.ends_with("fine\n"));
}

#[gpui::test]
fn the_panel_also_fits_on_a_side(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    bench.halted(cx);
    bench.workspace.update_in(cx, |workspace, window, cx| {
        workspace.move_tool("debug", DockSide::Right, None, window, cx)
    });
    cx.run_until_parked();
    let bounds = |id: &'static str, cx: &mut VisualTestContext| cx.debug_bounds(id).unwrap();
    let frame = bounds("debug-frame-0", cx);
    let input = bounds("debug-input", cx);
    let row = bounds("debug-row-n", cx);
    assert!(frame.bottom() <= input.top() && input.bottom() <= row.top());
    assert!(frame.size.width > gpui::px(150.));
}

#[gpui::test]
fn long_lists_are_cut(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let [_, stack] = bench.stopped(1, cx);
    let frames: Vec<_> = (0..300).map(|id| bench.frame(id, 0, 1)).collect();
    bench.answer(&stack, json!({ "stackFrames": frames }), cx);
    bench.workspace.read_with(cx, |workspace, cx| {
        let session = workspace.debugger.read(cx).session().unwrap();
        assert!(session.frames.len() < 300 && session.has_more_frames);
    });
    let scopes = bench.next("scopes", cx);
    let scope = json!({"name": "v", "variablesReference": 5, "indexedVariables": 70_000});
    bench.answer(&scopes, json!({ "scopes": [scope] }), cx);
    let asked = bench.next("variables", cx);
    let count = asked["arguments"]["count"].as_u64().unwrap() as usize;
    let one = json!({"name": "[0]", "value": "0", "variablesReference": 0});
    bench.answer(&asked, json!({ "variables": vec![one; count] }), cx);
    let rows = rows(&bench.workspace, cx);
    assert_eq!(rows.len(), count + 2);
    assert!(rows.last().unwrap().contains("di 70000"));
}

#[gpui::test]
fn many_threads_are_cut_but_not_the_important_ones(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let [threads, stack] = bench.stopped(900, cx);
    let all: Vec<_> = (1..=1000)
        .map(|id| json!({"id": id, "name": format!("t{id}")}))
        .collect();
    bench.answer(&threads, json!({ "threads": all }), cx);
    bench.answer(&stack, json!({"stackFrames": []}), cx);
    let shown = |cx: &VisualTestContext| {
        bench.workspace.read_with(cx, |workspace, cx| {
            let (shown, missing) = (workspace.debugger.read(cx).session().unwrap()).shown_threads();
            let names: Vec<_> = shown.iter().map(|thread| thread.name.clone()).collect();
            (names, missing)
        })
    };
    let (names, missing) = shown(cx);
    assert_eq!((names.len(), missing), (50, 950));
    assert_eq!((names[0].as_str(), names[49].as_str()), ("t1", "t900"));
    assert!(cx.debug_bounds("debug-thread-900").is_some());
    assert!(cx.debug_bounds("debug-thread-60").is_none());
    assert!(cx.debug_bounds("debug-threads-missing").is_some());

    // Scegliendone un altro, quello fermo resta.
    click("debug-thread-3", cx);
    bench.next("stackTrace", cx);
    let (names, missing) = shown(cx);
    assert_eq!((names.len(), missing), (50, 950));
    assert!(names.contains(&"t900".into()) && names.contains(&"t3".into()));
}

/// Il progetto è aperto da un collegamento, e l'adapter dà i percorsi veri.
#[cfg(unix)]
#[gpui::test]
fn files_keep_the_path_of_the_project(cx: &mut TestAppContext) {
    let (bench, _, cx) = Bench::new(cx);
    let workspace = &bench.workspace;
    let folder = temporary();
    let real = fs::canonicalize(folder.path()).unwrap().join("vera");
    let link = folder.path().join("progetto");
    fs::create_dir(&real).unwrap();
    for name in ["a.py", "b.py"] {
        fs::write(real.join(name), "uno\ndue\ntre\n").unwrap();
    }
    std::os::unix::fs::symlink(&real, &link).unwrap();
    // Aprire un altro progetto chiude la sessione: se ne comincia una nuova.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.show_folder(&link, window, cx)
    });
    toggle(workspace, &link.join("a.py"), 1, cx);
    let (client, sent) = Client::fake();
    let (adapter, events) = async_channel::unbounded();
    (workspace.read_with(cx, |workspace, _| workspace.debugger.clone()))
        .update(cx, |debugger, cx| {
            debugger.connect("prova", json!({}), client, events, cx)
        });
    let [config, old] = bench._folders;
    let bench = Bench {
        workspace: bench.workspace,
        paths: ["a.py", "b.py"].map(|name| real.join(name)),
        sent,
        adapter,
        _folders: [config, old],
    };
    let workspace = &bench.workspace;
    let hello = bench.next("initialize", cx);
    bench.answer(&hello, json!({}), cx);
    bench.next("launch", cx);
    bench.event("initialized", Value::Null, cx);
    let asked = bench.next("setBreakpoints", cx);
    assert_eq!(
        asked["arguments"]["source"]["path"],
        json!(link.join("a.py"))
    );

    let [_, stack] = bench.stopped(1, cx);
    let frames = [bench.frame(10, 0, 2), bench.frame(11, 1, 3)];
    bench.answer(&stack, json!({ "stackFrames": frames }), cx);
    let opened = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let editor = workspace.editor().read(cx);
            let breakpoints = editor.breakpoints.iter().map(|found| found.line);
            let path = editor.document.path().unwrap().to_owned();
            (path, breakpoints.collect::<Vec<_>>(), editor.execution_line)
        })
    };
    assert_eq!(opened(cx), (link.join("a.py"), vec![1], Some(1)));
    // Anche un file senza breakpoint: uno nuovo non sarà un doppione.
    click("debug-frame-1", cx);
    assert_eq!(opened(cx), (link.join("b.py"), vec![], Some(2)));
    press("run.breakpoint", cx);
    let files = workspace.read_with(cx, |workspace, cx| {
        let files = workspace.breakpoints.read(cx).files().keys().cloned();
        files.collect::<Vec<_>>()
    });
    assert_eq!(files, [link.join("a.py"), link.join("b.py")]);
}

#[gpui::test]
fn closing_the_project_ends_the_session(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    bench.workspace.update_in(cx, |workspace, window, cx| {
        workspace.close_project(&CloseFolder, window, cx)
    });
    bench.next("disconnect", cx);
    assert_eq!(state(&bench.workspace, cx), State::Idle);
}

#[gpui::test]
fn closing_the_window_ends_the_session(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let Bench {
        workspace, sent, ..
    } = bench;
    drop(workspace);
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
    assert_eq!(sent.try_recv().unwrap()["command"], "disconnect");
}

#[gpui::test]
fn without_a_debug_part_it_explains_how_to_add_it(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let configuration = RunConfiguration {
        name: "Prova".into(),
        command: "true".into(),
        ..RunConfiguration::default()
    };
    run::save(project.path(), vec![configuration]).unwrap();
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    press("run.debug", cx);
    cx.run_until_parked();
    let text = message(&workspace, cx);
    assert!(
        text.contains("«Prova»") && text.contains("Modifica configurazioni"),
        "{text}"
    );
    assert_eq!(state(&workspace, cx), State::Idle);
}

#[gpui::test]
fn js_debug_is_offered_when_it_is_missing(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let configuration = RunConfiguration {
        name: "Prova".into(),
        debug: Some(run::DebugConfiguration {
            adapter: run::NODE.into(),
            program: "a.js".into(),
            ..run::DebugConfiguration::default()
        }),
        ..RunConfiguration::default()
    };
    run::save(project.path(), vec![configuration]).unwrap();
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    let folder = config.path().join("manca");
    workspace.update(cx, |workspace, _| workspace.sdks.js_debug = folder.clone());
    press("run.debug", cx);
    let (title, detail) = cx.pending_prompt().unwrap();
    assert!(title.contains("Scaricare il debugger?"), "{title}");
    assert!(
        detail.contains("Microsoft") && detail.contains("manca"),
        "{detail}"
    );
    cx.simulate_prompt_answer("Annulla");
    cx.run_until_parked();
    assert_eq!(state(&workspace, cx), State::Idle);
    assert!(!folder.exists(), "senza conferma non si scarica nulla");
}

/// Con gli adapter veri, dall'avvio alla fine, attraverso comandi e pannello.
#[cfg(unix)]
mod real {
    mod browser;
    mod values;

    use std::{env, os::unix::fs::symlink, process::Command, time::Duration};

    use super::*;
    use crate::run::DebugConfiguration;

    mod node;

    struct Real {
        workspace: Entity<Workspace>,
        path: PathBuf,
        /// Il programma scrive qui il suo numero.
        id: PathBuf,
        _folders: [TempDir; 2],
    }

    /// Come [`crate::tests::wait_until`], ma con il tempo che passa e più pazienza.
    fn wait(
        cx: &mut VisualTestContext,
        what: &str,
        mut done: impl FnMut(&mut VisualTestContext) -> bool,
    ) {
        for _ in 0..3000 {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(10));
            if done(cx) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("attesa troppo lunga: {what}");
    }

    impl Real {
        fn new<'a>(
            name: &str,
            code: &str,
            adapter: &str,
            prepare: impl FnOnce(&Path),
            cx: &'a mut TestAppContext,
        ) -> (Self, &'a mut VisualTestContext) {
            // L'adapter e il suo output arrivano da thread veri.
            cx.executor().allow_parking();
            let (config, project) = (temporary(), temporary());
            let root = fs::canonicalize(project.path()).unwrap();
            let path = root.join(name);
            fs::write(&path, code).unwrap();
            prepare(&root);
            let program = path.with_extension(match adapter {
                run::PYTHON => "py",
                run::JAVA => "java",
                _ => "",
            });
            let program = program.file_name().unwrap().to_string_lossy();
            let configuration = RunConfiguration {
                name: "Prova".into(),
                debug: Some(DebugConfiguration {
                    adapter: adapter.into(),
                    program: program.trim_end_matches('.').into(),
                    arguments: vec!["due parole".into()],
                    ..DebugConfiguration::default()
                }),
                ..RunConfiguration::default()
            };
            run::save(&root, vec![configuration]).unwrap();
            let (workspace, cx) = open(Some(&root), all_plugins(), &config, cx);
            let real = Self {
                workspace,
                id: root.join("id"),
                path,
                _folders: [config, project],
            };
            (real, cx)
        }

        fn wait_stop(&self, line: usize, cx: &mut VisualTestContext) {
            let name = self
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            wait(cx, &format!("fermo alla riga {line}"), |cx| {
                assert_ne!(
                    state(&self.workspace, cx),
                    State::Idle,
                    "{}",
                    output(&self.workspace, cx)
                );
                execution(&self.workspace, cx) == (name.clone(), Some(line))
            });
        }

        fn wait_row(&self, row: &str, cx: &mut VisualTestContext) {
            wait(cx, row, |cx| {
                rows(&self.workspace, cx)
                    .iter()
                    .any(|found| found.trim() == row)
            });
        }

        fn alive(&self) -> bool {
            let id: libc::pid_t = fs::read_to_string(&self.id)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            // SAFETY: il segnale 0 controlla solo se il processo esiste.
            unsafe { libc::kill(id, 0) == 0 }
        }

        /// Le righe della chiamata, della funzione, dopo la chiamata e di un ciclo senza fine.
        fn exercise(&self, [call, inside, after, forever]: [usize; 4], cx: &mut VisualTestContext) {
            let workspace = &self.workspace;
            toggle(workspace, &self.path, call, cx);
            press("run.debug", cx);
            // Un adapter interno può essere già pronto.
            assert_ne!(state(workspace, cx), State::Idle);
            self.wait_stop(call, cx);
            self.wait_row("n=41", cx);
            let refused = workspace.read_with(cx, |workspace, cx| {
                workspace
                    .debugger
                    .read(cx)
                    .session()
                    .unwrap()
                    .rejected()
                    .count()
            });
            assert_eq!(refused, 0);

            click("debug-input", cx);
            cx.simulate_input("n + 1");
            cx.simulate_keystrokes("enter");
            self.wait_row("n + 1=42", cx);

            press("run.step-into", cx);
            self.wait_stop(inside, cx);
            self.wait_row("m=41", cx);
            // Chi ha chiamato, con le sue variabili.
            click("debug-frame-1", cx);
            self.wait_stop(call, cx);
            self.wait_row("n=41", cx);
            press("run.step-out", cx);
            wait(cx, "uscita", |cx| {
                state(workspace, cx) == State::Stopped
                    && execution(workspace, cx).1.is_some_and(|line| line >= call)
            });
            press("run.step-over", cx);
            self.wait_stop(after, cx);

            // Il ciclo gira finché un breakpoint messo adesso non lo ferma.
            press("run.resume", cx);
            wait(cx, "in esecuzione", |cx| {
                state(workspace, cx) == State::Running
            });
            wait(cx, "output", |cx| {
                output(workspace, cx).contains("due parole")
            });
            toggle(workspace, &self.path, forever, cx);
            self.wait_stop(forever, cx);
            toggle(workspace, &self.path, forever, cx);
            press("run.resume", cx);
            wait(cx, "in esecuzione", |cx| {
                state(workspace, cx) == State::Running
            });
            click("debug-run.pause", cx);
            wait(cx, "pausa", |cx| state(workspace, cx) == State::Stopped);

            assert!(self.alive());
            press("run.stop", cx);
            assert_eq!(state(workspace, cx), State::Idle);
            wait(cx, "fine", |_| !self.alive());

            // Di nuovo, e questa volta si chiude la finestra.
            fs::remove_file(&self.id).unwrap();
            press("run.debug", cx);
            self.wait_stop(call, cx);
            assert!(self.alive());
        }
    }

    fn close(real: Real, cx: &mut VisualTestContext) {
        let id = real.id.clone();
        let Real {
            workspace,
            _folders,
            ..
        } = real;
        drop(workspace);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        let id: libc::pid_t = fs::read_to_string(id).unwrap().trim().parse().unwrap();
        // La chiusura ha già aspettato l'adapter.
        // SAFETY: il segnale 0 controlla solo se il processo esiste.
        assert_ne!(unsafe { libc::kill(id, 0) }, 0, "ancora vivo");
    }

    fn compile(root: &Path) {
        let mut compiler = Command::new("cc");
        compiler.current_dir(root);
        let status = compiler
            .args(["-g", "-O0", "-o", "prova", "prova.c"])
            .status();
        assert!(status.unwrap().success());
    }

    fn link(root: &Path) {
        let environment = env::var_os("FUCINA_DEBUGPY").unwrap();
        symlink(environment, root.join(".venv")).unwrap();
    }

    /// Apre lo stesso progetto da un collegamento simbolico e si ferma a `line`, con i file che
    /// restano quelli del progetto.
    fn stop_through_a_link(mut real: Real, line: usize, cx: &mut VisualTestContext) {
        let link = real._folders[0].path().join("collegamento");
        symlink(real.path.parent().unwrap(), &link).unwrap();
        real.path = link.join(real.path.file_name().unwrap());
        let workspace = &real.workspace;
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.show_folder(&link, window, cx)
        });
        toggle(workspace, &real.path, line, cx);
        press("run.debug", cx);
        real.wait_stop(line, cx);
        workspace.read_with(cx, |workspace, cx| {
            let editor = workspace.editor().read(cx);
            assert_eq!(editor.document.path(), Some(real.path.as_path()));
            let breakpoints = editor.breakpoints.iter().map(|found| found.line);
            assert_eq!(breakpoints.collect::<Vec<_>>(), [line]);
        });
        close(real, cx);
    }

    /// Fino alla fine, senza breakpoint.
    fn finish(real: &Real, cx: &mut VisualTestContext) -> String {
        wait(cx, "fine", |cx| state(&real.workspace, cx) == State::Idle);
        cx.run_until_parked();
        crate::dap::wait_closed();
        output(&real.workspace, cx)
    }

    const C: &str = r#"#include <stdio.h>
#include <unistd.h>
int cresci(int m) {
  m++;
  return m;
}
int main(int count, char **words) {
  int n = 41;
  FILE *id = fopen("id", "w");
  fprintf(id, "%d", getpid());
  fclose(id);
  n = cresci(n);
  puts(words[1]);
  fflush(stdout);
  while (n > 0) {
    n++;
    if (n > 1000) n = 1;
    usleep(1000);
  }
}
"#;

    #[gpui::test]
    #[ignore = "serve gdb 14 o successivo, oppure lldb-dap, e un compilatore C"]
    fn a_native_program(cx: &mut TestAppContext) {
        let (real, cx) = Real::new("prova.c", C, run::NATIVE, compile, cx);
        real.exercise([11, 3, 12, 15], cx);
        close(real, cx);
    }

    #[gpui::test]
    #[ignore = "serve gdb 14 o successivo, oppure lldb-dap, e un compilatore C"]
    fn a_native_program_opened_from_a_link(cx: &mut TestAppContext) {
        let (real, cx) = Real::new("prova.c", C, run::NATIVE, compile, cx);
        stop_through_a_link(real, 11, cx);
    }

    #[gpui::test]
    #[ignore = "serve gdb 14 o successivo, oppure lldb-dap, e un compilatore C"]
    fn a_native_program_ends(cx: &mut TestAppContext) {
        let code = "#include <stdio.h>\nint main(void) {\n  puts(\"ciao\");\n  return 3;\n}\n";
        let (real, cx) = Real::new("prova.c", code, run::NATIVE, compile, cx);
        press("run.debug", cx);
        let output = finish(&real, cx);
        assert!(
            output.contains("ciao") && output.contains("uscita 3"),
            "{output}"
        );
    }

    const PYTHON: &str = "import os, sys, time
def cresci(m):
    m += 1
    return m
def main():
    n = 41
    with open('id', 'w') as id:
        id.write(str(os.getpid()))
    n = cresci(n)
    print(sys.argv[1])
    while n:
        n += 1
        time.sleep(0.001)
main()
";

    /// `FUCINA_DEBUGPY` è la cartella di un ambiente virtuale con debugpy.
    #[gpui::test]
    #[ignore = "serve un ambiente virtuale con debugpy"]
    fn a_python_program(cx: &mut TestAppContext) {
        let (real, cx) = Real::new("prova.py", PYTHON, run::PYTHON, link, cx);
        real.exercise([8, 2, 9, 11], cx);
        close(real, cx);
    }

    const JAVA: &str = "import java.nio.file.*;
class Prova {
  static int cresci(int m) {
    m++;
    return m;
  }
  public static void main(String[] parole) throws Exception {
    int n = 41;
    Files.writeString(Path.of(\"id\"), \"\" + ProcessHandle.current().pid());
    n = cresci(n);
    System.out.println(parole[0]);
    while (n > 0) {
      n++;
      if (n > 1000) n = 1;
      Thread.sleep(1);
    }
  }
}
";

    #[gpui::test]
    #[ignore = "serve un JDK 11 o successivo"]
    fn a_java_program(cx: &mut TestAppContext) {
        let (real, cx) = Real::new("Prova.java", JAVA, run::JAVA, |_| {}, cx);
        real.exercise([9, 3, 10, 12], cx);
        close(real, cx);
    }

    #[gpui::test]
    #[ignore = "serve un JDK 11 o successivo"]
    fn a_java_program_opened_from_a_link(cx: &mut TestAppContext) {
        let (real, cx) = Real::new("Prova.java", JAVA, run::JAVA, |_| {}, cx);
        stop_through_a_link(real, 9, cx);
    }

    /// Si ferma sull'errore, che i filtri predefiniti di debugpy seguono, e poi finisce.
    #[gpui::test]
    #[ignore = "serve un ambiente virtuale con debugpy"]
    fn a_python_error_stops_the_program(cx: &mut TestAppContext) {
        let code = "print('ciao')\nn = 0\nprint(1 / n)\n";
        let (real, cx) = Real::new("prova.py", code, run::PYTHON, link, cx);
        press("run.debug", cx);
        real.wait_stop(2, cx);
        let reason = real.workspace.read_with(cx, |workspace, cx| {
            workspace
                .debugger
                .read(cx)
                .session()
                .unwrap()
                .reason
                .clone()
        });
        assert!(
            reason.contains("Eccezione: ZeroDivisionError, division by zero"),
            "{reason}"
        );
        press("run.resume", cx);
        let output = finish(&real, cx);
        assert!(
            output.contains("ciao") && output.contains("uscita 1"),
            "{output}"
        );
    }

    /// Il figlio ha una connessione sua, ma stack e comandi sono quelli di sempre.
    #[gpui::test]
    #[ignore = "serve un ambiente virtuale con debugpy"]
    fn a_python_child_is_followed(cx: &mut TestAppContext) {
        let code = "import multiprocessing, os
def lavora(m):
    m += 1
    print('figlio', m)
if __name__ == '__main__':
    multiprocessing.set_start_method('spawn')
    figlio = multiprocessing.Process(target=lavora, args=(41,))
    figlio.start()
    figlio.join()
    print('padre')
";
        let (real, cx) = Real::new("prova.py", code, run::PYTHON, link, cx);
        toggle(&real.workspace, &real.path, 2, cx);
        press("run.debug", cx);
        real.wait_stop(2, cx);
        real.wait_row("m=41", cx);
        press("run.step-over", cx);
        real.wait_stop(3, cx);
        real.wait_row("m=42", cx);
        press("run.resume", cx);
        let output = finish(&real, cx);
        assert!(output.contains("figlio 42"), "{output}");
        assert!(
            output.contains("padre") && output.contains("uscita 0"),
            "{output}"
        );
    }
}
