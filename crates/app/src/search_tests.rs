//! Cerca e sostituisci, dalla tastiera ai file.

use std::{fs, path::Path};

use gpui::{
    Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext,
};

use crate::{
    commands,
    settings::Settings,
    tests::{all_plugins, click, open, press, temporary, text},
    workspace::Workspace,
};

fn label(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> String {
    workspace.read_with(cx, |workspace, cx| workspace.find_label(cx))
}

fn selected(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> (usize, String) {
    workspace.read_with(cx, |workspace, cx| {
        let document = &workspace.editor().read(cx).document;
        (document.selection().range().start, document.selected_text())
    })
}

fn message(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> String {
    workspace.read_with(cx, |workspace, _| {
        workspace.message_text().unwrap_or_default()
    })
}

/// Le righe e lo stato del pannello, a ricerca finita.
fn results(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> (Vec<String>, String) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, cx| {
        let search = workspace.search.read(cx);
        let status = search.error.clone().unwrap_or_else(|| search.status(cx));
        // Su Windows i percorsi si vedono con `\`.
        let lines = search.lines().into_iter();
        (lines.map(|line| line.replace('\\', "/")).collect(), status)
    })
}

/// La finestra di ricerca, che deve essere aperta.
fn search_window(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> VisualTestContext {
    cx.run_until_parked();
    let handle = workspace.read_with(cx, |workspace, _| workspace.search_window);
    let handle = handle.expect("finestra di ricerca chiusa");
    assert!(cx.windows().contains(&handle));
    VisualTestContext::from_window(handle, cx)
}

fn double_click(selector: &'static str, cx: &mut VisualTestContext) {
    click(selector, cx);
    let position = cx.debug_bounds(selector).unwrap().center();
    let (button, modifiers) = (MouseButton::Left, Modifiers::default());
    cx.simulate_event(MouseDownEvent {
        button,
        position,
        modifiers,
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(MouseUpEvent {
        button,
        position,
        modifiers,
        click_count: 2,
    });
}

fn previewed(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Option<(String, String)> {
    workspace.read_with(cx, |workspace, cx| {
        let (path, selected) = workspace.search.read(cx).previewed(cx)?;
        let name = path.file_name()?.to_string_lossy().into_owned();
        Some((name, selected))
    })
}

fn open_file(workspace: &Entity<Workspace>, path: &Path, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(path, false, window, cx)
    });
    cx.run_until_parked();
}

fn type_text(content: &str, cx: &mut VisualTestContext) {
    cx.simulate_input(content);
    cx.run_until_parked();
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (name, content) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

#[gpui::test]
fn finding_in_the_file_follows_typing_and_edits(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let path = project.path().join("a.txt");
    fs::write(&path, "gatto\nGatti\ngatto\nperché").unwrap();
    let (workspace, cx) = open(Some(&path), all_plugins(), &config, cx);
    cx.simulate_keystrokes("down");
    press("edit.find", cx);
    type_text("gatt", cx);
    // Dal cursore, che era sulla seconda riga.
    assert_eq!(selected(&workspace, cx), (6, "Gatt".into()));
    assert_eq!(label(&workspace, cx), "2 di 3");
    type_text("o", cx);
    assert_eq!(selected(&workspace, cx), (12, "gatto".into()));
    cx.simulate_keystrokes("enter");
    assert_eq!(label(&workspace, cx), "1 di 2");
    cx.simulate_keystrokes("shift-enter");
    assert_eq!(label(&workspace, cx), "2 di 2");
    press("edit.find-next", cx);
    assert_eq!(selected(&workspace, cx).0, 0);

    // Un testo che non c'è riporta il cursore dov'era.
    type_text("zzz", cx);
    assert_eq!(label(&workspace, cx), "Nessun risultato");
    assert_eq!(selected(&workspace, cx), (0, String::new()));

    // Le opzioni si combinano; regex e approssimata no.
    cx.simulate_keystrokes("backspace backspace backspace backspace");
    click("find-case", cx);
    cx.run_until_parked();
    assert_eq!(label(&workspace, cx), "1 di 2");
    click("find-word", cx);
    cx.run_until_parked();
    assert_eq!(label(&workspace, cx), "Nessun risultato");
    click("find-word", cx);
    click("find-case", cx);
    click("find-regex", cx);
    click("find-fuzzy", cx);
    type_text("(", cx);
    assert!(label(&workspace, cx).contains("non chiusa"));
    type_text("o|i)", cx);
    assert_eq!(label(&workspace, cx), "1 di 3");
    click("find-regex", cx);
    click("find-fuzzy", cx);
    press("edit.select-all", cx);
    type_text("pecrhe", cx);
    assert_eq!(selected(&workspace, cx).1, "perché");

    // Esc torna all'editor; F3 riprende la ricerca e le modifiche aggiornano il conto.
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds("find-bar").is_none());
    let shown = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            workspace.editor().read(cx).matches.len()
        })
    };
    assert_eq!(shown(cx), 0);
    press("edit.find-next", cx);
    cx.run_until_parked();
    assert_eq!(shown(cx), 1);
    cx.simulate_keystrokes("right");
    type_text(" perche", cx);
    assert_eq!(label(&workspace, cx), "2 risultati");
    assert!(text(&workspace, cx).ends_with("perché perche"));
    // Esc nell'editor chiude la barra; cambiando scheda le occorrenze sono di quella.
    press("file.new", cx);
    cx.run_until_parked();
    assert_eq!(label(&workspace, cx), "Nessun risultato");
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds("find-bar").is_none());
}

