//! Formattazione con un finto Prettier, che non dipende da ciò che è installato.

use std::{fs, path::Path, process::Command, time::Duration};

use developme_core::EditKind;
use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::{
    commands::Format,
    formatter::{self, Failure, Request},
    sdk::Sdks,
    settings::Settings,
    tests::{all_plugins, open, press, temporary, text, wait_until},
    workspace::Workspace,
};

/// Mette uno script al posto di Prettier. Lo scrive un altro processo: un file ancora aperto
/// in scrittura non si può eseguire, e un test in parallelo potrebbe averne ereditato uno.
fn fake(root: &Path, script: &str) {
    let folder = root.join("node_modules/.bin");
    fs::create_dir_all(&folder).unwrap();
    let write = r#"printf '#!/bin/sh\n%s\n' "$1" > nuovo && chmod +x nuovo && mv nuovo prettier"#;
    let status = Command::new("sh")
        .args(["-c", write, "sh", script])
        .current_dir(folder)
        .status();
    assert!(status.unwrap().success());
}

fn wait_message(workspace: &Entity<Workspace>, wanted: &str, cx: &mut VisualTestContext) {
    wait_until(cx, |cx| {
        let shown = workspace.read_with(cx, |workspace, _| workspace.message_text());
        shown.is_some_and(|shown| shown.contains(wanted))
    });
}

/// I test usano un Prettier che sta nel progetto: si esegue solo se ci si fida.
fn trust(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    let root = workspace.read_with(cx, |workspace, cx| workspace.project(cx).unwrap());
    cx.update(|_, cx| cx.global::<Settings>().trust(&root, true).unwrap());
}

fn open_file(workspace: &Entity<Workspace>, path: &Path, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(path, false, window, cx)
    });
}

#[gpui::test]
fn formatting_is_one_undo_step_and_never_touches_the_file(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, project) = (temporary(), temporary());
    let root = project.path();
    let path = root.join("a.ts");
    fs::write(&path, "uno\r\ndue\r\ntre\r\n").unwrap();
    // Rientra le righe con una `u` e scrive CRLF, come può chiedere la configurazione.
    fake(
        root,
        r#"echo "$@" > argomenti; awk '{ if (/u/) $0 = "  " $0; printf "%s\r\n", $0 }'"#,
    );
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    trust(&workspace, cx);
    open_file(&workspace, &path, cx);
    cx.simulate_keystrokes("down down");
    cx.simulate_input("x");
    press("edit.format", cx);
    wait_message(&workspace, "Formattato", cx);
    assert_eq!(text(&workspace, cx), "  uno\n  due\nxtre\n");
    let arguments = || fs::read_to_string(root.join("argomenti")).unwrap();
    assert_eq!(
        arguments().trim(),
        format!("--stdin-filepath {}", path.display())
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "uno\r\ndue\r\ntre\r\n");
    // Il cursore è rimasto dopo la x.
    cx.simulate_input("y");
    assert_eq!(text(&workspace, cx), "  uno\n  due\nxytre\n");
    press("edit.undo", cx);
    press("edit.undo", cx);
    assert_eq!(text(&workspace, cx), "uno\ndue\nxtre\n");
    // Con l'impostazione spenta salvare non formatta, e il fine riga resta CRLF.
    press("file.save-all", cx);
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&path).unwrap(), "uno\r\ndue\r\nxtre\r\n");

    cx.simulate_keystrokes("shift-home");
    press("edit.format", cx);
    wait_until(cx, |_| {
        arguments().contains("--range-start=8 --range-end=9")
    });
}

