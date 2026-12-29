//! I breakpoint, dal margine dell'editor ai file di stato.

use std::{
    fs,
    path::{Path, PathBuf},
};

use gpui::{
    Background, Entity, Modifiers, MouseButton, Rgba, TestAppContext, VisualTestContext, point, px,
};

use crate::{
    tests::{all_plugins, click, open, press, temporary, text},
    theme,
    workspace::Workspace,
};

/// Le righe di un file, con `false` per i breakpoint disattivati.
fn lines(workspace: &Entity<Workspace>, path: &Path, cx: &VisualTestContext) -> Vec<(usize, bool)> {
    workspace.read_with(cx, |workspace, cx| {
        let found = workspace.breakpoints.read(cx).of(path).iter();
        found.map(|found| (found.line, found.enabled)).collect()
    })
}

/// Quelli che l'editor aperto disegna.
fn drawn(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<usize> {
    workspace.read_with(cx, |workspace, cx| {
        let found = workspace.editor().read(cx).breakpoints.iter();
        found.map(|found| found.line).collect()
    })
}

fn show(workspace: &Entity<Workspace>, path: &Path, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(path, false, window, cx)
    });
    cx.run_until_parked();
}

/// Un clic dove sta, o starebbe, il pallino della riga.
fn click_dot(
    workspace: &Entity<Workspace>,
    line: usize,
    modifiers: Modifiers,
    cx: &mut VisualTestContext,
) {
    let bounds = workspace.read_with(cx, |workspace, cx| {
        let layout = workspace.editor().read(cx).layout.as_ref().unwrap();
        layout.breakpoint_bounds(line).unwrap()
    });
    cx.simulate_click(bounds.center(), modifiers);
}

/// Quanti rettangoli di questo colore ci sono nella finestra. Uno arrotondato ne usa più d'uno.
fn painted(color: Rgba, cx: &mut VisualTestContext) -> usize {
    cx.run_until_parked();
    let quads = cx.update(|window, _| window.painted_quads());
    let same = quads
        .iter()
        .filter(|quad| quad.background == Background::from(color));
    same.count()
}

fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, Vec<PathBuf>) {
    let project = temporary();
    let paths = files.iter().map(|(name, text)| {
        let path = project.path().join(name);
        fs::write(&path, text).unwrap();
        path
    });
    let paths = paths.collect();
    (project, paths)
}

#[gpui::test]
fn the_margin_and_the_command_toggle_breakpoints(cx: &mut TestAppContext) {
    let config = temporary();
    let (root, paths) = project(&[("a.rs", "uno\ndue\ntre\n")]);
    let path = &paths[0];
    let (workspace, cx) = open(Some(root.path()), all_plugins(), &config, cx);
    show(&workspace, path, cx);
    let none = Modifiers::default();

    click_dot(&workspace, 2, none, cx);
    click_dot(&workspace, 0, none, cx);
    assert_eq!(lines(&workspace, path, cx), [(0, true), (2, true)]);
    assert_eq!(drawn(&workspace, cx), [0, 2]);
    click_dot(&workspace, 0, Modifiers::alt(), cx);
    assert_eq!(lines(&workspace, path, cx), [(0, false), (2, true)]);
    workspace.read_with(cx, |workspace, cx| {
        let active: Vec<_> = workspace.breakpoints.read(cx).active().collect();
        assert_eq!(active, [(path.as_path(), vec![2])]);
        // Il cursore non si è mosso.
        let document = &workspace.editor().read(cx).document;
        assert_eq!(document.selection().range(), 0..0);
    });
    click_dot(&workspace, 0, none, cx);
    // Sotto l'ultima riga non c'è nulla da segnare.
    click_dot(&workspace, 9, none, cx);
    assert_eq!(lines(&workspace, path, cx), [(2, true)]);

    workspace.update_in(cx, |workspace, window, cx| {
        let editor = workspace.editor().clone();
        editor.update(cx, |editor, cx| editor.select(5..5, window, cx));
    });
    press("run.breakpoint", cx);
    assert_eq!(lines(&workspace, path, cx), [(1, true), (2, true)]);
    // Su macOS i menu sono quelli del sistema.
    if cfg!(target_os = "macos") {
        press("run.breakpoint", cx);
    } else {
        click("menu-Esegui", cx);
        click("item-run.breakpoint", cx);
    }
    assert_eq!(lines(&workspace, path, cx), [(2, true)]);
}

