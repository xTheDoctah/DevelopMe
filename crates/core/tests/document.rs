use std::fs;

use developme_core::{
    Document, EditError, EditKind, LineEnding, Movement, Selection, TextEdit, TokenKind,
};

fn type_text(document: &mut Document, text: &str) {
    for ch in text.chars() {
        document.insert(&ch.to_string(), EditKind::Typing);
    }
}

fn edit(range: std::ops::Range<usize>, text: &str) -> TextEdit {
    TextEdit {
        range,
        text: text.into(),
    }
}

#[test]
fn typing_undoes_word_by_word() {
    let mut document = Document::default();
    type_text(&mut document, "ciao mondo");
    assert!(document.undo());
    assert_eq!(document.text(), "ciao ");
    assert!(document.undo());
    assert_eq!(document.text(), "");
    assert!(!document.undo());
    document.redo();
    document.redo();
    assert_eq!(document.text(), "ciao mondo");
    assert_eq!(document.selection(), Selection::cursor(10));
}

#[test]
fn modified_flag_follows_undo_and_new_branches() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("a.txt");
    let mut document = Document::default();
    type_text(&mut document, "ab");
    document.save_to(&path).unwrap();
    assert!(!document.is_modified());
    type_text(&mut document, "c");
    assert!(document.is_modified());
    document.undo();
    assert!(!document.is_modified());
    document.undo();
    assert!(document.is_modified());
    // Un ramo nuovo con la stessa profondità non è il contenuto salvato.
    type_text(&mut document, "x");
    assert!(document.is_modified());
}

#[test]
fn composition_is_one_undo_step() {
    let mut document = Document::default();
    document.replace(0..0, "´", EditKind::Composing);
    document.replace(0..2, "é", EditKind::Composing);
    assert_eq!(document.text(), "é");
    document.undo();
    assert_eq!(document.text(), "");
}

#[test]
fn movement_respects_graphemes_and_lines() {
    let mut document = Document::new("a👨‍👩‍👧b\nx");
    document.move_cursor(Movement::Right, false);
    document.move_cursor(Movement::Right, false);
    assert_eq!(document.cursor_position(), (1, 3));
    document.delete(Movement::Left);
    assert_eq!(document.text(), "ab\nx");
    document.move_cursor(Movement::LineEnd, false);
    document.move_cursor(Movement::Right, false);
    assert_eq!(document.cursor_position(), (2, 1));
    document.move_cursor(Movement::Left, false);
    assert_eq!(document.cursor_position(), (1, 3));
}

#[test]
fn vertical_movement_remembers_column() {
    let mut document = Document::new("lunga riga\nab\nlunga riga");
    document.set_selection(Selection::cursor(6));
    document.move_cursor(Movement::Lines(1), false);
    assert_eq!(document.cursor_position(), (2, 3));
    document.move_cursor(Movement::Lines(1), false);
    assert_eq!(document.cursor_position(), (3, 7));
    document.move_cursor(Movement::Lines(1), false);
    assert_eq!(document.selection().head, document.len());
    document.move_cursor(Movement::Lines(-9), false);
    assert_eq!(document.selection().head, 0);
}

#[test]
fn word_movement_and_selection() {
    let mut document = Document::new("uno due  tre");
    document.move_cursor(Movement::WordRight, false);
    assert_eq!(document.selection().head, 3);
    document.move_cursor(Movement::WordRight, true);
    assert_eq!(document.selected_text(), " due");
    document.move_cursor(Movement::DocumentEnd, false);
    document.move_cursor(Movement::WordLeft, false);
    assert_eq!(document.selection().head, 9);
    document.select_word_at(5);
    assert_eq!(document.selected_text(), "due");
}

#[test]
fn newline_indent_and_outdent() {
    let mut document = Document::new("    a");
    document.move_cursor(Movement::DocumentEnd, false);
    document.newline();
    assert_eq!(document.text(), "    a\n    ");

    let mut document = Document::new("a\n\nb\nc");
    document.set_selection(Selection { anchor: 0, head: 5 });
    document.indent(4);
    assert_eq!(document.text(), "    a\n\n    b\nc");
    document.outdent(4);
    assert_eq!(document.text(), "a\n\nb\nc");
    document.undo();
    document.undo();
    assert_eq!(document.text(), "a\n\nb\nc");
}