#[gpui::test]
fn finding_starts_from_a_selection_on_one_line(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    type_text("a.b a.b axb", cx);
    cx.simulate_keystrokes("home shift-right shift-right shift-right");
    press("edit.find", cx);
    cx.run_until_parked();
    assert_eq!(label(&workspace, cx), "1 di 2");
    // Scrivendo si sostituisce il testo proposto.
    type_text("x", cx);
    assert_eq!(selected(&workspace, cx).1, "x");
    // Con le regex accese la selezione resta letterale.
    click("find-regex", cx);
    cx.simulate_keystrokes("escape home shift-right shift-right shift-right");
    press("edit.find", cx);
    cx.run_until_parked();
    assert_eq!(label(&workspace, cx), "1 di 2");
}

#[gpui::test]
fn replacing_in_the_file(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    type_text("a1 a2 a3", cx);
    cx.simulate_keystrokes("home");
    press("edit.replace", cx);
    click("find-regex", cx);
    type_text(r"a(\d)", cx);
    cx.simulate_keystrokes("tab");
    type_text("aa$1$$", cx);
    // Invio nel secondo campo sostituisce e va avanti, senza ritrovare ciò che ha scritto.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(text(&workspace, cx), "aa1$ a2 a3");
    assert_eq!(selected(&workspace, cx).1, "a2");
    click("replace-all", cx);
    cx.run_until_parked();
    assert_eq!(text(&workspace, cx), "aaa1$$ aa2$ aa3$");
    assert_eq!(message(&workspace, cx), "3 occorrenze sostituite");
    cx.simulate_keystrokes("escape");
    press("edit.undo", cx);
    assert_eq!(text(&workspace, cx), "aa1$ a2 a3");
    press("edit.undo", cx);
    assert_eq!(text(&workspace, cx), "a1 a2 a3");

    // Un gruppo che non esiste non cambia nulla. Senza regex `$` è un carattere.
    press("edit.replace", cx);
    cx.simulate_keystrokes("tab");
    press("edit.select-all", cx);
    type_text("$7", cx);
    click("replace-all", cx);
    cx.run_until_parked();
    assert!(label(&workspace, cx).contains("$7 non esiste"));
    assert_eq!(text(&workspace, cx), "a1 a2 a3");
    click("find-regex", cx);
    cx.simulate_keystrokes("tab");
    press("edit.select-all", cx);
    type_text("a", cx);
    click("replace-all", cx);
    cx.run_until_parked();
    assert_eq!(text(&workspace, cx), "$71 $72 $73");
}

