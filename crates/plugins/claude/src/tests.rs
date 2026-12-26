use std::fs;

use super::*;

/// Un messaggio già mandato, in un progetto temporaneo con `a.rs`.
fn started() -> (tempfile::TempDir, Claude) {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("a.rs"), "vecchio\n").unwrap();
    let claude = Claude {
        project: Some(folder.path().to_owned()),
        running: true,
        busy: true,
        ..Claude::default()
    };
    (folder, claude)
}

fn receive(claude: &mut Claude, messages: &[Value]) -> Vec<Action> {
    let lines = messages.iter().map(Value::to_string).collect();
    let document = DocumentSnapshot {
        path: None,
        text: String::new(),
        selection: 0..0,
        project: claude.project.clone(),
        unsaved_files: 0,
    };
    claude
        .on_response(PROCESS, Response::Lines(lines), &document)
        .unwrap()
}

fn written(actions: &[Action]) -> Vec<Value> {
    let texts = actions.iter().filter_map(|action| match action {
        Action::WriteProcess { text, .. } => Some(serde_json::from_str(text).unwrap()),
        _ => None,
    });
    texts.collect()
}

fn shown(claude: &Claude) -> PanelContent {
    match claude.panel() {
        Action::SetPanel { content, .. } => content,
        _ => unreachable!(),
    }
}

fn edit(claude: &Claude, id: &str, file: &str) -> Value {
    let path = claude.project.as_ref().unwrap().join(file);
    json!({"type": "control_request", "request_id": id, "request": {"subtype": "can_use_tool",
        "tool_name": "Edit",
        "input": {"file_path": path, "old_string": "vecchio", "new_string": "nuovo"}}})
}

#[test]
fn answers_arrive_in_pieces_and_only_once() {
    let (_folder, mut claude) = started();
    let event = |event: Value| json!({"type": "stream_event", "event": event});
    let actions = receive(
        &mut claude,
        &[
            json!({"type": "system", "subtype": "init", "session_id": "s1"}),
            event(json!({"type": "message_start", "message": {"id": "m1"}})),
            event(json!({"type": "content_block_start", "content_block": {"type": "text"}})),
            event(json!({"type": "content_block_delta", "delta": {"text": "Cia"}})),
            event(json!({"type": "content_block_delta", "delta": {"text": "o"}})),
            json!({"type": "assistant", "message":
                {"id": "m1", "content": [{"type": "text", "text": "Ciao"}]}}),
            event(json!({"type": "content_block_stop"})),
            json!({"type": "result", "subtype": "success", "is_error": false, "result": "Ciao"}),
        ],
    );
    assert_eq!(claude.entries.len(), 1);
    assert_eq!(claude.entries[0].text, "Ciao");
    assert!(!claude.busy);
    assert!(actions.contains(&Action::RefreshProject));
    // Alla prossima partenza riprende da qui.
    assert_eq!(claude.session.as_deref(), Some("s1"));
}

#[test]
fn an_error_is_shown_once() {
    let (_folder, mut claude) = started();
    let text = "Not logged in · Please run /login";
    receive(
        &mut claude,
        &[
            json!({"type": "assistant", "message":
                {"id": "x", "content": [{"type": "text", "text": text}]}}),
            json!({"type": "result", "subtype": "success", "is_error": true, "result": text}),
        ],
    );
    assert_eq!(claude.entries.len(), 1);
    assert_eq!(claude.entries[0].kind, ChatKind::Error);
}

#[test]
fn edits_wait_for_permission_and_are_recorded_first() {
    let (folder, mut claude) = started();
    let request = edit(&claude, "1", "a.rs");
    let actions = receive(&mut claude, &[request]);
    assert!(written(&actions).is_empty(), "non risponde da solo");
    let question = shown(&claude).chat.unwrap().entries.pop().unwrap();
    assert_eq!(question.kind, ChatKind::Question);
    assert!(question.text.contains("-vecchio\n+nuovo"));

    let actions = claude.answer("allow-edits");
    let Action::RecordHistory { paths, .. } = &actions[0] else {
        panic!("{actions:?}");
    };
    assert_eq!(paths[0], folder.path().join("a.rs"));
    let answer = &written(&actions)[0]["response"];
    assert_eq!(answer["request_id"], "1");
    assert_eq!(answer["response"]["behavior"], "allow");
    assert_eq!(answer["response"]["updatedInput"]["new_string"], "nuovo");

    // Da qui le modifiche normali passano, le altre no.
    let request = edit(&claude, "2", "nuovo/b.rs");
    assert_eq!(written(&receive(&mut claude, &[request])).len(), 1);
    for file in [".git/hooks/pre-commit", ".devme", "../fuori.rs"] {
        let request = edit(&claude, "3", file);
        assert!(written(&receive(&mut claude, &[request])).is_empty());
        let answer = &written(&claude.answer("deny"))[0]["response"]["response"];
        assert_eq!(answer["behavior"], "deny");
    }
}

#[test]
fn cancelled_requests_disappear() {
    let (_folder, mut claude) = started();
    let request = edit(&claude, "1", "a.rs");
    let cancel = json!({"type": "control_cancel_request", "request_id": "1"});
    receive(&mut claude, &[request, cancel]);
    assert!(claude.requests.is_empty());
    let unknown = json!({"type": "control_request", "request_id": "9",
        "request": {"subtype": "altro"}});
    let answers = written(&receive(&mut claude, &[unknown]));
    assert_eq!(answers[0]["response"]["subtype"], "error");
}

#[test]
fn stopping_asks_first_and_then_closes() {
    let (_folder, mut claude) = started();
    let actions = claude.stop();
    assert_eq!(written(&actions)[0]["request"]["subtype"], "interrupt");
    let actions = claude.stop();
    assert!(actions.contains(&Action::StopProcess(PROCESS.into())));
    assert!(!claude.busy && !claude.running);
}

#[test]
fn a_configured_project_must_be_trusted() {
    let (folder, mut claude) = started();
    (claude.running, claude.busy) = (false, false);
    fs::write(folder.path().join(".mcp.json"), "{}").unwrap();
    let document = DocumentSnapshot {
        path: Some(folder.path().join("a.rs")),
        text: "uno\ndue\ntre\n".into(),
        selection: 4..8,
        project: claude.project.clone(),
        unsaved_files: 0,
    };
    let actions = claude.send("Spiega", &document).unwrap();
    assert!(!claude.running && written(&actions).is_empty());
    assert_eq!(claude.entries[0].title, "a.rs:2-2");
    let content = claude.waiting.as_ref().unwrap()["message"]["content"].clone();
    assert!(content.as_str().unwrap().contains("```\ndue\n```"));
    claude.trusted = Some(false);
    if let Ok(process) = claude.process() {
        assert!(process.arguments.contains(&"--strict-mcp-config".into()));
    }
}

#[test]
fn tasks_are_refused_while_working() {
    let (folder, mut claude) = started();
    let document = DocumentSnapshot {
        path: Some(folder.path().join("a.rs")),
        text: "vecchio\n".into(),
        selection: 0..0,
        project: claude.project.clone(),
        unsaved_files: 0,
    };
    assert!(claude.on_task("Fai", &document).is_err());
    assert!(claude.entries.is_empty());
    claude.busy = false;
    let actions = claude.on_task("Fai", &document).unwrap();
    // Il file aperto non c'entra.
    assert_eq!(written(&actions)[0]["message"]["content"], "Fai");
    assert!(actions.contains(&Action::ShowPanel(PANEL.into())));
    assert!(claude.busy);
}
