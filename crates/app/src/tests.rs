use std::{cell::RefCell, fs, path::Path, rc::Rc, time::Duration};

use developme_core::EditKind;
use developme_plugin_api::{
    API_VERSION, Action, Chat, ChatEntry, ChatKind, DockSide, DocumentSnapshot, Event, Manifest,
    MarkKind, Panel, PanelButton, PanelContent, PanelEvent, Plugin, Process, Response,
};
use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px, rgb};
use tempfile::TempDir;

use super::*;

/// I plugin inclusi, tutti attivi.
pub fn all_plugins() -> PluginHost {
    crate::plugins(&mut Settings::empty())
}

use crate::{commands::RunPluginCommand, icons, run, theme::Theme};

pub fn open<'a>(
    path: Option<&Path>,
    host: PluginHost,
    config: &TempDir,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        let settings = Settings::load(config.path().to_owned(), cx);
        cx.set_global(settings);
        commands::init(&host, cx);
    });
    let path = path.map(Path::to_owned);
    let (workspace, cx) = cx.add_window_view(|window, cx| Workspace::new(path, host, window, cx));
    // Quasi tutti i test cominciano dall'editor.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.leave_start(window, cx)
    });
    (workspace, cx)
}

pub fn temporary() -> TempDir {
    tempfile::tempdir().unwrap()
}

pub fn text(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> String {
    workspace.read_with(cx, |workspace, cx| {
        workspace.editor().read(cx).document.text()
    })
}

fn tabs(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> usize {
    workspace.read_with(cx, |workspace, _| workspace.tab_count())
}

/// Preme la scorciatoia attuale di un comando, qualunque sia il sistema.
pub fn press(id: &str, cx: &mut VisualTestContext) {
    let keys = keys(id, cx).unwrap();
    cx.simulate_keystrokes(&keys);
}

fn keys(id: &str, cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_, cx| {
        let command = commands::all(cx)
            .iter()
            .find(|command| command.id == id)
            .unwrap();
        commands::keys_of(command, cx)
    })
}

pub fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("manca {selector}"));
    cx.simulate_click(bounds.center(), Modifiers::default());
}

#[gpui::test]
fn typing_editing_and_undo(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    cx.simulate_input("  ciao mondo");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("x");
    assert_eq!(text(&workspace, cx), "  ciao mondo\n  x");
    cx.simulate_keystrokes("up end shift-home backspace");
    assert_eq!(text(&workspace, cx), "  \n  x");
    press("edit.undo", cx);
    assert_eq!(text(&workspace, cx), "  ciao mondo\n  x");
    press("edit.select-all", cx);
    press("edit.cut", cx);
    assert_eq!(text(&workspace, cx), "");
    press("edit.paste", cx);
    press("edit.paste", cx);
    assert_eq!(text(&workspace, cx), "  ciao mondo\n  x  ciao mondo\n  x");
}

#[gpui::test]
fn intellij_line_shortcuts(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    cx.simulate_input("a");
    press("edit.duplicate", cx);
    cx.simulate_input("b");
    assert_eq!(text(&workspace, cx), "a\nab");
    press("edit.move-up", cx);
    assert_eq!(text(&workspace, cx), "ab\na");
    press("edit.delete-line", cx);
    assert_eq!(text(&workspace, cx), "a");
}

#[gpui::test]
fn click_places_cursor(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    cx.simulate_input("abc");
    cx.simulate_keystrokes("enter enter");
    let target = workspace.read_with(cx, |workspace, cx| {
        let editor = workspace.editor().read(cx);
        editor
            .layout
            .as_ref()
            .unwrap()
            .position_of(1, &editor.document)
            .unwrap()
    });
    cx.simulate_click(target + point(px(1.), px(5.)), Modifiers::default());
    cx.simulate_input("-");
    assert_eq!(text(&workspace, cx), "a-bc\n\n");
}

#[gpui::test]
fn cursor_stays_visible_in_long_files(cx: &mut TestAppContext) {
    let (config, directory) = (temporary(), temporary());
    let path = directory.path().join("lungo.txt");
    fs::write(&path, "riga\n".repeat(100_000)).unwrap();
    let (workspace, cx) = open(Some(&path), all_plugins(), &config, cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-down"
    } else {
        "ctrl-end"
    });
    workspace.read_with(cx, |workspace, cx| {
        let editor = workspace.editor().read(cx);
        let layout = editor.layout.as_ref().unwrap();
        assert!(
            layout
                .position_of(editor.document.len(), &editor.document)
                .is_some()
        );
        assert!(layout.position_of(0, &editor.document).is_none());
    });
}

#[gpui::test]
fn save_asks_for_a_path_only_once(cx: &mut TestAppContext) {
    let (config, directory) = (temporary(), temporary());
    let path = directory.path().join("nuovo.txt");
    let (_, cx) = open(None, all_plugins(), &config, cx);
    cx.simulate_input("uno");
    assert_eq!(cx.window_title().unwrap(), "• Senza titolo — Fucina");
    press("file.save-all", cx);
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&path).unwrap(), "uno");
    assert_eq!(cx.window_title().unwrap(), "nuovo.txt — Fucina");
    cx.simulate_input("!");
    press("file.save-all", cx);
    assert_eq!(fs::read_to_string(&path).unwrap(), "uno!");
    assert_eq!(cx.window_title().unwrap(), "nuovo.txt — Fucina");
}

#[gpui::test]
fn closing_a_tab_never_drops_changes_silently(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    cx.simulate_input("importante");
    press("file.new", cx);
    assert_eq!(tabs(&workspace, cx), 2);
    press("view.previous-tab", cx);
    assert_eq!(text(&workspace, cx), "importante");
    press("file.close", cx);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Annulla");
    cx.run_until_parked();
    assert_eq!(tabs(&workspace, cx), 2);
    press("file.close", cx);
    cx.simulate_prompt_answer("Non salvare");
    cx.run_until_parked();
    assert_eq!(tabs(&workspace, cx), 1);
    assert_eq!(text(&workspace, cx), "");
}

#[gpui::test]
fn save_all_writes_every_open_file(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let paths = ["a.txt", "b.txt"].map(|name| project.path().join(name));
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    for path in &paths {
        fs::write(path, "x").unwrap();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_path(path, false, window, cx)
        });
        cx.simulate_input("!");
    }
    // Riaprire un file torna alla sua scheda.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(&paths[0], false, window, cx)
    });
    assert_eq!(tabs(&workspace, cx), 2);
    press("file.save-all", cx);
    for path in &paths {
        assert_eq!(fs::read_to_string(path).unwrap(), "!x");
    }
}

#[gpui::test]
fn saving_over_a_file_changed_by_others_asks_first(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let paths = ["a.txt", "b.txt"].map(|name| project.path().join(name));
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    for path in &paths {
        fs::write(path, "x").unwrap();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_path(path, false, window, cx)
        });
        cx.simulate_input("!");
    }
    // Intanto un altro programma li riscrive tutti e due.
    let read = |path: &std::path::PathBuf| fs::read_to_string(path).unwrap();
    for path in &paths {
        fs::write(path, "altro").unwrap();
    }
    let untouched = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        assert!(!cx.has_pending_prompt(), "una domanda sola");
        assert_eq!(paths.each_ref().map(read), ["altro", "altro"]);
        let modified = workspace.read_with(cx, |workspace, cx| {
            let mut editors = workspace.all_editors().into_iter();
            editors.all(|editor| editor.read(cx).document.is_modified())
        });
        assert!(modified);
    };

    // «Salva» non ha una scorciatoia.
    let save = |cx: &mut VisualTestContext| {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.save_by_hand(false, window, cx)
        })
    };
    save(cx);
    cx.run_until_parked();
    let (_, detail) = cx.pending_prompt().unwrap();
    assert!(
        detail.contains("b.txt") && !detail.contains("a.txt"),
        "{detail}"
    );
    assert!(detail.contains("cronologia locale"), "{detail}");
    cx.simulate_prompt_answer("Annulla");
    untouched(cx);

    // Salva tutto chiede una volta per tutti, e annullando non ne scrive nessuno.
    press("file.save-all", cx);
    cx.run_until_parked();
    let (_, detail) = cx.pending_prompt().unwrap();
    assert!(detail.contains("a.txt, b.txt"), "{detail}");
    cx.simulate_prompt_answer("Annulla");
    untouched(cx);

    // Anche salvando alla chiusura: annullare lascia aperta la scheda.
    press("file.close", cx);
    cx.simulate_prompt_answer("Salva");
    cx.run_until_parked();
    assert!(cx.pending_prompt().unwrap().1.contains("b.txt"));
    cx.simulate_prompt_answer("Annulla");
    untouched(cx);
    assert_eq!(tabs(&workspace, cx), 2);

    // Il salvataggio automatico continua a non sovrascrivere.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.save_quietly(window, cx)
    });
    untouched(cx);

    press("file.save-all", cx);
    cx.run_until_parked();
    cx.simulate_prompt_answer("Sovrascrivi");
    cx.run_until_parked();
    assert_eq!(paths.each_ref().map(read), ["!x", "!x"]);
    // Ciò che c'era sul disco si ritrova nella cronologia locale.
    workspace.read_with(cx, |workspace, _| {
        for path in &paths {
            let versions = workspace.history.versions(path);
            let kept = versions
                .iter()
                .find(|version| version.label == "Prima di sovrascrivere");
            let kept = kept.unwrap_or_else(|| panic!("{versions:?}"));
            assert_eq!(workspace.history.read(path, kept.id).unwrap(), "altro");
        }
    });
    // Ora il file è quello dell'editor: non c'è più niente da chiedere.
    cx.simulate_input("?");
    save(cx);
    assert_eq!(read(&paths[1]), "!?x");
    assert!(!cx.has_pending_prompt());
}