#[gpui::test]
fn fuzzy_replacement_shows_what_would_change(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    type_text("casa cassa rosa casa", cx);
    cx.simulate_keystrokes("home");
    press("edit.replace", cx);
    click("find-fuzzy", cx);
    type_text("casa", cx);
    cx.simulate_keystrokes("tab");
    type_text("x", cx);
    click("replace-all", cx);
    cx.run_until_parked();
    let (title, detail) = cx.pending_prompt().unwrap();
    assert!(title.contains("3 occorrenze"));
    assert!(detail.contains("«casa»\n«cassa»") && !detail.contains("rosa"));
    cx.simulate_prompt_answer("Annulla");
    cx.run_until_parked();
    assert_eq!(text(&workspace, cx), "casa cassa rosa casa");
    click("replace-all", cx);
    cx.run_until_parked();
    cx.simulate_prompt_answer("Sostituisci");
    cx.run_until_parked();
    assert_eq!(text(&workspace, cx), "x x rosa x");
}

#[gpui::test]
fn searching_the_project(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let root = project.path();
    write(
        root,
        &[
            (".gitignore", "/target\n"),
            ("target/a.txt", "ago"),
            ("b.txt", "uno\r\n\tdue ago\r\nAGO ago"),
            ("src/c.txt", "ago su disco"),
            ("binario", "ago\0"),
            ("enorme.txt", &"ago ".repeat(600_000)),
        ],
    );
    fs::write(root.join("latin1.txt"), b"ago \xe8").unwrap();
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    // Conta ciò che si vede nell'editor, anche se non è salvato.
    cx.update(|_, cx| {
        let settings = cx.global_mut::<Settings>();
        settings
            .change(|preferences| preferences.autosave = false)
            .unwrap();
    });
    open_file(&workspace, &root.join("src/c.txt"), cx);
    type_text("l'ago ", cx);

    press("search.project", cx);
    let main = cx;
    let cx = &mut search_window(&workspace, main);
    type_text("ago", cx);
    let (lines, status) = results(&workspace, cx);
    assert_eq!(
        lines,
        [
            "b.txt 3",
            "2: due ago",
            "3: AGO ago",
            "3: AGO ago",
            "src/c.txt 2",
            "1: l'ago ago su disco",
            "1: l'ago ago su disco",
        ]
    );
    assert_eq!(status, "5 risultati in 2 file · 1 file oltre 2 MB saltati");

    // Il primo risultato è già in anteprima; un clic ne mostra un altro senza aprirlo.
    assert_eq!(
        previewed(&workspace, cx),
        Some(("b.txt".into(), "ago".into()))
    );
    click("found-5", cx);
    cx.run_until_parked();
    assert_eq!(
        previewed(&workspace, cx),
        Some(("c.txt".into(), "ago".into()))
    );
    assert!(cx.debug_bounds("search-preview").is_some());
    assert_eq!(text(&workspace, cx), "l'ago ago su disco");

    // Il doppio clic apre il file e chiude la finestra.
    double_click("found-3", cx);
    let cx = main;
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    // Il file CRLF nell'editor ha solo `\n`: le posizioni sono quelle.
    assert_eq!(text(&workspace, cx), "uno\n\tdue ago\nAGO ago");
    assert_eq!(selected(&workspace, cx), (17, "ago".into()));

    // La selezione diventa la ricerca, e quella vecchia non lascia risultati.
    press("search.project", cx);
    let main = cx;
    let cx = &mut search_window(&workspace, main);
    // Le scorciatoie valgono anche lì, senza aprirne un'altra.
    press("search.replace", cx);
    press("search.project", cx);
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    click("search-case", cx);
    click("search-word", cx);
    assert_eq!(results(&workspace, cx).0.len(), 6);
    click("search-regex", cx);
    type_text("(", cx);
    let (lines, status) = results(&workspace, cx);
    assert!(
        lines.is_empty() && status.contains("non chiusa"),
        "{status}"
    );
    press("edit.select-all", cx);
    type_text("^a", cx);
    // Nessuna riga comincia con una `a` minuscola.
    assert_eq!(
        results(&workspace, cx).1,
        "Nessun risultato · 1 file oltre 2 MB saltati"
    );
    assert_eq!(previewed(&workspace, cx), None);
    click("search-word", cx);
    press("edit.select-all", cx);
    type_text("^l'a", cx);
    assert_eq!(results(&workspace, cx).0.len(), 2);
    // Con Invio, senza mouse.
    cx.simulate_keystrokes("enter");
    let cx = main;
    cx.run_until_parked();
    assert_eq!(selected(&workspace, cx), (0, "l'a".into()));

    // Esc torna all'editor.
    press("search.project", cx);
    results(&workspace, cx);
    search_window(&workspace, cx).simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    type_text("!", cx);
    assert_eq!(text(&workspace, cx), "!go ago su disco");
}

