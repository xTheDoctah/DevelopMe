use std::fs;

use serde_json::{Value, json};

use super::*;

fn started() -> (tempfile::TempDir, LocalModel) {
    let folder = tempfile::tempdir().unwrap();
    fs::create_dir(folder.path().join("src")).unwrap();
    fs::write(folder.path().join("src/a.rs"), "fn uno() {}\nfn due() {}\n").unwrap();
    let model = LocalModel {
        project: Some(folder.path().to_owned()),
        model: Some(Model {
            name: "prova".into(),
            server: &SERVERS[1],
            tools: true,
            insert: true,
        }),
        messages: vec![Message::User("fai".into())],
        busy: true,
        answer: Some(Answer::default()),
        ..LocalModel::default()
    };
    (folder, model)
}

fn respond(model: &mut LocalModel, callback: &str, response: Response) -> Vec<Action> {
    let document = DocumentSnapshot {
        path: None,
        text: String::new(),
        selection: 0..0,
        project: model.project.clone(),
        unsaved_files: 0,
    };
    model.on_response(callback, response, &document).unwrap()
}

const OK: ProcessOutput = ProcessOutput {
    success: true,
    stdout: String::new(),
    stderr: String::new(),
};

/// Il modello, come farebbe Ollama, chiede uno strumento.
fn ask_tool(model: &mut LocalModel, name: &str, arguments: Value) -> Vec<Action> {
    model.answer = Some(Answer::default());
    let line = json!({"message": {"content": "",
        "tool_calls": [{"function": {"name": name, "arguments": arguments}}]}});
    respond(model, ANSWER, Response::Lines(vec![line.to_string()]));
    respond(model, ANSWER, Response::Process(OK))
}

fn last_result(model: &LocalModel) -> &str {
    match model.messages.last() {
        Some(Message::Tool { result, .. }) => result,
        other => panic!("{other:?}"),
    }
}

/// Il corpo della richiesta, se le azioni ne contengono una.
fn request(actions: &[Action]) -> Option<Value> {
    actions.iter().find_map(|action| match action {
        Action::StartProcess(process) if process.callback == ANSWER => {
            serde_json::from_str(&process.input).ok()
        }
        _ => None,
    })
}