/// La domanda dice il vero su ciò che la cronologia locale conserva, e se poi non ci riesce non si
/// sovrascrive senza dirlo.
#[gpui::test]
fn overwriting_tells_what_the_history_keeps(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let paths = ["a.txt", "b.txt"].map(|name| project.path().join(name));
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    for path in &paths {
        fs::write(path, "x").unwrap();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_path(path, false, window, cx)
        });
        cx.simulate_input("!");
    }
    let asked = |cx: &mut VisualTestContext| {
        press("file.save-all", cx);
        cx.run_until_parked();
        cx.pending_prompt().unwrap()
    };
    let large = "x".repeat(crate::local_history::MAX_FILE + 1);
    for lost in [&b"\xff\xfe"[..], large.as_bytes()] {
        fs::write(&paths[0], "testo").unwrap();
        fs::write(&paths[1], lost).unwrap();
        let (_, detail) = asked(cx);
        assert!(
            detail.contains("resta nella cronologia locale a.txt; andrà perso b.txt")
                && detail.contains("fino a 2 MB"),
            "{detail}"
        );
        cx.simulate_prompt_answer("Annulla");
        cx.run_until_parked();
        assert_eq!(fs::read(&paths[1]).unwrap(), lost);
    }
    fs::write(&paths[0], [255]).unwrap();
    let (_, detail) = asked(cx);
    assert!(
        detail.contains("andranno perse") && !detail.contains("resta"),
        "{detail}"
    );
    cx.simulate_prompt_answer("Annulla");
    cx.run_until_parked();

    // La cronologia non si può scrivere: si scopre solo dopo la prima risposta.
    for path in &paths {
        fs::write(path, "altro").unwrap();
    }
    let broken = config.path().join("occupata");
    fs::write(&broken, "").unwrap();
    workspace.update(cx, |workspace, _| {
        workspace.history = crate::local_history::LocalHistory::new(broken);
    });
    for (answer, expected) in [("Annulla", "altro"), ("Sovrascrivi comunque", "!x")] {
        let (_, detail) = asked(cx);
        assert!(detail.contains("restano nella cronologia"), "{detail}");
        cx.simulate_prompt_answer("Sovrascrivi");
        cx.run_until_parked();
        let (title, detail) = cx.pending_prompt().expect("sovrascritto senza dirlo");
        assert!(title.contains("senza conservare"), "{title}");
        assert!(
            detail.contains("a.txt (") && detail.contains("b.txt ("),
            "{detail}"
        );
        for path in &paths {
            assert_eq!(fs::read_to_string(path).unwrap(), "altro");
        }
        cx.simulate_prompt_answer(answer);
        cx.run_until_parked();
        for path in &paths {
            assert_eq!(fs::read_to_string(path).unwrap(), expected);
        }
    }
}

#[gpui::test]
fn project_tree_opens_files_and_session_is_restored(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    fs::create_dir_all(project.path().join("src")).unwrap();
    fs::create_dir_all(project.path().join(".git")).unwrap();
    fs::write(project.path().join("README.md"), "leggimi").unwrap();
    fs::write(project.path().join("src/main.rs"), "fn main() {}").unwrap();

    let names = |workspace: &Entity<Workspace>, cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let tree = workspace.tree.as_ref().unwrap().0.read(cx);
            tree.names()
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
    };
    {
        let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
        assert_eq!(names(&workspace, cx), ["src", "README.md"]);
        click("tree-src", cx);
        assert_eq!(names(&workspace, cx), ["src", "main.rs", "README.md"]);
        click("tree-main.rs", cx);
        click("tree-README.md", cx);
        assert_eq!(tabs(&workspace, cx), 2);
        press("view.previous-tab", cx);
        assert_eq!(text(&workspace, cx), "fn main() {}");
    }
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    assert_eq!(names(&workspace, cx), ["src", "README.md"]);
    assert_eq!(tabs(&workspace, cx), 2);
    assert_eq!(text(&workspace, cx), "fn main() {}");
}

#[gpui::test]
fn opening_one_file_keeps_the_saved_session(cx: &mut TestAppContext) {
    let (config, directory) = (temporary(), temporary());
    let session = config.path().join("session.json");
    fs::write(&session, "{}").unwrap();
    let path = directory.path().join("a.txt");
    fs::write(&path, "a").unwrap();
    open(Some(&path), all_plugins(), &config, cx);
    assert_eq!(fs::read_to_string(&session).unwrap(), "{}");
}

#[gpui::test]
fn palette_runs_plugin_command(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    cx.simulate_input("ciao");
    press("edit.select-all", cx);
    press("view.palette", cx);
    assert!(workspace.read_with(cx, |workspace, _| workspace.palette.is_some()));
    cx.simulate_keystrokes("m a i u s enter");
    assert_eq!(text(&workspace, cx), "CIAO");
    assert!(workspace.read_with(cx, |workspace, _| workspace.palette.is_none()));
    // Il focus torna all'editor e la modifica del plugin si annulla in un passo.
    press("edit.undo", cx);
    assert_eq!(text(&workspace, cx), "ciao");
}

fn tap_shift(cx: &mut VisualTestContext) {
    cx.simulate_modifiers_change(Modifiers::shift());
    cx.simulate_modifiers_change(Modifiers::none());
}