#[gpui::test]
fn line_numbers_still_select(cx: &mut TestAppContext) {
    let config = temporary();
    let (root, paths) = project(&[("a.rs", "uno\ndue\ntre\n")]);
    let (workspace, cx) = open(Some(root.path()), all_plugins(), &config, cx);
    show(&workspace, &paths[0], cx);
    let number = |line: usize, cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let editor = workspace.editor().read(cx);
            let layout = editor.layout.as_ref().unwrap();
            let start = editor.document.line_start(line);
            let text = layout.position_of(start, &editor.document).unwrap();
            text + point(px(-18.), px(5.))
        })
    };
    let selected = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            workspace.editor().read(cx).document.selection().range()
        })
    };
    let (from, to) = (number(1, cx), number(2, cx));
    cx.simulate_click(from, Modifiers::default());
    assert_eq!(selected(cx), 4..4);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(selected(cx), 4..8);
    assert!(drawn(&workspace, cx).is_empty());
}

#[gpui::test]
fn breakpoints_follow_the_text(cx: &mut TestAppContext) {
    let config = temporary();
    let (root, paths) = project(&[("a.rs", "uno\ndue\ntre")]);
    let path = &paths[0];
    let (workspace, cx) = open(Some(root.path()), all_plugins(), &config, cx);
    show(&workspace, path, cx);
    click_dot(&workspace, 1, Modifiers::default(), cx);
    click_dot(&workspace, 2, Modifiers::alt(), cx);
    cx.simulate_keystrokes("enter enter");
    assert_eq!(lines(&workspace, path, cx), [(3, true)]);
    assert_eq!(drawn(&workspace, cx), [3]);
    press("edit.undo", cx);
    press("edit.undo", cx);
    assert_eq!(lines(&workspace, path, cx), [(1, true)]);
    press("edit.delete-line", cx);
    assert_eq!(text(&workspace, cx), "due\ntre");
    assert_eq!(lines(&workspace, path, cx), [(0, true)]);
    // Con la sua riga sparisce anche il breakpoint.
    press("edit.delete-line", cx);
    assert!(lines(&workspace, path, cx).is_empty());
    assert!(drawn(&workspace, cx).is_empty());

    // Anche quando il file cambia fuori dall'editor.
    press("file.save-all", cx);
    click_dot(&workspace, 0, Modifiers::default(), cx);
    fs::write(path, "zero\nuno\ntre").unwrap();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.refresh_all(window, cx)
    });
    cx.run_until_parked();
    assert_eq!(lines(&workspace, path, cx), [(2, true)]);
}

