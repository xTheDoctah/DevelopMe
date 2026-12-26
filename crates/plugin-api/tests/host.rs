use developme_plugin_api::*;

struct Fake {
    id: &'static str,
    api_version: u32,
    commands: Vec<&'static str>,
}

fn fake(id: &'static str) -> Fake {
    Fake {
        id,
        api_version: API_VERSION,
        commands: vec!["go"],
    }
}

impl Plugin for Fake {
    fn manifest(&self) -> Manifest {
        Manifest {
            api_version: self.api_version,
            id: self.id.into(),
            name: self.id.to_uppercase(),
            version: "1.0.0".into(),
            menu: false,
            panels: Vec::new(),
            commands: self
                .commands
                .iter()
                .map(|id| Command {
                    id: (*id).into(),
                    title: (*id).into(),
                    default_keys: None,
                    for_files: false,
                })
                .collect(),
        }
    }

    fn run_command(&mut self, _: &str, _: &DocumentSnapshot) -> Result<Vec<Action>, String> {
        Err("rotto".into())
    }

    fn on_event(&mut self, _: Event, document: &DocumentSnapshot) -> Result<Vec<Action>, String> {
        let end = document.text.len();
        Ok(vec![Action::Edit {
            range: end..end,
            text: self.id.into(),
        }])
    }
}

fn snapshot(text: &str) -> DocumentSnapshot {
    DocumentSnapshot {
        path: None,
        text: text.into(),
        selection: 0..0,
        project: None,
        unsaved_files: 0,
    }
}

#[test]
fn registration_rejects_incompatible_or_duplicate_plugins() {
    let mut host = PluginHost::default();
    host.register(Box::new(fake("a"))).unwrap();
    assert!(matches!(
        host.register(Box::new(fake("a"))),
        Err(RegisterError::DuplicatePlugin(_))
    ));
    assert!(matches!(
        host.register(Box::new(Fake {
            api_version: API_VERSION + 1,
            ..fake("b")
        })),
        Err(RegisterError::IncompatibleApi { .. })
    ));
    assert!(matches!(
        host.register(Box::new(Fake {
            commands: vec!["x", "x"],
            ..fake("c")
        })),
        Err(RegisterError::DuplicateCommand { .. })
    ));
    assert_eq!(host.commands().count(), 1);
}

#[test]
fn command_errors_name_the_plugin() {
    let mut host = PluginHost::default();
    host.register(Box::new(fake("a"))).unwrap();
    assert_eq!(
        host.run_command("a", "go", &snapshot("")),
        Err("A: rotto".into())
    );
    assert!(host.run_command("a", "manca", &snapshot("")).is_err());
    assert!(host.run_command("z", "go", &snapshot("")).is_err());
}

#[test]
fn each_plugin_sees_the_previous_edits() {
    let mut host = PluginHost::default();
    host.register(Box::new(fake("a"))).unwrap();
    host.register(Box::new(fake("b"))).unwrap();
    let mut text = String::from("-");
    host.emit(Event::DocumentWillSave, snapshot("-"), |_, actions| {
        for action in actions.unwrap() {
            if let Action::Edit { range, text: new } = action {
                text.replace_range(range, &new);
            }
        }
        snapshot(&text)
    });
    assert_eq!(text, "-ab");
}

#[test]
fn boundary_types_survive_serialization() {
    let action = Action::Edit {
        range: 1..3,
        text: "è".into(),
    };
    let json = serde_json::to_string(&action).unwrap();
    assert_eq!(serde_json::from_str::<Action>(&json).unwrap(), action);
    let manifest = fake("a").manifest();
    let json = serde_json::to_string(&manifest).unwrap();
    assert_eq!(serde_json::from_str::<Manifest>(&json).unwrap(), manifest);
}