#[test]
fn batch_edits_are_atomic_and_move_the_cursor() {
    let mut document = Document::new("uno due tre");
    document.set_selection(Selection::cursor(11));
    document
        .apply_edits(vec![edit(8..11, "3"), edit(0..3, "1")])
        .unwrap();
    assert_eq!(document.text(), "1 due 3");
    assert_eq!(document.selection().head, 7);
    document.undo();
    assert_eq!(document.text(), "uno due tre");
    document.redo();
    assert_eq!(document.text(), "1 due 3");

    let mut document = Document::new("è");
    assert_eq!(
        document.apply_edits(vec![edit(0..1, "x")]),
        Err(EditError::InvalidRange(0..1))
    );
    assert!(document.apply_edits(vec![edit(0..9, "x")]).is_err());
    let mut document = Document::new("abcd");
    assert_eq!(
        document.apply_edits(vec![edit(0..3, "x"), edit(2..4, "y")]),
        Err(EditError::Overlapping)
    );
    assert_eq!(document.text(), "abcd");
    assert!(!document.is_modified());
}

#[test]
fn utf16_offsets_round_trip() {
    let document = Document::new("aè😀b");
    for (offset, utf16) in [(0, 0), (1, 1), (3, 2), (7, 4), (8, 5)] {
        assert_eq!(document.to_utf16(offset), utf16);
        assert_eq!(document.from_utf16(utf16), offset);
    }
    assert_eq!(document.from_utf16(99), document.len());
}

#[test]
fn files_keep_their_line_endings() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("a.txt");
    for (contents, ending) in [
        ("a\r\nb\r\n", LineEnding::Crlf),
        ("a\nb\n", LineEnding::Lf),
        ("a\r\nb\n", LineEnding::Lf),
    ] {
        fs::write(&path, contents).unwrap();
        let mut document = Document::open(&path).unwrap();
        assert_eq!(document.line_ending(), ending);
        document.save_to(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), contents);
    }
    fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
    assert!(Document::open(&path).is_err());
}

#[cfg(unix)]
#[test]
fn saving_keeps_symlinks_and_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("script.sh");
    let link = directory.path().join("link");
    fs::write(&target, "a").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(&target, &link).unwrap();
    let mut document = Document::open(&link).unwrap();
    document.insert("b", EditKind::Typing);
    document.save_to(&link).unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&target).unwrap(), "ba");
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o755
    );

    fs::set_permissions(&target, fs::Permissions::from_mode(0o444)).unwrap();
    assert!(document.save_to(&link).is_err());
}

#[test]
fn line_operations() {
    let mut document = Document::new("uno\ndue\ntre");
    document.set_selection(Selection::cursor(5));
    document.duplicate();
    assert_eq!(document.text(), "uno\ndue\ndue\ntre");
    assert_eq!(document.cursor_position(), (3, 2));
    document.delete_lines();
    assert_eq!(document.text(), "uno\ndue\ntre");
    assert_eq!(document.cursor_position(), (3, 2));
    document.move_lines(false);
    assert_eq!(document.text(), "uno\ntre\ndue");
    assert_eq!(document.cursor_position(), (2, 2));
    document.move_lines(true);
    assert_eq!(document.text(), "uno\ndue\ntre");
    assert_eq!(document.cursor_position(), (3, 2));
    document.move_lines(true);
    document.delete_lines();
    assert_eq!(document.text(), "uno\ndue");
    document.undo();
    assert_eq!(document.text(), "uno\ndue\ntre");

    document.set_selection(Selection { anchor: 0, head: 3 });
    document.duplicate();
    assert_eq!(document.text(), "unouno\ndue\ntre");
    assert_eq!(document.selection(), Selection { anchor: 3, head: 6 });
    document.newline_below();
    assert_eq!(document.text(), "unouno\n\ndue\ntre");

    let mut document = Document::new("solo");
    document.delete_lines();
    document.delete_lines();
    assert_eq!(document.text(), "");
}

#[test]
fn reload_takes_external_changes_but_never_drops_edits() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("a.txt");
    fs::write(&path, "uno\ndue").unwrap();
    let mut document = Document::open(&path).unwrap();
    document.set_selection(Selection::cursor(7));
    assert!(!document.reload().unwrap());
    fs::write(&path, "tre").unwrap();
    assert!(document.reload().unwrap());
    assert_eq!(document.text(), "tre");
    assert_eq!(document.selection(), Selection::cursor(3));
    assert!(!document.is_modified());

    document.insert("!", EditKind::Typing);
    fs::write(&path, "altro").unwrap();
    assert!(!document.reload().unwrap());
    assert_eq!(document.text(), "tre!");
}

#[test]
fn external_changes_are_noticed() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("a.txt");
    let mut document = Document::new_at(&path);
    assert!(!document.changed_on_disk());
    fs::write(&path, "altri").unwrap();
    assert!(document.changed_on_disk());
    document.save_to(&path).unwrap();
    assert!(!document.changed_on_disk());
    fs::remove_file(&path).unwrap();
    assert!(document.changed_on_disk());
}