#[test]
fn reading_needs_no_permission() {
    let (_folder, mut model) = started();
    let actions = ask_tool(&mut model, "read_file", json!({"path": "src/a.rs"}));
    let body = request(&actions).expect("il risultato torna subito al modello");
    let last = body["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(last["role"], "tool");
    assert_eq!(last["tool_name"], "read_file");
    assert!(last["content"].as_str().unwrap().contains("fn due"));
    assert_eq!(body["options"]["num_ctx"], 16_384);

    ask_tool(&mut model, "search", json!({"text": "DUE"}));
    assert_eq!(last_result(&model), "src/a.rs:2: fn due() {}");
    ask_tool(&mut model, "list_files", json!({}));
    assert_eq!(last_result(&model), "src/a.rs");
    for path in ["../fuori", "/etc/passwd"] {
        ask_tool(&mut model, "read_file", json!({"path": path}));
        assert!(last_result(&model).contains("outside the project"));
    }
    ask_tool(&mut model, "inventato", json!({}));
    assert!(last_result(&model).starts_with("Error: there is no tool"));
}

#[test]
fn edits_wait_for_permission() {
    let (folder, mut model) = started();
    let edit = json!({"path": "src/a.rs", "old": "fn uno() {}", "new": "fn tre() {}"});
    let actions = ask_tool(&mut model, "edit_file", edit.clone());
    assert!(request(&actions).is_none() && model.question.is_some());

    let actions = model.permission("allow-edits");
    let Action::WriteFile { path, text, .. } = &actions[0] else {
        panic!("{actions:?}");
    };
    assert!(path.ends_with("src/a.rs"));
    assert_eq!(text, "fn tre() {}\nfn due() {}\n");
    assert!(request(&respond(&mut model, WRITE, Response::Process(OK))).is_some());

    // Ora le altre modifiche passano, i comandi e i file nascosti no.
    let actions = ask_tool(&mut model, "edit_file", edit);
    assert!(matches!(actions[0], Action::WriteFile { .. }));
    respond(&mut model, WRITE, Response::Process(OK));
    let hidden = json!({"path": ".git/config", "content": "x"});
    ask_tool(&mut model, "write_file", hidden);
    assert!(model.question.is_some());
    model.permission("deny");
    assert!(last_result(&model).contains("declined"));
    ask_tool(&mut model, "run_command", json!({"command": "ls"}));
    assert!(model.question.is_some());
    assert!(!folder.path().join(".git").exists());
}

#[test]
fn a_wrong_edit_is_explained_to_the_model() {
    let (_folder, mut model) = started();
    for (old, expected) in [("manca", "not found"), ("fn", "occurs 2 times")] {
        let edit = json!({"path": "src/a.rs", "old": old, "new": "x"});
        assert!(request(&ask_tool(&mut model, "edit_file", edit)).is_some());
        assert!(last_result(&model).contains(expected));
    }
}

#[test]
fn commands_run_and_can_be_stopped() {
    let (_folder, mut model) = started();
    ask_tool(&mut model, "run_command", json!({"command": "make"}));
    let actions = model.permission("allow");
    assert!(matches!(&actions[0], Action::StartProcess(process) if process.callback == COMMAND));
    respond(&mut model, COMMAND, Response::Lines(vec!["compilo".into()]));
    let failed = ProcessOutput {
        success: false,
        stderr: "errore".into(),
        ..OK
    };
    respond(&mut model, COMMAND, Response::Process(failed));
    assert_eq!(
        last_result(&model),
        "Exit status: failed\ncompilo\n\nerrore"
    );

    ask_tool(&mut model, "run_command", json!({"command": "make"}));
    let actions = model.stop();
    assert!(actions.contains(&Action::StopProcess(COMMAND.into())));
    assert!(last_result(&model).contains("stopped"));
    assert!(!model.busy && model.question.is_none());
}

#[test]
fn pieces_from_an_openai_server_are_joined() {
    let mut answer = Answer::default();
    let call = |call: Value| format!("data: {}", json!({"choices": [{"delta": call}]}));
    answer.receive(&call(json!({"reasoning": "mmh"})));
    assert!(answer.thinking);
    answer.receive(&call(json!({"content": "<think>x</think> Leggo"})));
    answer.receive("");
    answer.receive(&call(json!({"tool_calls": [{"index": 0, "id": "c7",
        "function": {"name": "read_file", "arguments": "{\"path\":"}}]})));
    answer.receive(&call(json!({"tool_calls": [{"index": 0,
        "function": {"arguments": "\"a\"}"}}]})));
    answer.receive("data: [DONE]");
    assert_eq!(answer.error(&OK), None);
    let (text, calls) = answer.finish();
    assert_eq!(text, "Leggo");
    assert_eq!((calls.len(), calls[0].id.as_str()), (1, "c7"));
    assert_eq!(calls[0].values(), json!({"path": "a"}));
}

#[test]
fn a_model_without_tools_still_answers() {
    let (_folder, mut model) = started();
    let error = json!({"error": "\"prova\" does not support tools"}).to_string();
    respond(&mut model, ANSWER, Response::Lines(vec![error]));
    let body = request(&respond(&mut model, ANSWER, Response::Process(OK))).unwrap();
    assert!(body.get("tools").is_none());
}

#[test]
fn old_results_are_forgotten_before_questions() {
    let (_folder, mut model) = started();
    model.messages.clear();
    for number in 0..10 {
        model
            .messages
            .push(Message::User(format!("domanda {number}")));
        let call = Call::default();
        let result = "x".repeat(9000);
        model.messages.push(Message::Tool { call, result });
    }
    let body = request(&model.ask()).unwrap();
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 21, "le domande restano tutte");
    assert!(body.to_string().len() < 45_000);
    assert!(messages[20]["content"].as_str().unwrap().len() == 9000);
}

#[test]
fn models_come_from_both_servers() {
    let (_folder, mut model) = started();
    model.model = None;
    assert_eq!(model.search().len(), 2);
    let list = |text: Value| ProcessOutput {
        stdout: text.to_string(),
        ..OK
    };
    let studio = list(json!({"data": [{"id": "gpt-oss"}, {"id": "nomic-embed"}]}));
    respond(&mut model, "models:0", Response::Process(studio));
    respond(
        &mut model,
        "models:1",
        Response::Process(list(json!({"models": [{"name": "qwen"}]}))),
    );
    let names: Vec<_> = model.models.iter().map(Model::key).collect();
    assert_eq!(names, ["LM Studio/gpt-oss", "Ollama/qwen"]);
    assert_eq!(model.model.unwrap().name, "gpt-oss");
}