#[gpui::test]
fn failures_change_nothing_and_say_why(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, project) = (temporary(), temporary());
    let root = project.path();
    for name in ["a.css", "a.py", "a.xyz"] {
        fs::write(root.join(name), "testo\n").unwrap();
    }
    fake(
        root,
        "echo '[error] riga 3: manca }' >&2; echo rotto; exit 2",
    );
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    trust(&workspace, cx);
    // Nessun formattatore di sistema.
    workspace.update(cx, |workspace, _| workspace.formatters.clear());
    open_file(&workspace, &root.join("a.css"), cx);
    press("edit.format", cx);
    wait_message(&workspace, "prettier: [error] riga 3: manca }", cx);

    fake(root, "cat > /dev/null");
    press("edit.format", cx);
    wait_message(&workspace, "testo vuoto", cx);

    // I fogli di stile non si formattano a pezzi: non lo fa di nascosto per intero.
    cx.simulate_keystrokes("shift-end");
    press("edit.format", cx);
    wait_message(&workspace, "solo la selezione", cx);
    assert_eq!(text(&workspace, cx), "testo\n");

    open_file(&workspace, &root.join("a.py"), cx);
    press("edit.format", cx);
    wait_message(&workspace, "serve ruff o black", cx);
    open_file(&workspace, &root.join("a.xyz"), cx);
    press("edit.format", cx);
    wait_message(&workspace, "non c'è un formattatore", cx);
}

#[gpui::test]
fn a_document_changed_meanwhile_is_left_alone(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, project) = (temporary(), temporary());
    let path = project.path().join("a.ts");
    fs::write(&path, "a").unwrap();
    fake(project.path(), "echo formattato");
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    trust(&workspace, cx);
    open_file(&workspace, &path, cx);
    // Il risultato arriva solo dopo questo passo, quando il testo è già un altro.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.format(&Format, window, cx);
        workspace.editor().clone().update(cx, |editor, cx| {
            editor.document.insert("b", EditKind::Typing);
            editor.changed(window, cx);
        });
    });
    wait_message(&workspace, "cambiato nel frattempo", cx);
    assert_eq!(text(&workspace, cx), "ba");
}

#[gpui::test]
fn formatting_on_save_never_stops_the_save(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, project) = (temporary(), temporary());
    let root = project.path();
    let path = root.join("a.ts");
    fs::write(&path, "a\n").unwrap();
    fake(root, "sed 's/^/# /'");
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    trust(&workspace, cx);
    cx.update(|_, cx| {
        let settings = cx.global_mut::<Settings>();
        assert!(!settings.preferences().format_on_save);
        settings
            .change(|preferences| preferences.format_on_save = true)
            .unwrap();
    });
    open_file(&workspace, &path, cx);
    let read = || fs::read_to_string(&path).unwrap();
    cx.simulate_input("x");
    // Il salvataggio automatico non formatta.
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert_eq!(read(), "xa\n");
    cx.simulate_input("y");
    press("file.save-all", cx);
    wait_until(cx, |_| read() == "# xya\n");
    fake(root, "exit 1");
    cx.simulate_input("z");
    press("file.save-all", cx);
    wait_message(&workspace, "Salvato senza formattare: prettier", cx);
    assert!(read().contains('z'));

    // Dopo il salvataggio automatico ctrl+S formatta comunque, e due volte di fila non
    // è un errore.
    fake(root, "sed 's/z/Z/'");
    cx.simulate_input("w");
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert!(read().contains("zw"));
    press("file.save-all", cx);
    press("file.save-all", cx);
    wait_until(cx, |_| read().contains("Zw"));
    wait_message(&workspace, "Salvato", cx);
    let message = workspace.read_with(cx, |workspace, _| workspace.message_text());
    assert_eq!(message.unwrap(), "Salvato");
}

#[gpui::test]
fn the_view_stays_on_the_same_lines(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, project) = (temporary(), temporary());
    let path = project.path().join("a.ts");
    fs::write(&path, "a\n".repeat(500)).unwrap();
    // Dieci righe in più in cima.
    fake(project.path(), "seq 10; cat");
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    trust(&workspace, cx);
    open_file(&workspace, &path, cx);
    cx.run_until_parked();
    workspace.update(cx, |workspace, cx| {
        workspace.editor().update(cx, |editor, cx| {
            editor.scroll_top = 200.;
            cx.notify();
        })
    });
    cx.run_until_parked();
    press("edit.format", cx);
    wait_message(&workspace, "Formattato", cx);
    cx.run_until_parked();
    let top = workspace.read_with(cx, |workspace, cx| workspace.editor().read(cx).scroll_top);
    assert_eq!(top, 210.);

    // Tutto selezionato vale come tutto il file.
    press("edit.select-all", cx);
    press("edit.format", cx);
    wait_until(cx, |cx| text(&workspace, cx).lines().count() == 520);
}