#[gpui::test]
fn breakpoints_are_remembered_for_each_project(cx: &mut TestAppContext) {
    let config = temporary();
    // Uno stato salvato prima che esistessero i breakpoint.
    fs::write(config.path().join("session.json"), r#"{"files": []}"#).unwrap();
    let (first, paths) = project(&[("a.rs", "uno\ndue\n"), ("b.rs", "uno\ndue\n")]);
    let (second, others) = project(&[("c.rs", "uno\n")]);
    {
        let (workspace, cx) = open(Some(first.path()), all_plugins(), &config, cx);
        show(&workspace, &paths[0], cx);
        click_dot(&workspace, 1, Modifiers::default(), cx);
        show(&workspace, &paths[1], cx);
        click_dot(&workspace, 0, Modifiers::default(), cx);
        click_dot(&workspace, 0, Modifiers::alt(), cx);
        // Gli spostamenti si salvano insieme al file.
        show(&workspace, &paths[0], cx);
        cx.simulate_keystrokes("enter");
        press("file.save-all", cx);

        workspace.update_in(cx, |workspace, window, cx| {
            workspace.show_folder(second.path(), window, cx)
        });
        cx.run_until_parked();
        assert!(drawn(&workspace, cx).is_empty(), "è un altro progetto");
        show(&workspace, &others[0], cx);
        click_dot(&workspace, 0, Modifiers::default(), cx);
    }
    let (workspace, cx) = open(Some(first.path()), all_plugins(), &config, cx);
    assert_eq!(lines(&workspace, &paths[0], cx), [(2, true)]);
    assert_eq!(lines(&workspace, &paths[1], cx), [(0, false)]);
    assert!(lines(&workspace, &others[0], cx).is_empty());
    // Il file si è accorciato mentre era chiuso.
    fs::write(&paths[0], "uno").unwrap();
    show(&workspace, &paths[0], cx);
    assert!(lines(&workspace, &paths[0], cx).is_empty());
    assert!(!first.path().join(".devme").exists());
}

#[gpui::test]
fn a_broken_file_of_breakpoints_is_not_overwritten(cx: &mut TestAppContext) {
    let config = temporary();
    let saved = config.path().join("breakpoints.json");
    fs::write(&saved, "{ rotto").unwrap();
    let (root, paths) = project(&[("a.rs", "uno\n")]);
    let (workspace, cx) = open(Some(root.path()), all_plugins(), &config, cx);
    show(&workspace, &paths[0], cx);
    click_dot(&workspace, 0, Modifiers::default(), cx);
    assert_eq!(drawn(&workspace, cx), [0]);
    let message = workspace.read_with(cx, |workspace, _| workspace.message_text());
    assert!(message.unwrap().contains("Breakpoint non salvati"));
    assert_eq!(fs::read_to_string(&saved).unwrap(), "{ rotto");
}

#[gpui::test]
fn breakpoints_follow_the_file(cx: &mut TestAppContext) {
    let config = temporary();
    let (root, paths) = project(&[("a.rs", "uno\ndue\n")]);
    let (workspace, cx) = open(Some(root.path()), all_plugins(), &config, cx);
    // Un documento senza file non ne può avere.
    cx.simulate_input("x");
    press("run.breakpoint", cx);
    let message = workspace.read_with(cx, |workspace, _| workspace.message_text());
    assert!(message.unwrap().contains("salva prima"));
    assert!(drawn(&workspace, cx).is_empty());

    show(&workspace, &paths[0], cx);
    click_dot(&workspace, 1, Modifiers::default(), cx);
    let position = cx.debug_bounds("tree-a.rs").unwrap().center();
    cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
    click("item-rename", cx);
    cx.simulate_input("b");
    cx.simulate_keystrokes("enter");
    let renamed = root.path().join("b.rs");
    assert!(lines(&workspace, &paths[0], cx).is_empty());
    assert_eq!(lines(&workspace, &renamed, cx), [(1, true)]);
    assert_eq!(drawn(&workspace, cx), [1]);

    // Salvare con un altro nome li copia.
    let copy = root.path().join("copia.rs");
    workspace.update_in(cx, |workspace, window, cx| {
        let editor = workspace.editor().clone();
        workspace.store(&editor, &copy, window, cx).unwrap();
    });
    cx.run_until_parked();
    assert_eq!(lines(&workspace, &renamed, cx), [(1, true)]);
    assert_eq!(lines(&workspace, &copy, cx), [(1, true)]);
    assert_eq!(drawn(&workspace, cx), [1]);

    let position = cx.debug_bounds("tree-copia.rs").unwrap().center();
    cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
    click("item-delete", cx);
    cx.simulate_prompt_answer("Elimina");
    cx.run_until_parked();
    assert!(lines(&workspace, &copy, cx).is_empty());
    assert_eq!(lines(&workspace, &renamed, cx), [(1, true)]);
}

#[gpui::test]
fn breakpoints_and_the_execution_line_are_drawn(cx: &mut TestAppContext) {
    let config = temporary();
    let (root, paths) = project(&[("a.rs", "uno\ndue\n")]);
    let (workspace, cx) = open(Some(root.path()), all_plugins(), &config, cx);
    show(&workspace, &paths[0], cx);
    let editor = workspace.read_with(cx, |workspace, _| workspace.editor().clone());
    // Una riga che non c'è si ignora.
    for (line, visible) in [(Some(1), true), (Some(100), false), (None, false)] {
        editor.update(cx, |editor, cx| editor.set_execution_line(line, cx));
        cx.run_until_parked();
        let color = cx.update(|_, cx| theme::colors(cx).execution_line);
        assert_eq!(painted(color, cx) > 0, visible, "{line:?}");
    }
    editor.update(cx, |editor, cx| editor.set_execution_line(Some(0), cx));
    let color = cx.update(|_, cx| theme::colors(cx).error);
    assert_eq!(painted(color, cx), 0);
    click_dot(&workspace, 1, Modifiers::default(), cx);
    assert!(painted(color, cx) > 0);
    click_dot(&workspace, 1, Modifiers::alt(), cx);
    assert_eq!(painted(color, cx), 0, "resta solo il contorno");
}

fn conditions(
    workspace: &Entity<Workspace>,
    path: &Path,
    cx: &VisualTestContext,
) -> Vec<(usize, Option<String>)> {
    workspace.read_with(cx, |workspace, cx| {
        let found = workspace.breakpoints.read(cx).of(path).iter();
        found
            .map(|found| (found.line, found.condition.clone()))
            .collect()
    })
}

/// Un clic destro nel margine, sulla riga.
fn right_click_dot(workspace: &Entity<Workspace>, line: usize, cx: &mut VisualTestContext) {
    let bounds = workspace.read_with(cx, |workspace, cx| {
        let layout = workspace.editor().read(cx).layout.as_ref().unwrap();
        layout.breakpoint_bounds(line).unwrap()
    });
    let position = bounds.center();
    cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
}

#[gpui::test]
fn the_menu_and_the_command_change_the_condition(cx: &mut TestAppContext) {
    let config = temporary();
    let (root, paths) = project(&[("a.rs", "uno\ndue\ntre\n")]);
    let path = &paths[0];
    let (workspace, cx) = open(Some(root.path()), all_plugins(), &config, cx);
    show(&workspace, path, cx);

    // Dove non c'è: Esc e un testo vuoto non mettono nulla.
    for keys in ["escape", "enter"] {
        right_click_dot(&workspace, 1, cx);
        click("item-breakpoint-condition", cx);
        cx.simulate_keystrokes(keys);
        assert!(lines(&workspace, path, cx).is_empty(), "{keys}");
    }
    right_click_dot(&workspace, 1, cx);
    click("item-breakpoint-condition", cx);
    cx.simulate_input("a.b == 3");
    cx.simulate_keystrokes("enter");
    let expected = [(1, Some("a.b == 3".to_owned()))];
    assert_eq!(conditions(&workspace, path, cx), expected);
    let (error, background) = cx.update(|_, cx| {
        let colors = theme::colors(cx);
        (colors.error, colors.background)
    });
    let marks = painted(background, cx);
    assert!(painted(error, cx) > 0);

    // Riscrivendola si sostituisce tutta, anche dopo un punto.
    workspace.update_in(cx, |workspace, window, cx| {
        let editor = workspace.editor().clone();
        editor.update(cx, |editor, cx| editor.select(5..5, window, cx));
    });
    press("run.breakpoint-condition", cx);
    cx.simulate_input("n > 1");
    cx.simulate_keystrokes("enter");
    let expected = [(1, Some("n > 1".to_owned()))];
    assert_eq!(conditions(&workspace, path, cx), expected);
    right_click_dot(&workspace, 1, cx);
    click("item-breakpoint-enabled", cx);
    assert_eq!(lines(&workspace, path, cx), [(1, false)]);
    assert_eq!(conditions(&workspace, path, cx), expected);
    assert!(painted(error, cx) > 0, "restano le lineette");
    right_click_dot(&workspace, 1, cx);
    click("item-breakpoint-enabled", cx);

    // Segue il testo e resta dopo un riavvio, poi si toglie.
    press("edit.undo", cx);
    cx.simulate_keystrokes("up home enter");
    let expected = [(2, Some("n > 1".to_owned()))];
    assert_eq!(conditions(&workspace, path, cx), expected);
    press("file.save-all", cx);
    let saved = fs::read_to_string(config.path().join("breakpoints.json")).unwrap();
    assert!(saved.contains("n > 1"), "{saved}");
    press("run.breakpoint-condition", cx);
    cx.simulate_keystrokes("escape");
    right_click_dot(&workspace, 2, cx);
    click("item-breakpoint-condition", cx);
    cx.simulate_keystrokes("backspace enter");
    assert_eq!(conditions(&workspace, path, cx), [(2, None)]);
    assert!(painted(background, cx) < marks);
    let saved = fs::read_to_string(config.path().join("breakpoints.json")).unwrap();
    assert!(!saved.contains("condition"), "come prima delle condizioni");
    right_click_dot(&workspace, 2, cx);
    click("item-breakpoint-toggle", cx);
    assert!(lines(&workspace, path, cx).is_empty());
}

#[gpui::test]
fn old_and_handwritten_files_are_read(cx: &mut TestAppContext) {
    let config = temporary();
    let (root, paths) = project(&[("a.rs", "uno\ndue\ntre\n")]);
    let found = serde_json::json!([
        {"line": 0, "enabled": true},
        {"line": 1, "enabled": true, "condition": "  "},
        {"line": 2, "enabled": false, "condition": " n >\n1"},
    ]);
    let files = serde_json::json!({ root.path().to_str().unwrap(): {
        paths[0].to_str().unwrap(): found,
    }});
    let saved = config.path().join("breakpoints.json");
    fs::write(&saved, files.to_string()).unwrap();
    let (workspace, cx) = open(Some(root.path()), all_plugins(), &config, cx);
    let expected = [(0, None), (1, None), (2, Some("n > 1".to_owned()))];
    assert_eq!(conditions(&workspace, &paths[0], cx), expected);
}

#[gpui::test]
fn undoing_a_deletion_brings_the_breakpoint_back(cx: &mut TestAppContext) {
    let config = temporary();
    let (root, paths) = project(&[("a.rs", "uno\ndue\ntre\n")]);
    let path = &paths[0];
    let (workspace, cx) = open(Some(root.path()), all_plugins(), &config, cx);
    show(&workspace, path, cx);
    workspace.update(cx, |workspace, cx| {
        (workspace.breakpoints).update(cx, |found, cx| {
            found.set_condition(path, 1, "n > 1", cx);
            found.toggle_enabled(path, 1, cx);
        })
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("down");
    press("edit.delete-line", cx);
    assert!(lines(&workspace, path, cx).is_empty());
    cx.simulate_keystrokes("up enter");
    press("edit.undo", cx);
    press("edit.undo", cx);
    assert_eq!(text(&workspace, cx), "uno\ndue\ntre\n");
    assert_eq!(lines(&workspace, path, cx), [(1, false)]);
    let expected = [(1, Some("n > 1".to_owned()))];
    assert_eq!(conditions(&workspace, path, cx), expected);
    assert_eq!(drawn(&workspace, cx), [1]);
    press("edit.redo", cx);
    assert!(lines(&workspace, path, cx).is_empty());
    press("edit.undo", cx);
    assert_eq!(lines(&workspace, path, cx), [(1, false)]);
    // Tolto a mano, non torna più.
    click_dot(&workspace, 1, Modifiers::default(), cx);
    press("edit.redo", cx);
    press("edit.undo", cx);
    assert!(lines(&workspace, path, cx).is_empty());
}

#[gpui::test]
fn discarded_changes_do_not_move_breakpoints(cx: &mut TestAppContext) {
    let config = temporary();
    fs::write(
        config.path().join("settings.json"),
        r#"{"autosave": false}"#,
    )
    .unwrap();
    let (root, paths) = project(&[("a.rs", "uno\ndue\ntre\nquattro\n")]);
    let path = &paths[0];
    let (workspace, cx) = open(Some(root.path()), all_plugins(), &config, cx);
    show(&workspace, path, cx);
    for line in [1, 3] {
        click_dot(&workspace, line, Modifiers::default(), cx);
    }
    cx.simulate_keystrokes("enter enter down");
    press("edit.delete-line", cx);
    assert_eq!(lines(&workspace, path, cx), [(4, true)]);
    // Uno messo adesso, che salva subito le righe del testo modificato.
    click_dot(&workspace, 3, Modifiers::default(), cx);
    press("file.close", cx);
    cx.simulate_prompt_answer("Annulla");
    cx.run_until_parked();
    assert_eq!(lines(&workspace, path, cx), [(3, true), (4, true)]);
    press("file.close", cx);
    cx.simulate_prompt_answer("Non salvare");
    cx.run_until_parked();
    let expected = [(1, true), (2, true), (3, true)];
    assert_eq!(lines(&workspace, path, cx), expected);
    let text = fs::read_to_string(path).unwrap();
    assert_eq!(text, "uno\ndue\ntre\nquattro\n");
    drop(workspace);
    let (workspace, cx) = open(Some(root.path()), all_plugins(), &config, cx);
    assert_eq!(lines(&workspace, path, cx), expected);
}