#[test]
fn code_is_completed_only_by_the_chosen_model() {
    let mut model = LocalModel::default();
    assert!(!model.wants_typing());
    model.searching = 1;
    model.choosing = Some(Purpose::Fill);
    let list = json!({"models": [
        {"name": "chat", "capabilities": ["completion", "tools"]},
        {"name": "coder", "capabilities": ["completion", "insert"]}]});
    let output = ProcessOutput {
        stdout: list.to_string(),
        ..OK
    };
    let actions = respond(&mut model, "models:1", Response::Process(output));
    let Some(Action::Choose { choices, .. }) = actions.last() else {
        panic!("{actions:?}");
    };
    let values: Vec<_> = choices.iter().map(|choice| choice.value.as_str()).collect();
    assert_eq!(values, ["", "coder"]);
    respond(&mut model, FILL_CHOICE, Response::Text("coder".into()));

    let mut document = DocumentSnapshot {
        path: None,
        text: "let è = \n}".into(),
        selection: 9..9,
        project: None,
        unsaved_files: 0,
    };
    let actions = model.on_typing(&document).unwrap();
    let [Action::StartProcess(process)] = &actions[..] else {
        panic!("{actions:?}");
    };
    let body: Value = serde_json::from_str(&process.input).unwrap();
    assert_eq!(
        (&body["model"], &body["prompt"]),
        (&json!("coder"), &json!("let è = "))
    );
    assert_eq!(body["suffix"], "\n}");
    // Se serve anche alla conversazione usa lo stesso contesto, o Ollama lo ricaricherebbe.
    assert_eq!(body["options"]["num_ctx"], 4_096);
    model.model = None;
    model.preferred = Some("Ollama/coder".into());
    let actions = model.on_typing(&document).unwrap();
    let [Action::StartProcess(process)] = &actions[..] else {
        panic!("{actions:?}");
    };
    let body: Value = serde_json::from_str(&process.input).unwrap();
    assert_eq!(body["options"]["num_ctx"], 16_384);
    let answer = json!({"response": "1;\n}"}).to_string();
    let actions = respond(&mut model, FILL, Response::Lines(vec![answer]));
    assert_eq!(actions, [Action::Suggest("1;".into())]);

    // In mezzo a una riga non c'è posto.
    document.selection = 4..4;
    let actions = model.on_typing(&document).unwrap();
    assert_eq!(actions, [Action::StopProcess(FILL.into())]);

    let error = json!({"error": "does not support insert"}).to_string();
    respond(&mut model, FILL, Response::Lines(vec![error]));
    assert!(!model.wants_typing());
}

#[test]
fn tools_written_in_the_text_are_used() {
    let (_folder, mut model) = started();
    let edit = json!({"name": "edit_file", "arguments":
        {"path": "src/a.rs", "old": "fn uno() {}", "new": "fn tre() {}"}});
    let line = json!({"message": {"content": format!("Correggo.\n```json\n{edit}\n```")}});
    respond(&mut model, ANSWER, Response::Lines(vec![line.to_string()]));
    respond(&mut model, ANSWER, Response::Process(OK));
    assert_eq!(model.entries.last().unwrap().text, "Correggo.");
    assert!(model.question.is_some(), "serve comunque il permesso");

    let two = r#"<tool_call>{"name": "list_files", "arguments": {}}</tool_call>
        <tool_call>{"name": "read_file", "arguments": {"path": "a"}}</tool_call>"#;
    let (text, calls) = tools::written_in(two);
    let names: Vec<_> = calls.iter().map(|call| call.name.as_str()).collect();
    assert_eq!(
        (text.as_str(), &names[..]),
        ("", &["list_files", "read_file"][..])
    );

    // Il codice e gli altri JSON restano testo.
    for text in [
        "fn a() { b }",
        r#"{"name": "statistiche", "arguments": {}}"#,
        r#"{"name": "read_file"}"#,
    ] {
        assert_eq!(tools::written_in(text), (text.into(), Vec::new()));
    }
    assert!(tools::may_be_written("```json\n{\n  \"na") && tools::may_be_written(two));
    assert!(!tools::may_be_written("{\"versione\"") && !tools::may_be_written("Ecco"));
}

#[test]
fn a_task_waits_for_the_list_of_models() {
    let (_folder, mut model) = started();
    let document = DocumentSnapshot {
        path: None,
        text: String::new(),
        selection: 0..0,
        project: model.project.clone(),
        unsaved_files: 0,
    };
    assert!(model.on_task("Fai", &document).is_err(), "sta lavorando");
    model.busy = false;
    let chosen = model.model.take();
    let actions = model.on_task("Fai", &document).unwrap();
    assert!(request(&actions).is_none());
    assert!(model.on_task("Altro", &document).is_err());

    model.searching = 1;
    model.model = chosen;
    assert!(request(&model.found(usize::MAX, &OK)).is_some());
    assert_eq!(model.messages.last(), Some(&Message::User("Fai".into())));

    // Senza modelli lo dice nella conversazione.
    (model.busy, model.model) = (false, None);
    model.on_task("Fai", &document).unwrap();
    model.searching = 1;
    model.found(usize::MAX, &OK);
    assert_eq!(model.entries.last().unwrap().kind, ChatKind::Error);
    assert!(!model.busy && model.task.is_none());
}
