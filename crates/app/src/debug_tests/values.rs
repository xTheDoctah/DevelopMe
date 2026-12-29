//! Condizioni, espressioni osservate e modifica dei valori, con un adapter finto.

use gpui::{Modifiers, MouseButton};

use super::*;

fn right_click(selector: &'static str, cx: &mut VisualTestContext) {
    let position = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
}

pub fn set_condition(
    workspace: &Entity<Workspace>,
    path: &Path,
    line: usize,
    condition: &str,
    cx: &mut VisualTestContext,
) {
    workspace.update(cx, |workspace, cx| {
        (workspace.breakpoints).update(cx, |found, cx| {
            found.set_condition(path, line, condition, cx)
        })
    });
    cx.run_until_parked();
}

/// Ciò che si vede, anche senza una sessione.
fn shown(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<String> {
    workspace.read_with(cx, |workspace, cx| {
        let rows = workspace.debugger.read(cx).rows().iter();
        let rows = rows.map(|row| format!("{}{}={}", " ".repeat(row.depth), row.name, row.value));
        rows.collect()
    })
}

/// Scrive nel campo Valuta e chiede di osservare.
pub fn watch(expression: &str, cx: &mut VisualTestContext) {
    click("debug-input", cx);
    press("edit.select-all", cx);
    cx.simulate_input(expression);
    click("debug-watch", cx);
}

/// Risponde a scope e variabili, che si chiedono prima delle espressioni osservate.
fn frame_values(bench: &Bench, scopes: &Value, cx: &mut VisualTestContext) {
    bench.scopes(scopes, cx);
    let locals = bench.next("variables", cx);
    bench.variables(&locals, cx);
}

fn halt(bench: &Bench, cx: &mut VisualTestContext) {
    let [_, stack] = bench.stopped(1, cx);
    let frames = [bench.frame(10, 1, 3), bench.frame(11, 0, 2)];
    bench.answer(&stack, json!({ "stackFrames": frames }), cx);
}

/// Fermo, con un adapter che sa fare queste cose.
fn halted_with(can: Value, cx: &mut TestAppContext) -> (Bench, &mut VisualTestContext) {
    let (bench, hello, cx) = Bench::new(cx);
    bench.answer(&hello, can, cx);
    bench.next("launch", cx);
    bench.event("initialized", Value::Null, cx);
    bench.next("setBreakpoints", cx);
    bench.next("setBreakpoints", cx);
    bench.halted(cx);
    (bench, cx)
}

#[gpui::test]
fn conditions_reach_the_adapter(cx: &mut TestAppContext) {
    let (bench, hello, cx) = Bench::new(cx);
    let (workspace, path) = (&bench.workspace, &bench.paths[0]);
    set_condition(workspace, path, 1, " n > 3 ", cx);
    bench.answer(&hello, json!({"supportsConditionalBreakpoints": true}), cx);
    bench.next("launch", cx);
    bench.event("initialized", Value::Null, cx);
    let sent = bench.next("setBreakpoints", cx);
    let expected = json!([{"line": 2, "condition": "n > 3"}]);
    assert_eq!(sent["arguments"]["breakpoints"], expected);
    let other = bench.next("setBreakpoints", cx);
    assert_eq!(other["arguments"]["breakpoints"], json!([{"line": 3}]));

    // In sospeso non è un errore, rifiutata sì.
    let wait = json!({"breakpoints": [{"id": 1, "verified": false, "reason": "pending",
        "message": "non ancora"}]});
    bench.answer(&sent, wait, cx);
    assert_eq!(message(workspace, cx), "");
    set_condition(workspace, path, 1, "n >", cx);
    let sent = bench.next("setBreakpoints", cx);
    let failed = json!({"breakpoints": [{"verified": false, "reason": "failed",
        "message": "errore di sintassi"}]});
    bench.answer(&sent, failed, cx);
    let text = "Condizione sbagliata in a.py:2: errore di sintassi";
    assert_eq!(message(workspace, cx), text);
    assert!(output(workspace, cx).contains(text));
    assert!(cx.debug_bounds("debug-rejected-0").is_some());
    assert!(cx.debug_bounds("debug-rejected-1").is_none());
}

#[gpui::test]
fn conditions_are_never_dropped_silently(cx: &mut TestAppContext) {
    let (bench, hello, cx) = Bench::new(cx);
    let (workspace, path) = (&bench.workspace, &bench.paths[0]);
    set_condition(workspace, path, 0, "n > 3", cx);
    bench.answer(&hello, json!({}), cx);
    bench.next("launch", cx);
    bench.event("initialized", Value::Null, cx);
    let sent = bench.next("setBreakpoints", cx);
    assert_eq!(
        sent["arguments"]["breakpoints"],
        json!([{"line": 2}]),
        "solo quello senza condizione"
    );
    assert!(message(workspace, cx).contains("non accetta condizioni"));
    assert!(output(workspace, cx).contains("non accetta condizioni"));
    let accepted = json!({"breakpoints": [{"id": 1, "verified": true}]});
    bench.answer(&sent, accepted, cx);
    bench.next("setBreakpoints", cx);
    assert!(cx.debug_bounds("debug-rejected-0").is_some());
    assert!(cx.debug_bounds("debug-rejected-1").is_none());
    // Tolta la condizione, si manda.
    set_condition(workspace, path, 0, "", cx);
    let sent = bench.next("setBreakpoints", cx);
    let lines = json!([{"line": 1}, {"line": 2}]);
    assert_eq!(sent["arguments"]["breakpoints"], lines);
}

#[gpui::test]
fn breakpoints_are_listed_without_a_session(cx: &mut TestAppContext) {
    let (config, folder) = (temporary(), temporary());
    let path = folder.path().join("a.py");
    fs::write(&path, "uno\ndue\ntre\n").unwrap();
    let (workspace, cx) = open(Some(folder.path()), all_plugins(), &config, cx);
    toggle(&workspace, &path, 0, cx);
    set_condition(&workspace, &path, 2, "n > 3", cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_tool("debug", window, cx)
    });
    cx.run_until_parked();
    let lines = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let found = workspace.breakpoints.read(cx).of(&path).iter();
            found
                .map(|found| (found.line, found.enabled))
                .collect::<Vec<_>>()
        })
    };
    click("debug-breakpoint-1", cx);
    workspace.read_with(cx, |workspace, cx| {
        let document = &workspace.editor().read(cx).document;
        assert_eq!(document.path(), Some(path.as_path()));
        assert_eq!(document.line_of(document.selection().head), 2);
    });
    click("debug-breakpoint-enabled-1", cx);
    assert_eq!(lines(cx), [(0, true), (2, false)]);
    click("debug-breakpoint-remove-0", cx);
    assert_eq!(lines(cx), [(2, false)]);
    right_click("debug-breakpoint-0", cx);
    click("item-breakpoint-toggle", cx);
    assert!(lines(cx).is_empty());
    cx.run_until_parked();
    assert!(cx.debug_bounds("debug-breakpoint-0").is_none());
}

