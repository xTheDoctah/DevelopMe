//! Un plugin esterno di esempio: conta le parole del documento e quelle di `README.md`.
//!
//! Si compila dalla cartella di Fucina:
//!
//!     rustup target add wasm32-unknown-unknown
//!     cargo build --release --target wasm32-unknown-unknown -p conta-parole
//!
//! Il file da installare è `target/wasm32-unknown-unknown/release/conta_parole.wasm`: in
//! Fucina, File, Impostazioni, Plugin, Installa da file.

use developme_plugin_sdk::{
    API_VERSION, Action, Command, DocumentSnapshot, Event, Manifest, Plugin, export_plugin,
    read_file,
};

#[derive(Default)]
struct WordCount;

// Il secondo argomento elenca i permessi: qui solo quello di leggere i file del progetto.
export_plugin!(WordCount, [ReadProject]);

impl Plugin for WordCount {
    fn manifest(&self) -> Manifest {
        Manifest {
            api_version: API_VERSION,
            id: "conta-parole".into(),
            name: "Conta parole".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            menu: false,
            commands: vec![Command {
                id: "readme".into(),
                title: "Conta le parole di README.md".into(),
                default_keys: None,
                for_files: false,
            }],
            panels: Vec::new(),
        }
    }

    fn run_command(&mut self, _: &str, _: &DocumentSnapshot) -> Result<Vec<Action>, String> {
        let text = read_file("README.md".as_ref())?.ok_or("il progetto non ha un README.md")?;
        let message = format!("README.md ha {} parole", count(&text));
        Ok(vec![Action::ShowMessage(message)])
    }

    fn on_event(
        &mut self,
        event: Event,
        document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        Ok(match event {
            Event::DocumentOpened | Event::DocumentSaved => {
                let status = format!("{} parole", count(&document.text));
                vec![Action::SetStatus(Some(status))]
            }
            _ => Vec::new(),
        })
    }
}

fn count(text: &str) -> usize {
    text.split_whitespace().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_counted() {
        assert_eq!(count("uno  due\ntre"), 3);
        assert_eq!(WordCount.manifest().id, "conta-parole");
    }
}
