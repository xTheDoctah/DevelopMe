use std::{fs, path::Path};

use developme_core::EditKind;
use developme_plugin_api::{API_VERSION, Action, DocumentSnapshot, Event, Manifest, Plugin};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px};

use super::*;

fn open<'a>(
    path: Option<&Path>,
    host: PluginHost,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    cx.update(commands::init);
    let path = path.map(Path::to_owned);
    cx.add_window_view(|window, cx| Workspace::new(path, host, window, cx))
}

fn text(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> String {
    workspace.read_with(cx, |workspace, cx| {
        workspace.editor.read(cx).document.text()
    })
}

#[gpui::test]
fn typing_editing_and_undo(cx: &mut TestAppContext) {
    let (workspace, cx) = open(None, plugins(), cx);
    cx.simulate_input("  ciao mondo");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("x");
    assert_eq!(text(&workspace, cx), "  ciao mondo\n  x");
    cx.simulate_keystrokes("up end shift-home backspace");
    assert_eq!(text(&workspace, cx), "  \n  x");
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(text(&workspace, cx), "  ciao mondo\n  x");
    cx.simulate_keystrokes("secondary-a secondary-x");
    assert_eq!(text(&workspace, cx), "");
    cx.simulate_keystrokes("secondary-v secondary-v");
    assert_eq!(text(&workspace, cx), "  ciao mondo\n  x  ciao mondo\n  x");
}

#[gpui::test]
fn click_places_cursor(cx: &mut TestAppContext) {
    let (workspace, cx) = open(None, plugins(), cx);
    cx.simulate_input("abc");
    cx.simulate_keystrokes("enter enter");
    let target = workspace.read_with(cx, |workspace, cx| {
        let editor = workspace.editor.read(cx);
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
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("lungo.txt");
    fs::write(&path, "riga\n".repeat(100_000)).unwrap();
    let (workspace, cx) = open(Some(&path), plugins(), cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-down"
    } else {
        "ctrl-end"
    });
    workspace.read_with(cx, |workspace, cx| {
        let editor = workspace.editor.read(cx);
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
fn save_as_then_save(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nuovo.txt");
    let (workspace, cx) = open(None, plugins(), cx);
    cx.simulate_input("uno");
    assert_eq!(cx.window_title().unwrap(), "• Senza titolo — DevelopMe");
    cx.simulate_keystrokes("secondary-s");
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&path).unwrap(), "uno");
    assert_eq!(cx.window_title().unwrap(), "nuovo.txt — DevelopMe");
    cx.simulate_input("!");
    cx.simulate_keystrokes("secondary-s");
    assert_eq!(fs::read_to_string(&path).unwrap(), "uno!");
    assert!(!workspace.read_with(cx, |workspace, cx| {
        workspace.editor.read(cx).document.is_modified()
    }));
}

#[gpui::test]
fn unsaved_changes_are_never_dropped_silently(cx: &mut TestAppContext) {
    let (workspace, cx) = open(None, plugins(), cx);
    cx.simulate_input("importante");
    cx.simulate_keystrokes("secondary-n");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Annulla");
    cx.run_until_parked();
    assert_eq!(text(&workspace, cx), "importante");
    cx.simulate_keystrokes("secondary-n");
    cx.simulate_prompt_answer("Non salvare");
    cx.run_until_parked();
    assert_eq!(text(&workspace, cx), "");
}

#[gpui::test]
fn palette_runs_plugin_command(cx: &mut TestAppContext) {
    let (workspace, cx) = open(None, plugins(), cx);
    cx.simulate_input("ciao");
    cx.simulate_keystrokes("secondary-a secondary-shift-p");
    assert!(workspace.read_with(cx, |workspace, _| workspace.palette.is_some()));
    cx.simulate_keystrokes("m a i u s enter");
    assert_eq!(text(&workspace, cx), "CIAO");
    assert!(workspace.read_with(cx, |workspace, _| workspace.palette.is_none()));
    // Il focus torna all'editor e la modifica del plugin si annulla in un passo.
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(text(&workspace, cx), "ciao");
}

struct FinalNewline;

impl Plugin for FinalNewline {
    fn manifest(&self) -> Manifest {
        Manifest {
            api_version: API_VERSION,
            id: "final-newline".into(),
            name: "A capo finale".into(),
            version: "1.0.0".into(),
            commands: Vec::new(),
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
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("a.txt");
    fs::write(&path, "a").unwrap();
    let mut host = PluginHost::default();
    host.register(Box::new(FinalNewline)).unwrap();
    let (workspace, cx) = open(Some(&path), host, cx);
    workspace.update(cx, |workspace, cx| {
        workspace.editor.update(cx, |editor, _| {
            editor.document.insert("b", EditKind::Typing)
        });
    });
    cx.simulate_keystrokes("secondary-s");
    assert_eq!(fs::read_to_string(&path).unwrap(), "ba\n");
}