#[gpui::test]
fn the_search_window_closes_with_the_editor(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    press("search.project", cx);
    search_window(&workspace, cx);
    drop(workspace);
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
    assert!(cx.windows().is_empty());
}

#[gpui::test]
fn enter_never_opens_a_result_of_the_previous_text(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    write(project.path(), &[("a.txt", "uno due")]);
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    press("search.project", cx);
    let cx = &mut search_window(&workspace, cx);
    type_text("uno", cx);
    results(&workspace, cx);
    press("edit.select-all", cx);
    type_text("due", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    assert_eq!(results(&workspace, cx).0, ["a.txt 1", "1: uno due"]);
}

#[gpui::test]
fn too_many_results_are_declared(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    write(
        project.path(),
        &[
            ("a.txt", &"x\n".repeat(3_000)),
            ("b.txt", &"x\n".repeat(3_000)),
        ],
    );
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    press("search.replace", cx);
    let cx = &mut search_window(&workspace, cx);
    type_text("x", cx);
    let (lines, status) = results(&workspace, cx);
    assert_eq!(lines.len(), 5_002);
    assert!(
        status.contains("primi 5000") && status.contains("altri"),
        "{status}"
    );

    // "Tutto" vuol dire anche ciò che non si vede.
    cx.simulate_keystrokes("tab");
    type_text("y", cx);
    click("search-replace-all", cx);
    cx.run_until_parked();
    let (title, detail) = cx.pending_prompt().unwrap();
    assert!(title.contains("6000 occorrenze in 2 file"), "{title}");
    assert!(detail.contains("sostituiti tutti"));
    cx.simulate_prompt_answer("Sostituisci");
    cx.run_until_parked();
    for name in ["a.txt", "b.txt"] {
        let read = fs::read_to_string(project.path().join(name)).unwrap();
        assert_eq!(read, "y\n".repeat(3_000));
    }
}

#[gpui::test]
fn replacing_in_the_project(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let root = &fs::canonicalize(project.path()).unwrap();
    write(
        root,
        &[
            ("a.txt", "v1\r\nv2\r\n"),
            ("aperto.txt", "v3"),
            ("cambia.txt", "v4"),
            ("singolo.txt", "v5 v6"),
        ],
    );
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    cx.update(|_, cx| {
        let settings = cx.global_mut::<Settings>();
        settings
            .change(|preferences| preferences.autosave = false)
            .unwrap();
    });
    open_file(&workspace, &root.join("aperto.txt"), cx);
    type_text("bozza ", cx);
    press("search.replace", cx);
    let main = cx;
    let cx = &mut search_window(&workspace, main);
    click("search-regex", cx);
    type_text(r"v(\d)", cx);
    cx.simulate_keystrokes("tab");
    type_text("w$1", cx);
    let lines = results(&workspace, cx).0;
    assert_eq!(lines[7], "singolo.txt 2");

    // Una sola. Le frecce portano in vista le ultime righe.
    cx.simulate_keystrokes("down down down down down down");
    cx.run_until_parked();
    click("replace-row-8", cx);
    cx.run_until_parked();
    let read = |name: &str| fs::read_to_string(root.join(name)).unwrap();
    assert_eq!(read("singolo.txt"), "w5 v6");

    // Un file cambiato dopo la ricerca: la posizione vecchia non si usa.
    results(&workspace, cx);
    cx.simulate_keystrokes("down down down down");
    cx.run_until_parked();
    fs::write(root.join("cambia.txt"), "prima v4").unwrap();
    click("replace-row-6", cx);
    cx.run_until_parked();
    assert_eq!(read("cambia.txt"), "prima v4");
    assert!(message(&workspace, cx).contains("cambia.txt: è cambiato"));

    // Tutto: se un file cambia mentre si decide, si salta e gli altri vanno avanti.
    click("search-replace-all", cx);
    cx.run_until_parked();
    assert!(
        cx.pending_prompt()
            .unwrap()
            .0
            .contains("5 occorrenze in 4 file")
    );
    fs::write(root.join("cambia.txt"), "altro v4").unwrap();
    cx.simulate_prompt_answer("Sostituisci");
    cx.run_until_parked();
    assert_eq!(read("a.txt"), "w1\r\nw2\r\n");
    assert_eq!(read("cambia.txt"), "altro v4");
    assert_eq!(read("singolo.txt"), "w5 w6");
    let shown = message(&workspace, cx);
    assert!(
        shown.contains("4 occorrenze sostituite in 3 file"),
        "{shown}"
    );
    assert!(shown.contains("cambia.txt: è cambiato"), "{shown}");

    // Il file aperto cambia solo nell'editor, e si annulla in un passo.
    assert_eq!(read("aperto.txt"), "v3");
    assert_eq!(text(&workspace, cx), "bozza w3");
    cx.simulate_keystrokes("escape");
    let cx = main;
    cx.run_until_parked();
    press("edit.undo", cx);
    assert_eq!(text(&workspace, cx), "bozza v3");

    // Le versioni di prima stanno nella cronologia locale.
    workspace.read_with(cx, |workspace, _| {
        for (name, before) in [("a.txt", "v1\nv2\n"), ("singolo.txt", "w5 v6")] {
            let path = root.join(name);
            let last = workspace.history.versions(&path).remove(0);
            assert_eq!(last.label, crate::project_search::LABEL);
            assert_eq!(workspace.history.read(&path, last.id).unwrap(), before);
        }
    });
}

#[gpui::test]
fn replacing_warns_when_history_is_off_and_lists_similar_words(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let root = project.path();
    write(root, &[("a.txt", "colore"), ("b.txt", "calore")]);
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    cx.update(|_, cx| {
        let settings = cx.global_mut::<Settings>();
        settings
            .change(|preferences| preferences.local_history = false)
            .unwrap();
        commands::apply(cx);
    });
    press("search.replace", cx);
    let cx = &mut search_window(&workspace, cx);
    click("search-fuzzy", cx);
    type_text("colore", cx);
    results(&workspace, cx);
    click("search-replace-all", cx);
    cx.run_until_parked();
    let (_, detail) = cx.pending_prompt().unwrap();
    assert!(detail.contains("«calore»\n«colore»"), "{detail}");
    assert!(detail.contains("cronologia locale è spenta"), "{detail}");
    cx.simulate_prompt_answer("Annulla");
    cx.run_until_parked();
    // Anche un solo file, se la ricerca è approssimata, chiede conferma. Il testo vuoto
    // cancella.
    click("replace-row-2", cx);
    cx.run_until_parked();
    assert!(cx.pending_prompt().unwrap().1.contains("«calore»"));
    cx.simulate_prompt_answer("Sostituisci");
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(root.join("b.txt")).unwrap(), "");
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "colore");
}