#[gpui::test]
fn double_shift_finds_files_and_actions(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    fs::create_dir_all(project.path().join("src")).unwrap();
    fs::create_dir_all(project.path().join("target")).unwrap();
    fs::write(project.path().join(".gitignore"), "/target").unwrap();
    fs::write(project.path().join("src/motore.rs"), "motore").unwrap();
    fs::write(project.path().join("target/motore.rs"), "ignorato").unwrap();
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    let is_open = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, _| workspace.palette.is_some())
    };

    tap_shift(cx);
    assert!(!is_open(cx));
    tap_shift(cx);
    assert!(is_open(cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("m o t o r e enter");
    assert_eq!(text(&workspace, cx), "motore");

    // Scrivere maiuscole non apre la ricerca.
    tap_shift(cx);
    cx.simulate_input("A");
    tap_shift(cx);
    assert!(!is_open(cx));

    cx.update(|_, cx| commands::unbind("view.search-everywhere", cx).unwrap());
    cx.simulate_input("b");
    tap_shift(cx);
    tap_shift(cx);
    assert!(!is_open(cx));
}

fn git(directory: &Path, arguments: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(arguments)
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[gpui::test]
fn git_commit_branch_and_marks_work_on_a_real_repository(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let root = project.path();
    git(root, &["init", "--quiet", "--initial-branch=main"]);
    // Indipendente dalla configurazione git di chi esegue i test.
    for (key, value) in [
        ("user.name", "Prova"),
        ("user.email", "prova@example.com"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", "nessuno"),
        ("core.autocrlf", "false"),
    ] {
        git(root, &["config", key, value]);
    }
    fs::create_dir(root.join("src")).unwrap();
    let file = root.join("src/a.txt");
    fs::write(&file, "uno\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "--quiet", "--message=primo"]);
    git(root, &["branch", "altro"]);

    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    cx.run_until_parked();
    let status = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, _| {
            workspace.status_of("git").map(str::to_owned)
        })
    };
    assert_eq!(status(cx).unwrap(), "git: main");

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(&file, false, window, cx)
    });
    cx.simulate_input("x");
    press("file.save-all", cx);
    cx.run_until_parked();
    assert_eq!(status(cx).unwrap(), "git: main · 1 file modificato");
    workspace.read_with(cx, |workspace, cx| {
        let tree = workspace.tree.as_ref().unwrap().0.read(cx);
        assert_eq!(tree.mark(&file), Some(MarkKind::Modified));
        assert_eq!(tree.mark(&root.join("src")), Some(MarkKind::Modified));
    });

    // Il file nuovo resta fuori finché non lo si sceglie.
    fs::write(root.join("nuovo.txt"), "nuovo").unwrap();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.refresh_all(window, cx)
    });
    cx.run_until_parked();
    press("plugin.git.commit", cx);
    assert!(workspace.read_with(cx, |workspace, _| workspace.is_tool_open("git.commit")));
    cx.simulate_input("secondo");
    cx.simulate_keystrokes("enter enter");
    cx.simulate_input("corpo");
    cx.simulate_keystrokes("secondary-enter");
    cx.run_until_parked();
    assert_eq!(
        git(root, &["log", "-1", "--format=%B"]).trim(),
        "secondo\n\ncorpo"
    );
    assert_eq!(git(root, &["status", "--porcelain"]).trim(), "?? nuovo.txt");
    assert_eq!(status(cx).unwrap(), "git: main · 1 file modificato");
    click("check-nuovo.txt", cx);
    press("plugin.git.commit", cx);
    cx.simulate_input("terzo");
    click("button-commit", cx);
    cx.run_until_parked();
    assert_eq!(
        git(root, &["show", "--name-only", "--format=%s"]).trim(),
        "terzo\n\nnuovo.txt"
    );
    assert_eq!(status(cx).unwrap(), "git: main");
    assert_eq!(text(&workspace, cx), "xuno\n");

    // Cambiando ramo, il file aperto torna alla versione di quel ramo.
    cx.update(|window, cx| {
        let command = RunPluginCommand {
            plugin: "git".into(),
            command: "switch".into(),
        };
        window.dispatch_action(Box::new(command), cx)
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("a l t enter");
    cx.run_until_parked();
    assert_eq!(status(cx).unwrap(), "git: altro");
    assert_eq!(text(&workspace, cx), "uno\n");
}

#[gpui::test]
fn autosave_waits_for_a_pause_and_respects_other_programs(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let path = project.path().join("a.txt");
    fs::write(&path, "\n").unwrap();
    let read = || fs::read_to_string(&path).unwrap();
    let (workspace, cx) = open(Some(&path), all_plugins(), &config, cx);
    let wait = |seconds: u64, cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_secs(seconds));
        cx.run_until_parked();
    };

    cx.simulate_input("a");
    wait(1, cx);
    cx.simulate_input("b");
    wait(1, cx);
    assert_eq!(read(), "\n");
    wait(1, cx);
    assert_eq!(read(), "ab\n");

    // Un altro programma ha scritto: vince il file finché l'utente non salva a mano.
    fs::write(&path, "altri\n").unwrap();
    cx.simulate_input("c");
    wait(3, cx);
    assert_eq!(read(), "altri\n");
    // E a mano solo dopo una conferma.
    press("file.save-all", cx);
    cx.run_until_parked();
    assert_eq!(read(), "altri\n");
    cx.simulate_prompt_answer("Sovrascrivi");
    cx.run_until_parked();
    assert_eq!(read(), "abc\n");
    cx.simulate_input("d");
    wait(3, cx);
    assert_eq!(read(), "abcd\n");

    // Un solo passo per lettera salvata: annullare funziona anche dopo il salvataggio.
    press("edit.undo", cx);
    assert_eq!(text(&workspace, cx), "abc\n");
    wait(3, cx);
    assert_eq!(read(), "abc\n");

    // Chiudendo la scheda si salva senza domande.
    cx.simulate_input("e");
    press("file.close", cx);
    assert!(!cx.has_pending_prompt());
    assert_eq!(read(), "abce\n");
}

#[gpui::test]
fn autosave_can_be_turned_off(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let path = project.path().join("a.txt");
    fs::write(&path, "\n").unwrap();
    let (_, cx) = open(Some(&path), all_plugins(), &config, cx);
    press("app.settings", cx);
    click("autosave", cx);
    cx.simulate_keystrokes("escape");
    cx.simulate_input("a");
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&path).unwrap(), "\n");
    let settings = cx.update(|_, cx| Settings::load(config.path().to_owned(), cx));
    assert!(!settings.preferences().autosave);
}

#[gpui::test]
fn panels_can_be_dragged_to_another_side(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    {
        let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
        let from = cx.debug_bounds("tool-project").unwrap().center();
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(
            from + point(px(20.), px(20.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        let target = cx.debug_bounds("drop-right").unwrap().center();
        cx.simulate_mouse_move(target, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
        assert!(workspace.read_with(cx, |workspace, _| {
            workspace.is_tool_open("project")
                && workspace.layout.dock(DockSide::Right).open.as_deref() == Some("project")
                && workspace.layout.dock(DockSide::Left).open.is_none()
        }));
        assert!(cx.debug_bounds("drop-right").is_none());
    }
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    assert!(workspace.read_with(cx, |workspace, _| {
        workspace.layout.dock(DockSide::Right).open.as_deref() == Some("project")
            && workspace.is_tool_open("project")
    }));
}

/// I processi veri girano su altri thread: si aspetta finché la condizione è vera.
pub fn wait_until(
    cx: &mut VisualTestContext,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    // Largo: su un computer occupato, solo avviare Node può richiedere diversi secondi.
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("attesa troppo lunga");
}

#[gpui::test]
fn run_configurations_are_edited_saved_and_run(cx: &mut TestAppContext) {
    // L'output arriva da thread veri.
    cx.executor().allow_parking();
    let (config, project) = (temporary(), temporary());
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    // Senza configurazioni, Esegui apre la finestra per crearne una.
    press("run.run", cx);
    cx.simulate_input("Saluto");
    cx.simulate_keystrokes("tab");
    let command = if cfg!(windows) {
        "echo ciao %NOME%"
    } else {
        "echo ciao $NOME"
    };
    cx.simulate_input(command);
    cx.simulate_keystrokes("tab tab");
    cx.simulate_input("NOME=mondo");
    cx.simulate_keystrokes("secondary-enter");
    cx.run_until_parked();
    let saved = run::load(project.path()).unwrap();
    assert_eq!(
        (saved[0].name.as_str(), saved[0].command.as_str()),
        ("Saluto", command)
    );

    press("run.run", cx);
    assert!(workspace.read_with(cx, |workspace, _| workspace.is_tool_open("run")));
    let output = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| workspace.console.read(cx).output(cx))
    };
    wait_until(cx, |cx| output(cx).contains("Terminato"));
    assert!(output(cx).contains("\nciao mondo\n"), "{}", output(cx));
}

#[gpui::test]
fn debug_is_configured_with_the_run_settings(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    press("run.run", cx);
    cx.simulate_input("Prova");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("make");
    click("run-debug-1", cx);
    // Senza programma non si salva.
    cx.simulate_keystrokes("secondary-enter");
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |workspace, _| workspace.run_settings.is_some()));
    assert!(run::load(project.path()).unwrap().is_empty());

    cx.simulate_input("main.py");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("--nome");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("due parole");
    cx.simulate_keystrokes("secondary-enter");
    cx.run_until_parked();
    let saved = run::load(project.path()).unwrap();
    let debug = run::DebugConfiguration {
        adapter: run::PYTHON.into(),
        program: "main.py".into(),
        arguments: vec!["--nome".into(), "due parole".into()],
        ..run::DebugConfiguration::default()
    };
    assert_eq!(saved[0].debug, Some(debug));
    assert!(workspace.read_with(cx, |workspace, _| workspace.run_settings.is_none()));
    // Ciò che serve solo a Java non compare nel file degli altri.
    let text = fs::read_to_string(project.path().join(".devme")).unwrap();
    assert!(!text.contains("classpath"), "{text}");
}

#[gpui::test]
fn java_can_have_a_classpath(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let (_workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    press("run.run", cx);
    cx.simulate_input("Prova");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("make");
    click("run-debug-3", cx);
    cx.simulate_input("it.prova.Main");
    cx.simulate_keystrokes("tab tab");
    cx.simulate_input("out");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("lib/*");
    // Dopo l'ultimo campo si torna al primo, e viceversa.
    cx.simulate_keystrokes("tab shift-tab secondary-enter");
    cx.run_until_parked();
    let saved = run::load(project.path()).unwrap();
    let debug = run::DebugConfiguration {
        adapter: run::JAVA.into(),
        program: "it.prova.Main".into(),
        arguments: Vec::new(),
        classpath: vec!["out".into(), "lib/*".into()],
        ..run::DebugConfiguration::default()
    };
    assert_eq!(saved[0].debug, Some(debug));
}

#[gpui::test]
fn a_page_is_configured_with_the_run_settings(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    press("run.run", cx);
    cx.simulate_input("Prova");
    click("run-debug-5", cx);
    assert!(cx.debug_bounds("run-terminal-0").is_none());
    cx.simulate_input("main.py x");
    cx.simulate_keystrokes("secondary-enter");
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |workspace, _| workspace.run_settings.is_some()));
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("localhost:8080");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("web");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("--lang=it");
    cx.simulate_keystrokes("secondary-enter");
    cx.run_until_parked();
    let saved = run::load(project.path()).unwrap();
    let debug = run::DebugConfiguration {
        adapter: run::BROWSER.into(),
        program: "localhost:8080".into(),
        arguments: vec!["--lang=it".into()],
        web_root: "web".into(),
        ..run::DebugConfiguration::default()
    };
    assert_eq!(saved[0].debug, Some(debug));
}

