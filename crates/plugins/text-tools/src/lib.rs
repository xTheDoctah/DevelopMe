//! Plugin di esempio incluso nell'editor. Usa solo l'API pubblica.

use std::ops::Range;

use developme_plugin_api::{API_VERSION, Action, Command, DocumentSnapshot, Manifest, Plugin};

pub struct TextTools;

impl Plugin for TextTools {
    fn manifest(&self) -> Manifest {
        let command = |id: &str, title: &str| Command {
            id: id.into(),
            title: title.into(),
            default_keys: None,
            for_files: false,
        };
        Manifest {
            api_version: API_VERSION,
            id: "text-tools".into(),
            name: "Strumenti testo".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            menu: false,
            panels: Vec::new(),
            commands: vec![
                command("uppercase", "Selezione in maiuscolo"),
                command("lowercase", "Selezione in minuscolo"),
                command("sort-lines", "Ordina righe"),
                command("trim-trailing", "Rimuovi spazi a fine riga"),
            ],
        }
    }

    fn run_command(
        &mut self,
        command: &str,
        document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        match command {
            "uppercase" => replace_selection(document, str::to_uppercase),
            "lowercase" => replace_selection(document, str::to_lowercase),
            "sort-lines" => Ok(sort_lines(document)),
            "trim-trailing" => Ok(trim_trailing(&document.text)),
            _ => Err(format!("comando sconosciuto: {command}")),
        }
    }
}

fn replace_selection(
    document: &DocumentSnapshot,
    transform: impl Fn(&str) -> String,
) -> Result<Vec<Action>, String> {
    if document.selection.is_empty() {
        return Err("seleziona prima del testo".into());
    }
    let range = document.selection.clone();
    Ok(vec![Action::Edit {
        text: transform(&document.text[range.clone()]),
        range,
    }])
}

/// Ordina le righe toccate dalla selezione, o tutte se non c'è selezione.
fn sort_lines(document: &DocumentSnapshot) -> Vec<Action> {
    let range = selected_lines(document);
    let mut lines: Vec<&str> = document.text[range.clone()].split('\n').collect();
    lines.sort();
    vec![Action::Edit {
        range,
        text: lines.join("\n"),
    }]
}

/// Righe intere, senza l'ultimo `\n`.
fn selected_lines(document: &DocumentSnapshot) -> Range<usize> {
    let text = &document.text;
    let without_last_newline = |start: usize, end: usize| {
        if end > start && text[..end].ends_with('\n') {
            end - 1
        } else {
            end
        }
    };
    if document.selection.is_empty() {
        return 0..without_last_newline(0, text.len());
    }
    let Range { start, end } = document.selection;
    let start = text[..start].rfind('\n').map_or(0, |index| index + 1);
    let end = without_last_newline(start, end);
    let end = text[end..]
        .find('\n')
        .map_or(text.len(), |index| end + index);
    start..end
}

fn trim_trailing(text: &str) -> Vec<Action> {
    let mut start = 0;
    let mut actions = Vec::new();
    for line in text.split('\n') {
        let kept = line.trim_end_matches([' ', '\t']).len();
        if kept < line.len() {
            actions.push(Action::Edit {
                range: start + kept..start + line.len(),
                text: String::new(),
            });
        }
        start += line.len() + 1;
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(command: &str, text: &str, selection: Range<usize>) -> Result<String, String> {
        let document = DocumentSnapshot {
            path: None,
            text: text.into(),
            selection,
            project: None,
            unsaved_files: 0,
        };
        let mut result = text.to_owned();
        for action in TextTools.run_command(command, &document)?.into_iter().rev() {
            if let Action::Edit { range, text } = action {
                result.replace_range(range, &text);
            }
        }
        Ok(result)
    }

    #[test]
    fn commands_transform_text() {
        assert_eq!(run("uppercase", "perché no", 0..7).unwrap(), "PERCHÉ no");
        assert!(run("uppercase", "a", 0..0).is_err());
        assert_eq!(
            run("trim-trailing", "a  \nb\t\n c", 0..0).unwrap(),
            "a\nb\n c"
        );
        assert_eq!(run("sort-lines", "c\na\nb\n", 0..0).unwrap(), "a\nb\nc\n");
        assert_eq!(run("sort-lines", "z\nc\nb\na", 3..6).unwrap(), "z\nb\nc\na");
    }

    #[test]
    fn manifest_registers() {
        developme_plugin_api::PluginHost::default()
            .register(Box::new(TextTools))
            .unwrap();
    }
}
