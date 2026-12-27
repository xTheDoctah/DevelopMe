//! Problemi e suggerimenti che l'editor riceve da un server.

use std::{fs, rc::Rc};

use developme_core::{Document, EditKind};
use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use serde_json::json;

use crate::{
    completion::Item,
    editor::{Diagnostic, Editor, Severity, Wanted},
    tests::{all_plugins, open, press, temporary, text},
    workspace::Workspace,
};

fn problem(range: std::ops::Range<usize>, severity: Severity) -> Diagnostic {
    Diagnostic {
        range,
        severity,
        message: "non va".into(),
        source: "ts 1".into(),
    }
}

fn item(label: &str, from: usize) -> Item {
    Item {
        label: label.into(),
        detail: String::new(),
        kind: "funzione",
        insert: label.into(),
        from,
        sort: String::new(),
        data: None,
    }
}

fn editor(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<Editor> {
    workspace.read_with(cx, |workspace, _| workspace.editor().clone())
}

fn problems(editor: &Entity<Editor>, cx: &VisualTestContext) -> Vec<String> {
    editor.read_with(cx, |editor, _| {
        let found = editor.diagnostics.iter();
        found
            .map(|found| editor.document.slice(found.range.clone()))
            .collect()
    })
}

fn labels(editor: &Entity<Editor>, cx: &VisualTestContext) -> Vec<String> {
    editor.read_with(cx, |editor, _| {
        let items = editor.completion.iter().flat_map(|found| &found.items);
        items.map(|item| item.label.clone()).collect()
    })
}

/// Il documento di prova, servito da un server.
fn write(editor: &Entity<Editor>, text: &str, cx: &mut VisualTestContext) {
    editor.update_in(cx, |editor, window, cx| {
        editor.set_document(Document::new(text), window, cx);
        editor.triggers = Some(Rc::new(vec![".".into(), " ".into()]));
    });
}

#[gpui::test]
fn problems_follow_the_text(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let path = project.path().join("a.ts");
    fs::write(&path, "uno due tre\n").unwrap();
    let (workspace, cx) = open(Some(&path), all_plugins(), &config, cx);
    let editor = editor(&workspace, cx);
    editor.update(cx, |editor, cx| {
        let found = [8..11, 4..7, 0..3].map(|range| problem(range, Severity::Error));
        editor.set_diagnostics(found.into(), cx);
    });
    let replace = |range: std::ops::Range<usize>, text: &str, cx: &mut VisualTestContext| {
        editor.update_in(cx, |editor, window, cx| {
            editor.document.replace(range, text, EditKind::Other);
            editor.changed(window, cx);
        });
    };
    assert_eq!(problems(&editor, cx), ["uno", "due", "tre"]);
    replace(0..0, "è ", cx);
    assert_eq!(problems(&editor, cx), ["uno", "due", "tre"]);
    replace(8..8, "XY", cx);
    assert_eq!(problems(&editor, cx), ["uno", "dXYue", "tre"]);
    press("edit.undo", cx);
    assert_eq!(problems(&editor, cx), ["uno", "due", "tre"]);
    replace(5..12, "", cx);
    assert_eq!(text(&workspace, cx), "è unre\n");
    // "due" è sparito, degli altri resta un pezzo.
    assert_eq!(problems(&editor, cx), ["un", "re"]);

    press("file.save-all", cx);
    fs::write(&path, "è").unwrap();
    editor.update_in(cx, |editor, window, cx| {
        assert!(editor.document.reload().unwrap());
        editor.changed(window, cx);
    });
    cx.run_until_parked();
    assert!(problems(&editor, cx).is_empty(), "il testo non c'è più");
}

#[gpui::test]
fn problems_are_visited_and_explained(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    let editor = editor(&workspace, cx);
    write(&editor, "\tuno\ndue\n\ntre", cx);
    let set = |found: Vec<Diagnostic>, cx: &mut VisualTestContext| {
        editor.update(cx, |editor, cx| editor.set_diagnostics(found, cx));
        cx.run_until_parked();
    };
    let cursor = |cx: &mut VisualTestContext| {
        editor.read_with(cx, |editor, _| editor.document.selection().head)
    };
    // Gli intervalli vuoti prendono un carattere: dopo, o prima a fine riga.
    set(
        vec![
            problem(13..13, Severity::Error),
            problem(5..5, Severity::Warning),
            problem(1..1, Severity::Error),
        ],
        cx,
    );
    assert_eq!(problems(&editor, cx), ["u", "d", "e"]);
    press("edit.next-problem", cx);
    assert_eq!(cursor(cx), 1);
    press("edit.next-problem", cx);
    assert_eq!(cursor(cx), 12, "prima solo gli errori");
    press("edit.next-problem", cx);
    assert_eq!(cursor(cx), 1);
    press("edit.previous-problem", cx);
    assert_eq!(cursor(cx), 12);
    set(vec![problem(5..8, Severity::Warning)], cx);
    press("edit.next-problem", cx);
    assert_eq!(cursor(cx), 5);
    editor.read_with(cx, |editor, _| {
        let found = editor.diagnostic_at_cursor().unwrap();
        assert_eq!(found.severity, Severity::Warning);
    });

    let at = editor.read_with(cx, |editor, _| {
        let layout = editor.layout.as_ref().unwrap();
        layout.position_of(6, &editor.document).unwrap() + point(px(1.), px(5.))
    });
    let shown = |cx: &mut VisualTestContext| cx.debug_bounds("problem").is_some();
    cx.simulate_mouse_move(at, None::<MouseButton>, Modifiers::default());
    assert!(!shown(cx));
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(400));
    cx.run_until_parked();
    assert!(shown(cx));
    let far = at + point(px(300.), px(0.));
    cx.simulate_mouse_move(far, None::<MouseButton>, Modifiers::default());
    cx.run_until_parked();
    assert!(!shown(cx), "oltre la fine della riga");
}