#[gpui::test]
fn watches_are_evaluated_at_every_stop(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let workspace = &bench.workspace;
    watch("io.x", cx);
    // Con la tastiera, e una già presente.
    for _ in 0..2 {
        press("edit.select-all", cx);
        cx.simulate_input("n * 2");
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-enter"
        } else {
            "ctrl-enter"
        });
    }
    bench.nothing(cx);
    assert_eq!(shown(workspace, cx), ["io.x=", "n * 2="]);

    halt(&bench, cx);
    let scopes = bench.next("scopes", cx);
    let old = bench.next("evaluate", cx);
    let expected = json!({"expression": "io.x", "frameId": 10, "context": "watch"});
    assert_eq!(old["arguments"], expected);
    let second = bench.next("evaluate", cx);
    frame_values(&bench, &scopes, cx);
    bench.refuse(&second, "n non c'è", cx);
    assert_eq!(
        shown(workspace, cx)[..4],
        ["io.x=", "n * 2=n non c'è", "Locali=", " n=41"]
    );

    // Un altro frame: la risposta di prima non vale più.
    click("debug-frame-1", cx);
    let scopes = bench.next("scopes", cx);
    let first = bench.next("evaluate", cx);
    assert_eq!(first["arguments"]["frameId"], 11);
    let second = bench.next("evaluate", cx);
    bench.answer(&old, json!({"result": "vecchio"}), cx);
    let list = json!({"result": "[1]", "variablesReference": 7});
    bench.answer(&first, list.clone(), cx);
    bench.answer(&second, json!({"result": "82"}), cx);
    frame_values(&bench, &scopes, cx);
    assert_eq!(
        shown(workspace, cx)[..3],
        ["io.x=[1]", "n * 2=82", "Locali="]
    );
    click("debug-row-io.x", cx);
    let inside = bench.next("variables", cx);
    let one = json!({"variables": [{"name": "0", "value": "1", "variablesReference": 0}]});
    bench.answer(&inside, one.clone(), cx);

    // Il campo Valuta mette il suo valore dopo quelle osservate.
    click("debug-input", cx);
    press("edit.select-all", cx);
    cx.simulate_input("tre");
    cx.simulate_keystrokes("enter");
    let asked = bench.next("evaluate", cx);
    bench.answer(&asked, json!({"result": "3"}), cx);
    assert_eq!(
        shown(workspace, cx)[..5],
        ["io.x=[1]", " 0=1", "n * 2=82", "tre=3", "Locali="]
    );

    // Aggiunta e tolta da fermi, senza rifare il resto.
    watch("altra", cx);
    let asked = bench.next("evaluate", cx);
    click("debug-unwatch-altra", cx);
    bench.answer(&asked, json!({"result": "tardi"}), cx);
    bench.nothing(cx);
    assert_eq!(shown(workspace, cx)[2..4], ["n * 2=82", "tre=3"]);

    // Al passo dopo resta aperta.
    press("run.step-over", cx);
    bench.next("next", cx);
    assert_eq!(shown(workspace, cx), ["io.x=", "n * 2="]);
    bench.answer(&second, json!({"result": "vecchio"}), cx);
    halt(&bench, cx);
    bench.next("scopes", cx);
    let first = bench.next("evaluate", cx);
    bench.next("evaluate", cx);
    bench.answer(&first, list, cx);
    let inside = bench.next("variables", cx);
    assert_eq!(inside["arguments"]["variablesReference"], 7);
    bench.answer(&inside, one, cx);
    click("debug-unwatch-io.x", cx);
    assert_eq!(shown(workspace, cx), ["n * 2="], "con ciò che conteneva");
    press("run.stop", cx);
    assert_eq!(shown(workspace, cx), ["n * 2="]);
}