#[test]
fn logs_grow_only_from_the_end() {
    let mut log = Document::log();
    log.append("uno\n10%", 1000);
    log.append("\r100%\nfine", 1000);
    assert_eq!(log.text(), "uno\n100%\nfine");
    log.insert("x", EditKind::Typing);
    assert_eq!(log.text(), "uno\n100%\nfine");
    assert_eq!(log.selection(), Selection::cursor(log.len()));

    // Chi legge più su resta dov'è.
    log.set_selection(Selection::cursor(4));
    log.append("\naltro", 1000);
    assert_eq!(log.selection(), Selection::cursor(4));
    log.append("\nultima", 20);
    assert!(
        log.len() <= 20 && log.text().ends_with("ultima"),
        "{:?}",
        log.text()
    );
}

#[test]
fn highlighting_follows_edits_above_the_visible_lines() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("a.rs");
    std::fs::write(&path, "a\nb\nlet c;\n").unwrap();
    let mut document = Document::open(&path).unwrap();
    let kinds = |document: &Document| -> Vec<_> {
        let tokens = document.highlight(2..3).remove(0);
        tokens.into_iter().map(|token| token.kind).collect()
    };
    assert_eq!(kinds(&document), [TokenKind::Keyword]);
    document.replace(0..0, "/*", EditKind::Other);
    assert_eq!(kinds(&document), [TokenKind::Comment]);
    document.undo();
    assert_eq!(kinds(&document), [TokenKind::Keyword]);
    // Senza un tipo di file riconosciuto non si colora nulla.
    assert!(Document::new("let").highlight(0..1)[0].is_empty());
}

#[test]
fn saving_with_another_extension_changes_the_colors() {
    let directory = tempfile::tempdir().unwrap();
    let mut document = Document::new("`a\n`\nlet b");
    document.save_to(&directory.path().join("a.js")).unwrap();
    assert_eq!(document.highlight(1..3)[1][0].kind, TokenKind::Keyword);
    document.save_to(&directory.path().join("a.json")).unwrap();
    assert!(document.highlight(1..3)[1].is_empty());
}

#[test]
fn changes_are_reported_in_order() {
    let mut document = Document::new("abc");
    document.replace(1..2, "xy", EditKind::Other);
    document.undo();
    assert_eq!(document.take_changes(), [(1..2, 2), (1..3, 1)]);
    assert!(document.take_changes().is_empty());
    // Se nessuno le prende non si accumulano.
    for _ in 0..10_000 {
        document.insert("a", EditKind::Other);
    }
    assert!(document.take_changes().len() < 5_000);
    let mut log = Document::log();
    log.append("testo\r", 100);
    assert!(log.take_changes().is_empty());
}

/// Dove sono ora le righe seguite.
fn tracked(document: &Document) -> Vec<Option<usize>> {
    let lines = document.tracked_lines().iter();
    lines.map(|(_, line)| *line).collect()
}

#[test]
fn tracked_lines_follow_edits_and_undo() {
    let mut document = Document::new("a\n    b\nc\nd");
    document.track_lines([1, 3]);
    // Un a capo prima del testo della riga la spinge giù, dopo no.
    document.set_selection(Selection::cursor(6));
    document.newline();
    assert_eq!(document.text(), "a\n    \n    b\nc\nd");
    assert_eq!(tracked(&document), [Some(2), Some(4)]);
    document.undo();
    assert_eq!(tracked(&document), [Some(1), Some(3)]);
    document.newline_below();
    assert_eq!(tracked(&document), [Some(1), Some(4)]);
    document.undo();
    document.replace(0..0, "x\ny\n", EditKind::Other);
    assert_eq!(tracked(&document), [Some(3), Some(5)]);
    document.undo();
    document.redo();
    document.undo();
    // La riga sopra sparisce, poi si unisce a quella seguita.
    document.replace(0..2, "", EditKind::Other);
    assert_eq!(tracked(&document), [Some(0), Some(2)]);
    document.undo();
    document.replace(1..2, "", EditKind::Other);
    assert_eq!(tracked(&document), [Some(0), Some(2)]);
    document.undo();
    assert_eq!(tracked(&document), [Some(0), Some(3)]);
    assert_eq!(document.tracked_lines()[1].0, 3);
}