#[cfg(unix)]
#[gpui::test]
fn running_again_restarts_and_stop_ends_the_program(cx: &mut TestAppContext) {
    // L'output arriva da thread veri.
    cx.executor().allow_parking();
    let (config, project) = (temporary(), temporary());
    let configuration = run::RunConfiguration {
        name: "Attesa".into(),
        command: "echo avviato $$; exec sleep 60".into(),
        ..run::RunConfiguration::default()
    };
    run::save(project.path(), vec![configuration]).unwrap();
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    let output = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| workspace.console.read(cx).output(cx))
    };
    press("run.run", cx);
    wait_until(cx, |cx| output(cx).contains("\navviato"));
    let first = output(cx);
    press("run.run", cx);
    wait_until(cx, |cx| {
        output(cx).contains("\navviato") && output(cx) != first && !output(cx).contains("Terminato")
    });
    press("run.stop", cx);
    wait_until(cx, |cx| output(cx).contains("Terminato"));
    assert!(!workspace.read_with(cx, |workspace, cx| workspace.console.read(cx).is_running()));
}

#[gpui::test]
fn current_file_follows_the_active_tab(cx: &mut TestAppContext) {
    let project = temporary();
    fs::write(project.path().join("a.js"), "").unwrap();
    fs::write(project.path().join("note.txt"), "").unwrap();
    let config = temporary();
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    let current = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            workspace.current_file(cx).map(|found| found.command)
        })
    };
    assert_eq!(current(cx), None);
    click("tree-a.js", cx);
    assert_eq!(current(cx).unwrap(), "node a.js");
    click("tree-note.txt", cx);
    assert_eq!(current(cx), None);
}