#[gpui::test]
fn watches_are_remembered_for_each_project(cx: &mut TestAppContext) {
    let (config, first, second) = (temporary(), temporary(), temporary());
    {
        let (workspace, cx) = open(Some(first.path()), all_plugins(), &config, cx);
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_tool("debug", window, cx)
        });
        cx.run_until_parked();
        for expression in ["a", "b", "c"] {
            watch(expression, cx);
        }
        cx.run_until_parked();
        click("debug-unwatch-b", cx);
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.show_folder(second.path(), window, cx)
        });
        cx.run_until_parked();
        assert!(shown(&workspace, cx).is_empty(), "è un altro progetto");
    }
    let (workspace, cx) = open(Some(first.path()), all_plugins(), &config, cx);
    assert_eq!(shown(&workspace, cx), ["a=", "c="]);
    // Un file rotto non si sovrascrive.
    let saved = config.path().join("watches.json");
    fs::write(&saved, "{ rotto").unwrap();
    workspace.update(cx, |workspace, cx| {
        let watches = workspace.debugger.read(cx).watches().clone();
        watches.update(cx, |watches, cx| watches.add("d", cx));
    });
    cx.run_until_parked();
    assert!(message(&workspace, cx).contains("non salvate"));
    assert_eq!(fs::read_to_string(&saved).unwrap(), "{ rotto");
}

