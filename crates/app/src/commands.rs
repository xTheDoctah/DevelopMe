//! Azioni, scorciatoie e menu.

use developme_core::Movement;
use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, Menu, MenuItem, actions};

actions!(
    editor,
    [
        Backspace, Delete, DeleteWord, Newline, Indent, Outdent, SelectAll, Cut, Copy, Paste, Undo,
        Redo
    ]
);
actions!(workspace, [New, Open, Save, SaveAs, CommandPalette, Quit]);

#[derive(Clone, PartialEq, Action)]
#[action(namespace = editor, no_json)]
pub struct Move {
    pub movement: Movement,
    pub extend: bool,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = editor, no_json)]
pub struct MovePage {
    pub down: bool,
    pub extend: bool,
}

/// `secondary` vale cmd su macOS e ctrl altrove.
fn bind(keys: &str, action: impl Action, context: Option<&str>, cx: &mut App) {
    let context = context.map(|context| {
        KeyBindingContextPredicate::parse(context)
            .expect("contesto valido")
            .into()
    });
    let binding = KeyBinding::load(keys, Box::new(action), context, false, None, cx)
        .expect("scorciatoia valida");
    cx.bind_keys([binding]);
}

pub fn init(cx: &mut App) {
    const EDITOR: Option<&str> = Some("Editor");
    let mac = cfg!(target_os = "macos");

    let mut movements = vec![
        ("left", Movement::Left),
        ("right", Movement::Right),
        ("up", Movement::Lines(-1)),
        ("down", Movement::Lines(1)),
        ("home", Movement::LineStart),
        ("end", Movement::LineEnd),
    ];
    if mac {
        movements.extend([
            ("alt-left", Movement::WordLeft),
            ("alt-right", Movement::WordRight),
            ("cmd-up", Movement::DocumentStart),
            ("cmd-down", Movement::DocumentEnd),
            ("cmd-left", Movement::LineStart),
            ("cmd-right", Movement::LineEnd),
        ]);
    } else {
        movements.extend([
            ("ctrl-left", Movement::WordLeft),
            ("ctrl-right", Movement::WordRight),
            ("ctrl-home", Movement::DocumentStart),
            ("ctrl-end", Movement::DocumentEnd),
        ]);
    }
    for (keys, movement) in movements {
        bind(
            keys,
            Move {
                movement,
                extend: false,
            },
            EDITOR,
            cx,
        );
        bind(
            &format!("shift-{keys}"),
            Move {
                movement,
                extend: true,
            },
            EDITOR,
            cx,
        );
    }
    for (keys, down) in [("pageup", false), ("pagedown", true)] {
        bind(
            keys,
            MovePage {
                down,
                extend: false,
            },
            EDITOR,
            cx,
        );
        bind(
            &format!("shift-{keys}"),
            MovePage { down, extend: true },
            EDITOR,
            cx,
        );
    }

    bind("backspace", Backspace, EDITOR, cx);
    bind("shift-backspace", Backspace, EDITOR, cx);
    bind("delete", Delete, EDITOR, cx);
    bind(
        if mac {
            "alt-backspace"
        } else {
            "ctrl-backspace"
        },
        DeleteWord,
        EDITOR,
        cx,
    );
    bind("enter", Newline, EDITOR, cx);
    bind("shift-enter", Newline, EDITOR, cx);
    bind("tab", Indent, EDITOR, cx);
    bind("shift-tab", Outdent, EDITOR, cx);
    bind("secondary-a", SelectAll, EDITOR, cx);
    bind("secondary-x", Cut, EDITOR, cx);
    bind("secondary-c", Copy, EDITOR, cx);
    bind("secondary-v", Paste, EDITOR, cx);
    bind("secondary-z", Undo, EDITOR, cx);
    bind("secondary-shift-z", Redo, EDITOR, cx);
    if !mac {
        bind("ctrl-y", Redo, EDITOR, cx);
    }

    bind("secondary-n", New, None, cx);
    bind("secondary-o", Open, None, cx);
    bind("secondary-s", Save, None, cx);
    bind("secondary-shift-s", SaveAs, None, cx);
    bind("secondary-shift-p", CommandPalette, None, cx);
    bind("secondary-q", Quit, None, cx);

    cx.set_menus([
        Menu::new("DevelopMe").items([MenuItem::action("Esci", Quit)]),
        Menu::new("File").items([
            MenuItem::action("Nuovo", New),
            MenuItem::action("Apri…", Open),
            MenuItem::separator(),
            MenuItem::action("Salva", Save),
            MenuItem::action("Salva con nome…", SaveAs),
        ]),
        Menu::new("Modifica").items([
            MenuItem::action("Annulla", Undo),
            MenuItem::action("Ripeti", Redo),
            MenuItem::separator(),
            MenuItem::action("Taglia", Cut),
            MenuItem::action("Copia", Copy),
            MenuItem::action("Incolla", Paste),
            MenuItem::action("Seleziona tutto", SelectAll),
        ]),
        Menu::new("Vista").items([MenuItem::action("Palette dei comandi", CommandPalette)]),
    ]);
}
