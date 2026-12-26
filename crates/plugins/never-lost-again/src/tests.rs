use std::fs;

use super::*;

const TEXT: &str = "# Progetto\r\n\r\n## Accesso\r\n- [x] Modulo\r\n- [ ] Verifica è\r\n  \
    Con la posta.\r\n\r\n  - [ ] Test\r\n- normale\r\n```\r\n- [ ] esempio\r\n```\r\n## Altro\r\n\
    1. [~] Icone\r\n* [ ] Test\r\n- [link](x)\r\n- [ ]\r\n";

fn project(text: Option<&str>) -> (tempfile::TempDir, NeverLostAgain, DocumentSnapshot) {
    let folder = tempfile::tempdir().unwrap();
    if let Some(text) = text {
        fs::write(folder.path().join(FILE), text).unwrap();
    }
    let document = DocumentSnapshot {
        path: None,
        text: String::new(),
        selection: 0..0,
        project: Some(folder.path().to_owned()),
        unsaved_files: 0,
    };
    (folder, NeverLostAgain::default(), document)
}

fn shown(actions: &[Action]) -> &PanelContent {
    let content = actions.iter().find_map(|action| match action {
        Action::SetPanel { content, .. } => Some(content),
        _ => None,
    });
    content.expect("manca il pannello")
}

fn answer(success: bool) -> Response {
    Response::Process(ProcessOutput {
        success,
        stderr: "occupato".into(),
        ..ProcessOutput::default()
    })
}

#[test]
fn items_are_read_with_section_state_and_details() {
    let items = todo::parse(TEXT);
    let read: Vec<_> = (items.iter())
        .map(|item| (item.key.as_str(), item.section.as_str(), item.state))
        .collect();
    let expected = [
        ("0:Modulo", "Accesso", State::Done),
        ("0:Verifica è", "Accesso", State::Todo),
        ("0:Test", "Accesso", State::Todo),
        ("0:Icone", "Altro", State::Doing),
        ("1:Test", "Altro", State::Todo),
    ];
    assert_eq!(read, expected);
    let block = &TEXT[items[1].block.clone()];
    assert!(block.contains("Con la posta") && block.ends_with("- [ ] Test\r\n"));
    let marked = todo::mark(TEXT, &items[4], State::Doing);
    assert_eq!(marked, TEXT.replace("* [ ] Test", "* [~] Test"));
}

#[test]
fn the_dashboard_counts_every_state() {
    let (_folder, mut plugin, document) = project(Some(TEXT));
    let actions = plugin
        .on_panel(PANEL, PanelEvent::Shown, &document)
        .unwrap();
    assert_eq!(actions[0], Action::SetStatus(Some("TODO 1/5".into())));
    let content = shown(&actions);
    let summary = content.summary.as_ref().unwrap();
    assert_eq!(summary.title, "Completato 20% · 1 di 5");
    let counts: Vec<_> = summary.parts.iter().map(|part| part.count).collect();
    assert_eq!(counts, [1, 1, 3]);
    // Prima ciò che è in corso, in fondo ciò che è fatto.
    assert_eq!(content.rows[0].title, "Icone");
    assert_eq!(content.rows[4].title, "Modulo");
}

#[test]
fn a_click_assigns_the_item_and_marks_it_once_accepted() {
    let (folder, mut plugin, document) = project(Some(TEXT));
    let click = PanelEvent::RowActivated("0:Verifica è".into());
    let actions = plugin.on_panel(PANEL, click, &document).unwrap();
    let [
        Action::Assign {
            assistant,
            text,
            callback,
        },
    ] = &actions[..]
    else {
        panic!("{actions:?}");
    };
    assert_eq!(assistant, "claude");
    assert!(text.contains("Con la posta") && !text.contains("Icone"));

    let refused = plugin.on_response(callback, answer(false), &document);
    assert_eq!(refused, Err("occupato".into()));

    // Intanto la voce si è spostata.
    let moved = format!("- [ ] Prima\n{TEXT}");
    fs::write(folder.path().join(FILE), &moved).unwrap();
    let actions = plugin
        .on_response(callback, answer(true), &document)
        .unwrap();
    let [Action::WriteFile { text, .. }] = &actions[..] else {
        panic!("{actions:?}");
    };
    assert_eq!(*text, moved.replace("[ ] Verifica", "[~] Verifica"));
}

#[test]
fn done_items_ask_before_starting_again() {
    let (_folder, mut plugin, document) = project(Some(TEXT));
    let click = PanelEvent::RowActivated("0:Modulo".into());
    let actions = plugin.on_panel(PANEL, click, &document).unwrap();
    let [Action::Choose { callback, .. }] = &actions[..] else {
        panic!("{actions:?}");
    };
    let confirmed = Response::Text("again".into());
    let actions = plugin.on_response(callback, confirmed, &document).unwrap();
    assert!(matches!(&actions[..], [Action::Assign { .. }]));
}

#[test]
fn a_missing_file_can_be_generated_by_the_chosen_assistant() {
    let (_folder, mut plugin, document) = project(None);
    let actions = plugin
        .on_panel(PANEL, PanelEvent::Shown, &document)
        .unwrap();
    let content = shown(&actions);
    assert!(content.summary.is_none() && content.empty.contains("non ha ancora"));
    let chosen = Response::Text("local-model".into());
    plugin.on_response(ASSISTANT, chosen, &document).unwrap();
    let press = PanelEvent::ButtonPressed {
        button: "generate".into(),
        input: "Un negozio".into(),
        checked: Vec::new(),
    };
    let actions = plugin.on_panel(PANEL, press, &document).unwrap();
    let [
        Action::Assign {
            assistant, text, ..
        },
    ] = &actions[..]
    else {
        panic!("{actions:?}");
    };
    assert_eq!(assistant, "local-model");
    assert!(text.contains("crea `TODO.md`") && text.contains("Un negozio"));
}