#[gpui::test]
fn values_can_be_changed(cx: &mut TestAppContext) {
    let (bench, cx) = halted_with(json!({"supportsSetVariable": true}), cx);
    let workspace = &bench.workspace;
    watch("n + 1", cx);
    let asked = bench.next("evaluate", cx);
    bench.answer(&asked, json!({"result": "42"}), cx);
    // Uno scope non ha un valore, e un'espressione non si cambia con `setVariable`.
    let editable = |name: &str, cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let debugger = workspace.debugger.read(cx);
            let row = debugger.rows().iter().find(|row| row.name == name).unwrap();
            debugger.assignment(row.id).is_some()
        })
    };
    let found = ["Locali", "n + 1", "n", "io"].map(|name| editable(name, cx));
    assert_eq!(found, [false, false, true, true]);

    right_click("debug-row-n", cx);
    click("item-variable-edit", cx);
    cx.simulate_input("7");
    cx.simulate_keystrokes("enter");
    let asked = bench.next("setVariable", cx);
    let expected = json!({"variablesReference": 100, "name": "n", "value": "7"});
    assert_eq!(asked["arguments"], expected);
    bench.refuse(&asked, "è costante", cx);
    let text = message(workspace, cx);
    assert!(text.contains("«n» non è cambiata: è costante"), "{text}");
    bench.nothing(cx);

    right_click("debug-row-n", cx);
    click("item-variable-edit", cx);
    cx.simulate_keystrokes("enter");
    let asked = bench.next("setVariable", cx);
    assert_eq!(
        asked["arguments"]["value"], "41",
        "propone quello di adesso"
    );
    bench.answer(&asked, json!({"value": "41"}), cx);
    // Si rilegge tutto, osservate comprese.
    let scopes = bench.next("scopes", cx);
    let asked = bench.next("evaluate", cx);
    assert_eq!(asked["arguments"]["expression"], "n + 1");
    frame_values(&bench, &scopes, cx);
    bench.answer(&asked, json!({"result": "8"}), cx);
    assert_eq!(shown(workspace, cx)[..2], ["n + 1=8", "Locali="]);

    // Il programma riparte mentre si scrive.
    right_click("debug-row-n", cx);
    click("item-variable-edit", cx);
    let going = json!({"threadId": 1, "allThreadsContinued": true});
    bench.event("continued", going, cx);
    cx.simulate_input("7");
    cx.simulate_keystrokes("enter");
    bench.nothing(cx);
    assert!(message(workspace, cx).contains("non è più fermo"));
}

#[gpui::test]
fn expressions_are_changed_where_the_adapter_can(cx: &mut TestAppContext) {
    let can = json!({"supportsSetVariable": true, "supportsSetExpression": true});
    let (bench, cx) = halted_with(can, cx);
    let workspace = &bench.workspace;
    click("debug-row-io", cx);
    let inside = bench.next("variables", cx);
    let variables = json!([
        {"name": "x", "value": "1", "evaluateName": "io.x", "variablesReference": 0},
        {"name": "len()", "value": "3", "evaluateName": "len(io)", "variablesReference": 0,
            "presentationHint": {"attributes": ["readOnly"]}},
    ]);
    bench.answer(&inside, json!({ "variables": variables }), cx);
    right_click("debug-row-len()", cx);
    // La voce è spenta.
    click("item-variable-edit", cx);
    workspace.read_with(cx, |workspace, _| assert!(workspace.prompt.is_none()));
    cx.simulate_click(
        gpui::point(gpui::px(5.), gpui::px(5.)),
        Modifiers::default(),
    );

    right_click("debug-row-x", cx);
    click("item-variable-edit", cx);
    cx.simulate_input("5");
    cx.simulate_keystrokes("enter");
    let asked = bench.next("setExpression", cx);
    let expected = json!({"expression": "io.x", "frameId": 10, "value": "5"});
    assert_eq!(asked["arguments"], expected);
    bench.answer(&asked, json!({"value": "5"}), cx);
    let scopes = bench.next("scopes", cx);
    frame_values(&bench, &scopes, cx);
    // `io` era aperta.
    bench.next("variables", cx);

    // Senza espressione, come con gdb, si usa `setVariable`.
    right_click("debug-row-n", cx);
    click("item-variable-watch", cx);
    let asked = bench.next("evaluate", cx);
    bench.answer(&asked, json!({"result": "41"}), cx);
    assert_eq!(shown(workspace, cx)[..2], ["n=41", "Locali="]);
    // Quella osservata ha sempre un'espressione.
    let changed = workspace.update(cx, |workspace, cx| {
        workspace.debugger.update(cx, |debugger, cx| {
            let found = debugger.rows()[0].id;
            let assignment = debugger.assignment(found).unwrap();
            debugger.assign(&assignment, "9", cx);
            found
        })
    });
    assert!(changed > 0);
    let asked = bench.next("setExpression", cx);
    assert_eq!(asked["arguments"]["expression"], "n");
}