#[gpui::test]
fn the_formatter_of_the_project_waits_for_trust(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, project) = (temporary(), temporary());
    let root = project.path();
    let path = root.join("a.css");
    fs::write(&path, "a\n").unwrap();
    fake(root, "echo formattato");
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    workspace.update(cx, |workspace, _| workspace.formatters.clear());
    open_file(&workspace, &path, cx);
    press("edit.format", cx);
    wait_message(&workspace, "prettier c'è solo nel progetto", cx);
    let shown = workspace.read_with(cx, |workspace, _| workspace.message_text().unwrap());
    assert!(
        shown.contains("Attiva o disattiva l'analisi del codice"),
        "{shown}"
    );
    assert_eq!(text(&workspace, cx), "a\n");
    // Chi non ha ancora scelto riceve la domanda, una volta sola.
    cx.run_until_parked();
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Non per questo progetto");
    cx.run_until_parked();
    press("edit.format", cx);
    cx.run_until_parked();
    assert!(!cx.has_pending_prompt());
    assert_eq!(text(&workspace, cx), "a\n");

    // Salvare formattando non lo esegue, ma salva e dice perché.
    cx.update(|_, cx| {
        let settings = cx.global_mut::<Settings>();
        (settings.change(|preferences| preferences.format_on_save = true)).unwrap();
    });
    cx.simulate_input("x");
    press("file.save-all", cx);
    wait_message(
        &workspace,
        "Salvato senza formattare: prettier c'è solo",
        cx,
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "xa\n");

    trust(&workspace, cx);
    press("edit.format", cx);
    wait_message(&workspace, "Formattato", cx);
    assert_eq!(text(&workspace, cx), "formattato\n");
}

fn request(root: &Path, text: &str) -> Request {
    Request {
        path: root.join("a.css"),
        root: root.to_owned(),
        text: text.into(),
        selection: None,
        sdks: Sdks::system(),
        trusted: true,
        folders: Vec::new(),
        time_limit: Duration::from_secs(1),
    }
}

#[test]
fn slow_formatters_are_stopped() {
    let project = temporary();
    fake(project.path(), "sleep 60");
    let error = "prettier non ha finito in 1 secondi";
    assert_eq!(
        formatter::format(&request(project.path(), "a")),
        Err(Failure::Failed(error.into()))
    );
}

#[test]
fn prettier_starts_from_its_ignore_file_and_the_nearest_version_wins() {
    let project = temporary();
    let root = project.path();
    let inside = root.join("frontend");
    fs::create_dir_all(inside.join("src")).unwrap();
    fs::write(inside.join(".prettierignore"), "").unwrap();
    fake(root, "echo radice");
    fake(&inside, "pwd");
    let mut request = Request {
        path: inside.join("src/a.css"),
        time_limit: Duration::from_secs(20),
        ..request(root, "a")
    };
    let folder = formatter::format(&request).unwrap();
    assert!(folder.trim().ends_with("frontend"), "{folder}");
    // Il testo vuoto non ha nulla da formattare.
    request.text = "\n".into();
    assert_eq!(formatter::format(&request).as_deref(), Ok("\n"));
    // Con fine riga misti una parte sola cambierebbe anche le altre righe.
    request.text = "a\r\nb\nc".into();
    request.selection = Some(0..1);
    assert!(matches!(
        formatter::format(&request),
        Err(Failure::Failed(error)) if error.contains("solo la selezione")
    ));
}