#[test]
fn tracked_lines_move_and_disappear() {
    let mut document = Document::new("a\nb\nc\nd");
    document.track_lines([1, 3]);
    document.set_selection(Selection::cursor(2));
    document.move_lines(false);
    assert_eq!(document.text(), "b\na\nc\nd");
    assert_eq!(tracked(&document), [Some(0), Some(3)]);
    document.undo();
    document.move_lines(true);
    assert_eq!(tracked(&document), [Some(2), Some(3)]);
    document.undo();
    document.duplicate();
    assert_eq!(tracked(&document), [Some(1), Some(4)]);
    document.undo();
    document.set_selection(Selection::cursor(document.len()));
    document.delete_lines();
    assert_eq!(document.text(), "a\nb\nc");
    assert_eq!(tracked(&document), [Some(1), None]);
    document.set_selection(Selection::cursor(2));
    document.delete_lines();
    assert_eq!(document.text(), "a\nc");
    assert_eq!(tracked(&document), [None, None]);
}

#[test]
fn deleted_lines_come_back_with_undo() {
    let mut document = Document::new("a\nb\nc\nd");
    document.track_lines([2]);
    // Un solo passo, con altre modifiche prima e dopo quella che la elimina.
    let edits = [edit(0..0, "x\ny\n"), edit(4..6, ""), edit(7..7, "\nz")];
    document.apply_edits(edits.into()).unwrap();
    assert_eq!(document.text(), "x\ny\na\nb\nd\nz");
    let [(2, id)] = document.lost_lines() else {
        panic!("{:?}", document.lost_lines());
    };
    let id = *id;
    document.track_lines([]);
    document.undo();
    assert_eq!(document.restored_lines(), [(id, 2)]);

    // Ripetere la elimina di nuovo, se nel frattempo la si segue.
    document.track_lines([2]);
    document.redo();
    let [(2, again)] = document.lost_lines() else {
        panic!("{:?}", document.lost_lines());
    };
    let again = *again;
    document.track_lines([]);
    document.undo();
    assert_eq!(document.restored_lines(), [(again, 2)]);
    document.track_lines([]);
    document.redo();
    document.undo();
    assert!(document.restored_lines().is_empty(), "non la seguiva più");

    // Una riga che c'è solo grazie a una modifica annullata.
    document.insert("nuova\n", EditKind::Other);
    document.track_lines([0]);
    document.undo();
    let id = document.lost_lines()[0].1;
    document.track_lines([]);
    document.redo();
    assert_eq!(document.restored_lines(), [(id, 0)]);
}

#[test]
fn discarding_goes_back_to_the_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("a.txt");
    fs::write(&path, "uno\ndue\ntre\n").unwrap();
    let mut document = Document::open(&path).unwrap();
    document.track_lines([1, 2]);
    document.replace(4..8, "", EditKind::Other);
    document.replace(0..0, "zero\n", EditKind::Other);
    assert_eq!(tracked(&document), [None, Some(2)]);
    document.discard_changes().unwrap();
    assert!(!document.is_modified());
    assert_eq!(document.text(), "uno\ndue\ntre\n");
    assert_eq!(tracked(&document), [None, Some(2)]);
    assert_eq!(document.restored_lines()[0].1, 1);

    // Il punto salvato sta tra i passi annullati, ancora raggiungibile o no.
    document.track_lines([2]);
    document.replace(0..0, "zero\n", EditKind::Other);
    document.save_to(&path).unwrap();
    document.undo();
    document.discard_changes().unwrap();
    assert_eq!(document.text(), "zero\nuno\ndue\ntre\n");
    assert_eq!(tracked(&document), [Some(3)]);
    document.undo();
    document.replace(0..0, "altro\nancora\n", EditKind::Other);
    document.discard_changes().unwrap();
    assert_eq!(document.text(), "zero\nuno\ndue\ntre\n");
    assert_eq!(tracked(&document), [Some(3)]);
    assert!(!document.is_modified());

    // Intanto un altro programma ha cambiato il file.
    document.replace(0..5, "", EditKind::Other);
    fs::write(&path, "a\nb\nzero\nuno\ndue\ntre\n").unwrap();
    document.discard_changes().unwrap();
    assert_eq!(tracked(&document), [Some(5)]);
}

#[test]
fn tracked_lines_survive_a_reload() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("a.txt");
    fs::write(&path, "uno\ndue\ntre\nquattro\n").unwrap();
    let mut document = Document::open(&path).unwrap();
    document.track_lines([0, 2, 3]);
    fs::write(&path, "zero\nuno\n  tre\nfine\nquattro\n").unwrap();
    assert!(document.reload().unwrap());
    assert_eq!(tracked(&document), [Some(1), Some(2), Some(4)]);
}