#[gpui::test]
fn offers_are_filtered_and_accepted(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    let editor = editor(&workspace, cx);
    write(&editor, "", cx);
    let wanted = |cx: &mut VisualTestContext| editor.update(cx, |editor, _| editor.wanted.take());
    let offer = |items: Vec<Item>, start, incomplete, cx: &mut VisualTestContext| {
        editor.update(cx, |editor, cx| {
            editor.offer(items, start, incomplete, false, cx)
        });
        cx.run_until_parked();
    };
    cx.simulate_input("m");
    let word = |start| Wanted {
        start,
        trigger: None,
        asked: false,
    };
    assert_eq!(wanted(cx), Some(word(0)));
    offer(
        vec![item("mare", 0), item("mio", 0), item("altro", 0)],
        0,
        false,
        cx,
    );
    assert_eq!(labels(&editor, cx), ["mare", "mio"]);
    cx.simulate_input("i");
    assert_eq!(labels(&editor, cx), ["mio"]);
    assert_eq!(wanted(cx), None, "basta filtrare");
    cx.simulate_keystrokes("backspace");
    assert_eq!(labels(&editor, cx), ["mare", "mio"]);
    cx.simulate_input("io");
    assert!(labels(&editor, cx).is_empty(), "il nome è già intero");
    cx.simulate_input(" ");
    assert_eq!(wanted(cx), None);
    cx.simulate_keystrokes("backspace");
    cx.simulate_input(".");
    let trigger = wanted(cx).unwrap();
    assert_eq!((trigger.start, trigger.trigger.as_deref()), (4, Some(".")));

    // Una risposta per un altro punto non conta.
    offer(vec![item("x", 0)], 0, false, cx);
    assert!(labels(&editor, cx).is_empty());
    // Alcuni server sostituiscono anche il punto.
    let versa = Item {
        insert: "?.versa".into(),
        data: Some(json!({"label": "versa"})),
        ..item("versa", 3)
    };
    offer(vec![versa], 4, true, cx);
    cx.simulate_input("v");
    assert_eq!(wanted(cx), Some(word(4)), "l'elenco era incompleto");
    assert_eq!(labels(&editor, cx), ["versa"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&workspace, cx), "mio?.versa");
    editor.update(cx, |editor, _| {
        let accepted = editor.accepted.take().unwrap();
        assert_eq!(accepted.before, "mio");
        assert_eq!(accepted.item["label"], "versa");
    });

    // Su richiesta e senza risposte, le parole del file.
    write(&editor, "salvare sal", cx);
    cx.simulate_keystrokes("end");
    press("edit.complete", cx);
    assert!(wanted(cx).unwrap().asked);
    editor.update(cx, |editor, cx| {
        editor.offer(Vec::new(), 8, false, true, cx)
    });
    assert_eq!(labels(&editor, cx), ["salvare"]);
}