#[gpui::test]
fn settings_file_edits_apply_when_saved(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    press("app.settings", cx);
    click("section-Editor", cx);
    click("tab-width-less", cx);
    click("line-numbers", cx);
    let preferences = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| cx.global::<Settings>().preferences().clone())
    };
    assert_eq!(preferences(cx).tab_width, 3);
    assert!(!preferences(cx).line_numbers);

    click("section-Generale", cx);
    // Il pulsante è in fondo alla pagina, che scorre.
    let position = cx.debug_bounds("status-bar").unwrap().center();
    cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-2000.))),
        ..Default::default()
    });
    cx.run_until_parked();
    click("open-settings-file", cx);
    cx.run_until_parked();
    let replace = |text: &str, cx: &mut VisualTestContext| {
        press("edit.select-all", cx);
        cx.simulate_input(text);
        press("file.save-all", cx);
    };
    // Un errore non cambia nulla; valori assurdi si riportano nei limiti.
    replace("{", cx);
    assert_eq!(preferences(cx).tab_width, 3);
    replace(r#"{"tab_width": 2, "editor_font_size": 900}"#, cx);
    assert_eq!(
        (preferences(cx).tab_width, preferences(cx).editor_font_size),
        (2, 40.)
    );

    press("file.new", cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(text(&workspace, cx), "  ");
}

#[gpui::test]
fn panels_toggle_resize_and_are_remembered(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    {
        let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
        let is_open = |id: &str, cx: &VisualTestContext| {
            workspace.read_with(cx, |workspace, _| workspace.is_tool_open(id))
        };
        assert!(is_open("project", cx));
        // Sullo stesso lato si sostituiscono, su lati diversi convivono.
        click("tool-git.commit", cx);
        assert!(is_open("git.commit", cx) && !is_open("project", cx));
        press("panel.git.history", cx);
        assert!(is_open("git.commit", cx) && is_open("git.history", cx));
        press("view.project", cx);
        press("view.project", cx);
        assert!(!is_open("project", cx));
        press("view.project", cx);

        let edge = cx.debug_bounds("resize-left").unwrap().center();
        let target = edge + point(px(100.), px(0.));
        cx.simulate_mouse_down(edge, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(target, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
        let moved = cx.debug_bounds("resize-left").unwrap().center();
        assert!((moved.x - target.x).abs() < px(4.), "{moved:?} {target:?}");
    }
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    assert!(workspace.read_with(cx, |workspace, _| {
        workspace.is_tool_open("project") && workspace.is_tool_open("git.history")
    }));
    assert!(cx.debug_bounds("resize-left").unwrap().center().x > px(380.));
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn top_menu_runs_commands_on_the_editor(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    cx.simulate_input("ciao");
    click("menu-Modifica", cx);
    click("item-edit.duplicate", cx);
    assert_eq!(text(&workspace, cx), "ciao\nciao");
    assert!(workspace.read_with(cx, |workspace, _| workspace.open_menu.is_none()));
    click("menu-File", cx);
    click("item-app.settings", cx);
    assert!(workspace.read_with(cx, |workspace, _| workspace.settings.is_some()));
    cx.simulate_keystrokes("escape");
    assert!(workspace.read_with(cx, |workspace, _| workspace.settings.is_none()));
}

fn menu_titles(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|_, cx| {
        let menus = commands::menus(cx).into_iter();
        menus.map(|(title, _)| title).collect()
    })
}

#[gpui::test]
fn only_git_and_docker_have_their_own_menu(cx: &mut TestAppContext) {
    let config = temporary();
    let (_, cx) = open(None, all_plugins(), &config, cx);
    let expected = ["File", "Modifica", "Esegui", "Vista", "Git", "Docker"];
    assert_eq!(menu_titles(cx), expected);
    cx.update(|_, cx| {
        for (title, items) in &commands::menus(cx)[4..] {
            let prefix = format!("plugin.{}.", title.to_lowercase());
            let mut ids = items.iter().map(|item| &item.unwrap().id);
            assert!(ids.all(|id| id.starts_with(&prefix)), "{title}");
            let all = commands::all(cx).iter();
            let all = all.filter(|command| command.id.starts_with(&prefix));
            assert_eq!(items.len(), all.count(), "{title}");
        }
    });
}

#[gpui::test]
fn disabled_plugins_have_no_menu(cx: &mut TestAppContext) {
    let config = temporary();
    let json = r#"{"disabled_plugins": ["git", "docker"]}"#;
    fs::write(config.path().join("settings.json"), json).unwrap();
    let host = cx.update(|cx| crate::plugins(&mut Settings::load(config.path().to_owned(), cx)));
    let (_, cx) = open(None, host, &config, cx);
    assert_eq!(menu_titles(cx), ["File", "Modifica", "Esegui", "Vista"]);
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn plugin_menu_runs_its_commands(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let root = project.path();
    git(root, &["init", "-q"]);
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    click("menu-Git", cx);
    click("item-plugin.git.new-branch", cx);
    assert!(workspace.read_with(cx, |workspace, _| {
        workspace.open_menu.is_none() && workspace.prompt.is_some()
    }));
}

#[gpui::test]
fn commands_without_a_menu_stay_in_the_palette(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    let hidden: Vec<_> = cx.update(|_, cx| {
        let menus = commands::menus(cx);
        let shown: Vec<_> = menus
            .iter()
            .flat_map(|(_, items)| items)
            .flatten()
            .collect();
        let commands = commands::all(cx).iter();
        let commands = commands.filter(|command| command.id.starts_with("plugin."));
        commands
            .filter(|command| !shown.iter().any(|shown| shown.id == command.id))
            .map(|command| (command.id.clone(), command.action.boxed_clone()))
            .collect()
    });
    for plugin in ["claude", "local-model", "never-lost-again", "text-tools"] {
        let prefix = format!("plugin.{plugin}.");
        assert!(
            hidden.iter().any(|(id, _)| id.starts_with(&prefix)),
            "{plugin}"
        );
    }
    press("view.palette", cx);
    workspace.read_with(cx, |workspace, cx| {
        let palette = workspace.palette.as_ref().unwrap().0.read(cx);
        for (id, action) in &hidden {
            let mut items = palette.items.iter();
            assert!(items.any(|item| item.action.partial_eq(&**action)), "{id}");
        }
    });
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn narrow_windows_collect_the_menus_that_do_not_fit(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let root = project.path();
    git(root, &["init", "-q"]);
    let (_, cx) = open(Some(root), all_plugins(), &config, cx);
    assert!(cx.debug_bounds("menu-»").is_none());

    // A metà strada i primi restano nella barra.
    cx.simulate_resize(gpui::size(px(700.), px(500.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("menu-File").is_some());
    assert!(cx.debug_bounds("menu-Docker").is_none());

    let window = gpui::size(px(360.), px(240.));
    cx.simulate_resize(window);
    cx.run_until_parked();
    assert!(cx.debug_bounds("menu-Git").is_none());
    for id in ["menu-»", "run-choose", "run-start", "settings"] {
        let bounds = cx.debug_bounds(id).unwrap();
        assert!(bounds.right() <= window.width, "{id}: {bounds:?}");
    }
    assert!(cx.debug_bounds("run-edit").is_none() && cx.debug_bounds("search").is_none());
    let run = cx.debug_bounds("run-choose").unwrap();
    assert!(cx.debug_bounds("project").unwrap().right() <= run.left());
    click("menu-»", cx);
    let menu = cx.debug_bounds("menu-dropdown").unwrap();
    assert!(menu.right() <= window.width && menu.bottom() <= window.height);
    // Le voci di Git sono più in basso: si scorre.
    cx.simulate_event(gpui::ScrollEvent {
        position: menu.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-10_000.))),
        ..Default::default()
    });
    cx.run_until_parked();
    let item = cx.debug_bounds("item-plugin.docker.refresh").unwrap();
    assert!(menu.contains(&item.center()), "{item:?} in {menu:?}");

    // Un menu vicino al bordo destro non esce dalla finestra.
    cx.simulate_keystrokes("escape");
    let window = gpui::size(px(800.), px(500.));
    cx.simulate_resize(window);
    cx.run_until_parked();
    click("menu-Docker", cx);
    assert!(cx.debug_bounds("menu-dropdown").unwrap().right() <= window.width);
}

#[gpui::test]
fn shortcuts_can_be_changed_removed_and_reset(cx: &mut TestAppContext) {
    let config = temporary();
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    cx.simulate_input("ciao");
    press("app.settings", cx);
    let view = workspace.read_with(cx, |workspace, _| {
        workspace.settings.as_ref().unwrap().0.clone()
    });
    let original = keys("edit.duplicate", cx);

    // Rifiutate: senza modificatore, riservata, già in uso. Si resta in ascolto.
    view.update(cx, |view, cx| view.record("edit.duplicate".into(), cx));
    let taken = keys("edit.undo", cx).unwrap();
    for refused in ["k", "shift-left", &taken] {
        cx.simulate_keystrokes(refused);
        assert_eq!(keys("edit.duplicate", cx), original);
    }
    // Premere prima ctrl da solo non conta come risposta.
    cx.simulate_modifiers_change(Modifiers::control());
    cx.simulate_modifiers_change(Modifiers::none());
    cx.simulate_keystrokes("ctrl-alt-k");
    assert_eq!(keys("edit.duplicate", cx).unwrap(), "ctrl-alt-k");
    assert_eq!(text(&workspace, cx), "ciao");

    cx.simulate_keystrokes("escape ctrl-alt-k");
    assert_eq!(text(&workspace, cx), "ciao\nciao");
    cx.simulate_keystrokes(original.as_ref().unwrap());
    assert_eq!(text(&workspace, cx), "ciao\nciao");

    cx.update(|_, cx| commands::unbind("edit.duplicate", cx).unwrap());
    cx.simulate_keystrokes("ctrl-alt-k");
    assert_eq!(text(&workspace, cx), "ciao\nciao");
    // Rimossa resta rimossa anche dopo un riavvio.
    cx.update(|_, cx| {
        let settings = Settings::load(config.path().to_owned(), cx);
        cx.set_global(settings);
    });
    assert_eq!(keys("edit.duplicate", cx), None);
    cx.update(|_, cx| commands::reset("edit.duplicate", cx).unwrap());
    assert_eq!(keys("edit.duplicate", cx), original);
}

#[gpui::test]
fn default_shortcuts_do_not_collide(cx: &mut TestAppContext) {
    let config = temporary();
    let (_, cx) = open(None, all_plugins(), &config, cx);
    cx.update(|_, cx| {
        let ids: Vec<_> = commands::all(cx)
            .iter()
            .map(|command| command.id.clone())
            .collect();
        for id in ids {
            commands::reset(&id, cx).unwrap();
        }
    });
}

#[gpui::test]
fn themes_load_from_file_and_persist(cx: &mut TestAppContext) {
    let config = temporary();
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/themes/oceano.json");
    let (workspace, cx) = open(None, all_plugins(), &config, cx);
    press("app.settings", cx);
    let active =
        |cx: &mut VisualTestContext| cx.update(|_, cx| cx.global::<Settings>().theme().clone());
    let view = workspace.read_with(cx, |workspace, _| {
        workspace.settings.as_ref().unwrap().0.clone()
    });
    view.update_in(cx, |view, window, cx| view.load_theme(window, cx));
    cx.simulate_path_prompt_response(|_| Some(vec![example.clone()]));
    cx.run_until_parked();
    assert_eq!(active(cx).name, "Oceano");
    assert_eq!(active(cx).colors.background, rgb(0x0f1c2e));
    cx.update(|_, cx| {
        let settings = Settings::load(config.path().to_owned(), cx);
        cx.set_global(settings);
    });
    assert_eq!(active(cx).name, "Oceano");

    // Le icone del tema, e quelle incluse dove non dice nulla.
    cx.update(|_, cx| {
        let theme = cx.global::<Settings>().theme();
        assert_ne!(theme.icon(icons::PROJECT), icons::PROJECT);
        assert_eq!(theme.icon(icons::STOP), icons::STOP);
        let (source, color) = icons::file_icon(Path::new("/x/Main.RS"), cx);
        assert_eq!(color, rgb(0xffb86b));
        assert_eq!(Some(source.as_str()), icons::by_name("code"));
        let (source, _) = icons::file_icon(Path::new("app.test.ts"), cx);
        assert_eq!(Some(source.as_str()), icons::by_name("check"));
        let (source, _) = icons::file_icon(Path::new("app.ts"), cx);
        assert_eq!(Some(source.as_str()), icons::by_name("code"));
    });

    // Lo stesso nome chiede conferma prima di sostituire.
    view.update_in(cx, |view, window, cx| view.load_theme(window, cx));
    cx.simulate_path_prompt_response(|_| Some(vec![example.clone()]));
    cx.run_until_parked();
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Sostituisci");
    cx.run_until_parked();
    assert_eq!(
        fs::read_dir(config.path().join("themes")).unwrap().count(),
        1
    );
}

#[test]
fn example_themes_are_valid() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/themes");
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let theme = Theme::parse(&fs::read_to_string(&path).unwrap());
        assert!(theme.is_ok(), "{}: {theme:?}", path.display());
    }
}

#[test]
fn invalid_themes_are_explained() {
    let light = Theme::parse(r#"{"name": "A", "appearance": "light"}"#).unwrap();
    assert_eq!(light.colors, Theme::builtin()[1].colors);
    let error = Theme::parse(r##"{"name": "A", "colors": {"backgruond": "#fff"}}"##).unwrap_err();
    assert!(error.contains("backgruond"));
    assert!(Theme::parse(r#"{"name": "A", "colors": {"text": "blu"}}"#).is_err());
    for (part, expected) in [
        (r#""icons": {"plai": "stop"}"#, "plai"),
        (r#""icons": {"play": "stpo"}"#, "stpo"),
        (r#""icons": {"play": 3}"#, "tracciati"),
        (r#""files": {"rs": {"icon": "<svg"}}"#, "rs"),
        (r##""files": {"rs": {"colour": "#fff"}}"##, "colour"),
    ] {
        let error = Theme::parse(&format!(r#"{{"name": "A", {part}}}"#)).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
    assert!(Theme::parse("{").is_err());
}

#[gpui::test]
fn broken_settings_file_is_never_overwritten(cx: &mut TestAppContext) {
    let config = temporary();
    let path = config.path().join("settings.json");
    fs::write(&path, "{ rotto").unwrap();
    let (_, cx) = open(None, all_plugins(), &config, cx);
    cx.update(|_, cx| {
        assert!(!cx.global::<Settings>().problems.is_empty());
        assert!(commands::unbind("edit.undo", cx).is_err());
        assert!(
            cx.global_mut::<Settings>()
                .select_theme("Fucina chiaro")
                .is_err()
        );
        assert_eq!(cx.global::<Settings>().theme().name, "Fucina scuro");
    });
    assert_eq!(fs::read_to_string(&path).unwrap(), "{ rotto");
}

struct FinalNewline;

impl Plugin for FinalNewline {
    fn manifest(&self) -> Manifest {
        Manifest {
            api_version: API_VERSION,
            id: "final-newline".into(),
            name: "A capo finale".into(),
            version: "1.0.0".into(),
            menu: false,
            commands: Vec::new(),
            panels: Vec::new(),
        }
    }

    fn run_command(&mut self, _: &str, _: &DocumentSnapshot) -> Result<Vec<Action>, String> {
        unreachable!()
    }

    fn on_event(
        &mut self,
        event: Event,
        document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        if event != Event::DocumentWillSave || document.text.ends_with('\n') {
            return Ok(Vec::new());
        }
        let end = document.text.len();
        Ok(vec![Action::Edit {
            range: end..end,
            text: "\n".into(),
        }])
    }
}

#[gpui::test]
fn plugins_can_edit_before_saving(cx: &mut TestAppContext) {
    let (config, directory) = (temporary(), temporary());
    let path = directory.path().join("a.txt");
    // Con un a capo già presente il tipo di a capo non dipende dal sistema.
    fs::write(&path, "x\na").unwrap();
    let mut host = PluginHost::default();
    host.register(Box::new(FinalNewline)).unwrap();
    let (workspace, cx) = open(Some(&path), host, &config, cx);
    workspace.update(cx, |workspace, cx| {
        workspace.editor().clone().update(cx, |editor, _| {
            editor.document.insert("b", EditKind::Typing)
        });
    });
    press("file.save-all", cx);
    assert_eq!(fs::read_to_string(&path).unwrap(), "bx\na\n");
}

fn right_click(selector: &'static str, cx: &mut VisualTestContext) {
    let position = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_mouse_down(position, gpui::MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(position, gpui::MouseButton::Right, Modifiers::default());
}

#[gpui::test]
fn context_menu_manages_files(cx: &mut TestAppContext) {
    let project = temporary();
    let root = project.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("a.rs"), "let a;").unwrap();
    fs::write(root.join("b.rs"), "").unwrap();
    let config = temporary();
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    let message = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, _| workspace.message_text())
    };

    // Crea, anche in sottocartelle, e apre. Fuori dalla cartella no.
    right_click("tree-src", cx);
    click("item-new-file", cx);
    cx.simulate_input("x/nuovo.rs");
    cx.simulate_keystrokes("enter");
    assert!(root.join("src/x/nuovo.rs").is_file());
    assert!(cx.debug_bounds("tree-nuovo.rs").is_some());
    right_click("tree-src", cx);
    click("item-new-file", cx);
    cx.simulate_input("../fuori.rs");
    cx.simulate_keystrokes("enter");
    assert!(!root.join("fuori.rs").exists());
    assert!(message(cx).unwrap().contains("non valido"));

    // Rinomina: l'estensione resta e la scheda aperta segue il file.
    click("tree-a.rs", cx);
    right_click("tree-a.rs", cx);
    click("item-rename", cx);
    cx.simulate_input("b");
    cx.simulate_keystrokes("enter");
    assert!(message(cx).unwrap().contains("esiste già"));
    assert_eq!(fs::read_to_string(root.join("b.rs")).unwrap(), "");
    right_click("tree-a.rs", cx);
    click("item-rename", cx);
    cx.simulate_input("c");
    cx.simulate_keystrokes("enter");
    assert!(!root.join("a.rs").exists());
    cx.simulate_input("x");
    press("file.save-all", cx);
    assert_eq!(fs::read_to_string(root.join("c.rs")).unwrap(), "xlet a;");
    assert!(!root.join("a.rs").exists());

    // Elimina solo dopo la conferma, e chiude la scheda.
    let open_tabs = tabs(&workspace, cx);
    for (answer, exists) in [("Annulla", true), ("Elimina", false)] {
        right_click("tree-c.rs", cx);
        click("item-delete", cx);
        cx.simulate_prompt_answer(answer);
        cx.run_until_parked();
        assert_eq!(root.join("c.rs").exists(), exists);
    }
    assert_eq!(tabs(&workspace, cx), open_tabs - 1);
}

#[gpui::test]
fn context_menu_in_editor_and_tabs(cx: &mut TestAppContext) {
    let project = temporary();
    fs::write(project.path().join("a.rs"), "ciao").unwrap();
    fs::write(project.path().join("b.rs"), "").unwrap();
    let config = temporary();
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    click("tree-b.rs", cx);
    click("tree-a.rs", cx);
    assert_eq!(tabs(&workspace, cx), 2);

    press("edit.select-all", cx);
    let first = workspace.read_with(cx, |workspace, cx| {
        let editor = workspace.editor().read(cx);
        let layout = editor.layout.as_ref().unwrap();
        layout.position_of(1, &editor.document).unwrap()
    });
    let inside = first + point(px(1.), px(5.));
    cx.simulate_mouse_down(inside, gpui::MouseButton::Right, Modifiers::default());
    click("item-edit.cut", cx);
    assert_eq!(text(&workspace, cx), "");

    // Esc chiude il menu e basta.
    right_click("tab-1", cx);
    assert!(cx.debug_bounds("item-close-others").is_some());
    cx.simulate_keystrokes("escape");
    assert!(workspace.read_with(cx, |workspace, _| workspace.context_menu.is_none()));

    right_click("tab-1", cx);
    click("item-close-others", cx);
    cx.run_until_parked();
    assert_eq!(tabs(&workspace, cx), 1);
}

#[gpui::test]
fn rollback_from_the_tree_can_be_undone_with_local_history(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let project = temporary();
    let root = project.path();
    git(root, &["init", "--quiet", "--initial-branch=main"]);
    for (key, value) in [
        ("user.name", "Prova"),
        ("user.email", "prova@example.com"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
        ("core.hooksPath", "nessuno"),
    ] {
        git(root, &["config", key, value]);
    }
    fs::write(root.join("a.txt"), "uno\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "--quiet", "--message=primo"]);
    // Cambiato senza passare dall'editor: la cronologia non lo ha ancora visto.
    fs::write(root.join("a.txt"), "lavoro\n").unwrap();
    fs::write(root.join("aggiunto.txt"), "x\n").unwrap();
    git(root, &["add", "aggiunto.txt"]);

    let config = temporary();
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    let modified = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, _| {
            let status = workspace.status_of("git");
            status.is_some_and(|status| status.contains("2 file"))
        })
    };
    wait_until(cx, modified);
    right_click("tree-a.txt", cx);
    click("item-git.rollback", cx);
    cx.simulate_keystrokes("enter");
    let read = || fs::read_to_string(root.join("a.txt")).unwrap();
    wait_until(cx, |_| read() == "uno\n");

    // Un file aggiunto esce da git ma resta su disco.
    wait_until(cx, |cx| !modified(cx));
    right_click("tree-aggiunto.txt", cx);
    click("item-git.rollback", cx);
    cx.simulate_keystrokes("enter");
    wait_until(cx, |_| {
        git(root, &["status", "--porcelain"]).trim() == "?? aggiunto.txt"
    });
    assert!(root.join("aggiunto.txt").exists());

    // La versione persa si ripristina dalla cronologia locale.
    right_click("tree-a.txt", cx);
    click("item-local-history", cx);
    click("compare-restore", cx);
    cx.run_until_parked();
    assert_eq!(read(), "lavoro\n");
    // È una modifica come le altre: si può annullare.
    cx.simulate_keystrokes("escape");
    press("edit.undo", cx);
    assert_eq!(text(&workspace, cx), "uno\n");
}

#[gpui::test]
fn deleted_files_come_back_from_local_history(cx: &mut TestAppContext) {
    let project = temporary();
    let root = project.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/a.txt"), "importante").unwrap();
    let config = temporary();
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    right_click("tree-src", cx);
    click("item-delete", cx);
    cx.simulate_prompt_answer("Elimina");
    cx.run_until_parked();
    assert!(!root.join("src").exists());

    right_click("tree", cx);
    click("item-recover-deleted", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    click("compare-restore", cx);
    cx.run_until_parked();
    let read = fs::read_to_string(root.join("src/a.txt")).unwrap();
    assert_eq!(read, "importante");
    assert_eq!(text(&workspace, cx), "importante");
}

fn repository(root: &Path) {
    git(root, &["init", "--quiet", "--initial-branch=main"]);
    for (key, value) in [
        ("user.name", "Prova"),
        ("user.email", "prova@example.com"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
        ("core.hooksPath", "nessuno"),
    ] {
        git(root, &["config", key, value]);
    }
}

fn commit(root: &Path, text: &str) {
    fs::write(root.join("a.txt"), text).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "--quiet", "--message=x"]);
}

#[gpui::test]
fn comparing_with_the_last_commit_reverts_single_changes(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let project = temporary();
    let root = project.path();
    repository(root);
    commit(root, "a\nb\nc\nd\ne\n");
    fs::write(root.join("a.txt"), "A\nb\nc\nd\nE\n").unwrap();

    let config = temporary();
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    wait_until(cx, |cx| {
        workspace.read_with(cx, |workspace, _| {
            let status = workspace.status_of("git");
            status.is_some_and(|status| status.contains("1 file"))
        })
    });
    right_click("tree-a.txt", cx);
    click("item-git.diff", cx);
    wait_until(cx, |cx| cx.debug_bounds("revert-1").is_some());
    click("revert-0", cx);
    cx.run_until_parked();
    let read = || fs::read_to_string(root.join("a.txt")).unwrap();
    assert_eq!(read(), "a\nb\nc\nd\nE\n");
    // La vista resta aperta sulla differenza rimasta.
    click("revert-0", cx);
    cx.run_until_parked();
    assert_eq!(read(), "a\nb\nc\nd\ne\n");
}

#[gpui::test]
fn merge_conflicts_are_solved_in_three_columns(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let project = temporary();
    let root = project.path();
    repository(root);
    commit(root, "a\nb\nc\nd\ne\n");
    git(root, &["switch", "--quiet", "--create", "altro"]);
    commit(root, "a\nloro\nc\nd\nin fondo\n");
    git(root, &["switch", "--quiet", "main"]);
    commit(root, "a\nnoi\nc\nd\ne\n");
    let merge = std::process::Command::new("git")
        .current_dir(root)
        .args(["merge", "altro"])
        .output()
        .unwrap();
    assert!(!merge.status.success(), "deve esserci un conflitto");

    let config = temporary();
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    wait_until(cx, |cx| {
        workspace.read_with(cx, |workspace, _| workspace.status_of("git").is_some())
    });
    right_click("tree-a.txt", cx);
    click("item-git.diff", cx);
    wait_until(cx, |cx| cx.debug_bounds("merge-apply").is_some());
    // Con un conflitto aperto non si salva nulla.
    click("merge-apply", cx);
    cx.run_until_parked();
    assert!(git(root, &["status", "--porcelain"]).starts_with("UU"));
    // Una scorciatoia che apre altro non butta via la fusione.
    press("view.palette", cx);
    cx.simulate_keystrokes("escape");

    click("accept-theirs-1", cx);
    cx.run_until_parked();
    click("accept-ours-1", cx);
    cx.run_until_parked();
    click("merge-apply", cx);
    wait_until(cx, |_| {
        git(root, &["status", "--porcelain"]).starts_with("M ")
    });
    let read = fs::read_to_string(root.join("a.txt")).unwrap();
    assert_eq!(read, "a\nloro\nnoi\nc\nd\nin fondo\n");
    assert!(cx.debug_bounds("merge-apply").is_none());
}

#[gpui::test]
fn projects_are_created_and_recognized(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let folder = temporary();
    let old = folder.path().join("vecchio");
    fs::create_dir_all(old.join("web")).unwrap();
    fs::write(old.join("pom.xml"), "<modules/><modules></modules>").unwrap();
    fs::write(old.join("web/package.json"), "{}").unwrap();
    let config = temporary();
    let (workspace, cx) = open(Some(&old), all_plugins(), &config, cx);
    assert!(
        !old.join(".devme").exists(),
        "avviare l'editor non scrive nulla"
    );

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_project(&old, window, cx)
    });
    let file = fs::read_to_string(old.join(".devme")).unwrap();
    let file: serde_json::Value = serde_json::from_str(&file).unwrap();
    assert_eq!(file["name"], "vecchio");
    assert_eq!(file["modules"][0]["type"], "maven");
    assert_eq!(file["modules"][0]["workspace"], true);
    assert_eq!(file["modules"][1]["directory"], "web");

    // Il nuovo va di fianco a quello aperto.
    click("project", cx);
    click("item-file.new-project", cx);
    cx.simulate_input("nuovo");
    click("template-javascript", cx);
    cx.run_until_parked();
    click("project-create", cx);
    let new = folder.path().join("nuovo");
    wait_until(cx, |cx| {
        workspace.read_with(cx, |workspace, cx| {
            workspace.project(cx).as_ref() == Some(&new)
        })
    });
    assert!(new.join(".devme").is_file());
    assert!(new.join(".git").is_dir());
    assert!(text(&workspace, cx).contains("Ciao!"));
}

#[cfg(unix)]
#[gpui::test]
fn programs_run_with_the_version_of_the_project(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let folder = temporary();
    let root = folder.path().join("progetto");
    fs::create_dir(&root).unwrap();
    fs::write(root.join(".nvmrc"), "18.1.0\n").unwrap();
    fs::write(root.join("a.js"), "").unwrap();
    // Un servizio finto, con un Node capace solo di dire dove si trova.
    let site = crate::sdk_tests::service();
    let config = temporary();
    let (workspace, cx) = open(Some(&root), all_plugins(), &config, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.sdks = crate::sdk_tests::sdks(folder.path(), &site);
        workspace.open_path(&root.join("a.js"), false, window, cx);
        workspace.run_file(
            &commands::RunFile {
                path: root.join("a.js"),
            },
            window,
            cx,
        );
    });
    // Manca: niente parte, e la prima proposta è scaricarla.
    let message = workspace.read_with(cx, |workspace, _| workspace.message_text());
    assert!(message.unwrap().contains(".nvmrc chiede Node 18.1.0"));
    assert!(site.requests().is_empty(), "la rete non si usa da sola");
    cx.simulate_keystrokes("enter");
    crate::sdk_tests::ready(&workspace, cx);
    // Dell'elenco è già scelta proprio quella.
    cx.simulate_keystrokes("enter");
    let devme = || fs::read_to_string(root.join(".devme")).unwrap_or_default();
    wait_until(cx, |_| devme().contains(r#""node": "18.1.0""#));

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.run_file(
            &commands::RunFile {
                path: root.join("a.js"),
            },
            window,
            cx,
        )
    });
    wait_until(cx, |cx| {
        workspace.read_with(cx, |workspace, cx| {
            let output = workspace.console.read(cx).output(cx);
            output.contains("versione") && output.contains("v18.1.0/bin/node")
        })
    });
}

fn suggestions(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<String> {
    workspace.read_with(cx, |workspace, cx| {
        let completion = &workspace.editor().read(cx).completion;
        (completion.as_ref()).map_or_else(Vec::new, |completion| {
            let labels = completion.items.iter().map(|item| item.label.clone());
            labels.collect()
        })
    })
}

#[gpui::test]
fn known_words_are_completed(cx: &mut TestAppContext) {
    let (config, directory) = (temporary(), temporary());
    let path = directory.path().join("a.rs");
    fs::write(&path, "\nfn calcola_totale() {}\n// calmo\n").unwrap();
    let (workspace, cx) = open(Some(&path), all_plugins(), &config, cx);
    cx.simulate_input("c");
    assert!(suggestions(&workspace, cx).is_empty(), "una lettera è poco");
    cx.simulate_input("al");
    assert_eq!(suggestions(&workspace, cx), ["calcola_totale", "calmo"]);
    assert!(cx.debug_bounds("completion").is_some());
    cx.simulate_keystrokes("down up enter");
    assert!(text(&workspace, cx).starts_with("calcola_totale\nfn"));

    // Un nome già completo non intercetta Invio, Esc chiude l'elenco.
    cx.simulate_keystrokes("enter");
    cx.simulate_input("calmo");
    assert!(suggestions(&workspace, cx).is_empty());
    cx.simulate_keystrokes("enter");
    cx.simulate_input("cal");
    cx.simulate_keystrokes("escape enter");
    assert!(text(&workspace, cx).starts_with("calcola_totale\ncalmo\ncal\n\nfn"));

    // Nei commenti compare solo se richiesto.
    cx.simulate_input("// cal");
    assert!(suggestions(&workspace, cx).is_empty());
    press("edit.complete", cx);
    assert_eq!(suggestions(&workspace, cx).len(), 2);
}

/// Una conversazione con `cat`, e un testo proposto a ogni pausa.
#[derive(Default)]
struct Echo {
    /// Condivise con il test, che le controlla.
    entries: Rc<RefCell<Vec<ChatEntry>>>,
}

impl Echo {
    fn panel(&self) -> Action {
        let button = |value: &str| PanelButton {
            value: value.into(),
            title: value.into(),
        };
        Action::SetPanel {
            panel: "eco".into(),
            content: PanelContent {
                input: Some(String::new()),
                buttons: ["send", "stop", "write"].map(button).to_vec(),
                chat: Some(Chat {
                    entries: self.entries.borrow().clone(),
                    busy: None,
                }),
                ..PanelContent::default()
            },
        }
    }
}

impl Plugin for Echo {
    fn manifest(&self) -> Manifest {
        Manifest {
            api_version: API_VERSION,
            id: "echo".into(),
            name: "Eco".into(),
            version: "1.0.0".into(),
            menu: false,
            commands: Vec::new(),
            panels: vec![Panel {
                id: "eco".into(),
                title: "Eco".into(),
                icon: String::new(),
                side: DockSide::Right,
                default_keys: None,
            }],
        }
    }

    fn run_command(&mut self, _: &str, _: &DocumentSnapshot) -> Result<Vec<Action>, String> {
        unreachable!()
    }

    fn wants_typing(&self) -> bool {
        true
    }

    fn on_typing(&mut self, _: &DocumentSnapshot) -> Result<Vec<Action>, String> {
        Ok(vec![Action::Suggest("bcd\nx".into())])
    }

    fn on_panel(
        &mut self,
        _: &str,
        event: PanelEvent,
        document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        let PanelEvent::ButtonPressed { button, input, .. } = event else {
            let process = Process {
                program: "cat".into(),
                directory: std::env::temp_dir(),
                callback: "cat".into(),
                ..Process::default()
            };
            return Ok(vec![Action::StartProcess(process), self.panel()]);
        };
        Ok(match button.as_str() {
            "send" => vec![
                Action::WriteProcess {
                    callback: "cat".into(),
                    text: format!("{input}\n"),
                },
                Action::ClearPanelInput("eco".into()),
            ],
            "stop" => vec![Action::StopProcess("cat".into())],
            _ => vec![Action::WriteFile {
                path: document.path.clone().unwrap(),
                text: "nuovo".into(),
                label: "Prima dell'eco".into(),
                callback: "write".into(),
            }],
        })
    }

    fn on_response(
        &mut self,
        callback: &str,
        response: Response,
        _: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        let text = match response {
            Response::Lines(lines) => lines.join("\n"),
            Response::Process(output) => format!("{callback} {}", output.success),
            Response::Text(text) => text,
        };
        let entry = ChatEntry::new(ChatKind::Assistant, "", text);
        self.entries.borrow_mut().push(entry);
        Ok(vec![self.panel()])
    }
}

#[gpui::test]
fn proposed_text_is_accepted_with_tab(cx: &mut TestAppContext) {
    let config = temporary();
    let mut host = PluginHost::default();
    host.register(Box::new(Echo::default())).unwrap();
    let (workspace, cx) = open(None, host, &config, cx);
    let suggestion = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            workspace.editor().read(cx).suggestion.clone()
        })
    };
    let pause = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
    };
    cx.simulate_input("a");
    assert_eq!(suggestion(cx), None);
    pause(cx);
    assert_eq!(suggestion(cx).as_deref(), Some("bcd\nx"));
    // Chi scrive proprio quello tiene il resto, chi scrive altro lo toglie.
    cx.simulate_input("b");
    assert_eq!(suggestion(cx).as_deref(), Some("cd\nx"));
    cx.simulate_keystrokes("tab");
    assert_eq!(text(&workspace, cx), "abcd\nx");
    pause(cx);
    cx.simulate_input("?");
    assert_eq!(suggestion(cx), None);
    pause(cx);
    cx.simulate_keystrokes("escape tab");
    assert_eq!(text(&workspace, cx), "abcd\nx?  ");
    cx.simulate_keystrokes("home");
    pause(cx);
    assert_eq!(suggestion(cx), None, "muovere il cursore non è scrivere");
}

#[cfg(unix)]
#[gpui::test]
fn chat_panels_talk_to_a_program(cx: &mut TestAppContext) {
    // Risponde un programma vero, da un altro thread.
    cx.executor().allow_parking();
    let (config, project) = (temporary(), temporary());
    let path = project.path().join("a.txt");
    fs::write(&path, "vecchio").unwrap();
    let mut host = PluginHost::default();
    let echo = Echo::default();
    let entries = echo.entries.clone();
    host.register(Box::new(echo)).unwrap();
    let (workspace, cx) = open(Some(&path), host, &config, cx);
    click("tool-echo.eco", cx);
    cx.run_until_parked();
    let shows = |wanted: &str| entries.borrow().iter().any(|entry| entry.text == wanted);
    // Il cursore è già nel campo, e Invio spedisce.
    cx.simulate_input("ciao");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |_| shows("ciao"));
    assert_eq!(text(&workspace, cx), "vecchio");

    click("button-write", cx);
    wait_until(cx, |_| shows("write true"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "nuovo");
    assert_eq!(text(&workspace, cx), "nuovo");

    click("button-stop", cx);
    cx.simulate_input("perso");
    cx.simulate_keystrokes("enter");
    std::thread::sleep(Duration::from_millis(200));
    cx.run_until_parked();
    assert!(!shows("perso") && entries.borrow().len() == 2);
}

#[cfg(unix)]
#[gpui::test]
fn terminal_runs_the_shell_in_the_project(cx: &mut TestAppContext) {
    // Risponde una shell vera, da un altro thread.
    cx.executor().allow_parking();
    let (config, project) = (temporary(), temporary());
    let root = fs::canonicalize(project.path()).unwrap();
    fs::create_dir(root.join("dentro")).unwrap();
    fs::write(root.join("a.txt"), "x").unwrap();
    fs::write(
        config.path().join("settings.json"),
        r#"{"shell": "/bin/sh"}"#,
    )
    .unwrap();
    let (workspace, cx) = open(Some(&root), all_plugins(), &config, cx);
    let shown = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let terminal = workspace.terminals.read(cx).terminal();
            terminal.map(|terminal| terminal.read(cx).text())
        })
    };
    assert_eq!(shown(cx), None);
    press("view.terminal", cx);
    cx.run_until_parked();
    // Il testo passa dalla shell, e Ctrl+O e Ctrl+S non arrivano all'editor.
    cx.simulate_input("echo $((40+2)) > esito; pwd; echo");
    cx.simulate_keystrokes("space f i n e enter");
    wait_until(cx, |cx| {
        shown(cx)
            .unwrap()
            .contains(&format!("{}\n", root.display()))
    });
    wait_until(cx, |_| root.join("esito").exists());
    assert_eq!(fs::read_to_string(root.join("esito")).unwrap(), "42\n");

    // Ctrl+C ferma il programma.
    cx.simulate_input("sleep 100; echo dopo > dopo");
    cx.simulate_keystrokes("enter");
    std::thread::sleep(Duration::from_millis(200));
    cx.simulate_keystrokes("ctrl-c");
    cx.simulate_input("echo libero > libero");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |_| root.join("libero").exists());

    // Dal menu di una cartella si apre lì.
    right_click("tree-dentro", cx);
    click("item-terminal", cx);
    cx.run_until_parked();
    cx.simulate_input("echo > qui");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |_| root.join("dentro/qui").exists());

    // Finite le shell il pannello si chiude e si torna a scrivere nell'editor.
    cx.simulate_input("exit");
    cx.simulate_keystrokes("enter");
    let open = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, _| workspace.is_tool_open("terminal"))
    };
    wait_until(cx, |cx| shown(cx).unwrap().contains("libero"));
    assert!(open(cx));
    click("close-terminal-0", cx);
    cx.run_until_parked();
    assert!(!open(cx));
    cx.simulate_input("ciao");
    assert_eq!(text(&workspace, cx), "ciao");
}

/// Prende il posto di Claude: accetta un compito e lo ricorda.
#[derive(Default)]
struct Assistant {
    /// Condivisi con il test, che li controlla.
    tasks: Rc<RefCell<Vec<String>>>,
}

impl Plugin for Assistant {
    fn manifest(&self) -> Manifest {
        Manifest {
            api_version: API_VERSION,
            id: "claude".into(),
            name: "Claude".into(),
            version: "1.0.0".into(),
            menu: false,
            commands: Vec::new(),
            panels: Vec::new(),
        }
    }

    fn run_command(&mut self, _: &str, _: &DocumentSnapshot) -> Result<Vec<Action>, String> {
        unreachable!()
    }

    fn on_task(&mut self, text: &str, _: &DocumentSnapshot) -> Result<Vec<Action>, String> {
        if !self.tasks.borrow().is_empty() {
            return Err("occupato".into());
        }
        self.tasks.borrow_mut().push(text.to_owned());
        Ok(vec![Action::SetStatus(Some("al lavoro".into()))])
    }
}

#[gpui::test]
fn clicking_a_todo_assigns_it_to_the_assistant(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    let path = project.path().join("TODO.md");
    fs::write(&path, "- [x] Uno\n- [ ] Due\n- [ ] Tre\n").unwrap();
    let mut host = PluginHost::default();
    let assistant = Assistant::default();
    let tasks = assistant.tasks.clone();
    let todo = developme_plugin_never_lost_again::NeverLostAgain::default();
    host.register(Box::new(todo)).unwrap();
    host.register(Box::new(assistant)).unwrap();
    let (workspace, cx) = open(Some(project.path()), host, &config, cx);
    let status = |plugin: &str, cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, _| {
            workspace.status_of(plugin).map(str::to_owned)
        })
    };
    let todo = "never-lost-again";
    click("tool-never-lost-again.todo", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("summary").is_some());
    assert_eq!(status(todo, cx).as_deref(), Some("TODO 1/3"));

    click("row-0:Due", cx);
    cx.run_until_parked();
    assert_eq!(tasks.borrow().len(), 1);
    assert!(tasks.borrow()[0].contains("- [ ] Due"));
    assert_eq!(status("claude", cx).as_deref(), Some("al lavoro"));
    let marked = "- [x] Uno\n- [~] Due\n- [ ] Tre\n";
    assert_eq!(fs::read_to_string(&path).unwrap(), marked);

    // Un compito rifiutato non cambia il file.
    click("row-0:Tre", cx);
    cx.run_until_parked();
    assert_eq!(tasks.borrow().len(), 1);
    assert_eq!(fs::read_to_string(&path).unwrap(), marked);

    // L'assistente ha finito e l'ha segnato.
    fs::write(&path, marked.replace('~', "x")).unwrap();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.refresh_all(window, cx)
    });
    cx.run_until_parked();
    assert_eq!(status(todo, cx).as_deref(), Some("TODO 2/3"));
}
