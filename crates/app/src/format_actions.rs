//! Formattare il file aperto, a comando o prima di un salvataggio manuale.

use std::{path::Path, time::Duration};

use gpui::{Context, Entity, Task, Window};

use crate::{
    commands::{Format, SaveAll},
    editor::Editor,
    formatter::{self, Failure, Request},
    settings::Settings,
    workspace::Workspace,
};

const TIME_LIMIT: Duration = Duration::from_secs(10);
/// Più breve: intanto il file non è ancora salvato.
const TIME_LIMIT_ON_SAVE: Duration = Duration::from_secs(5);

impl Workspace {
    pub fn format(&mut self, _: &Format, window: &mut Window, cx: &mut Context<Self>) {
        // La fusione copre l'editor.
        if self.merge.is_some() {
            return;
        }
        let editor = self.editor().clone();
        let formatting = self.format_editor(&editor, false, window, cx);
        cx.spawn(async move |this, cx| {
            let result = formatting.await;
            this.update(cx, |this, cx| match result {
                Ok(true) => this.show("Formattato", false, cx),
                Ok(false) => this.show("Era già formattato", false, cx),
                Err(Failure::Unsupported) => {
                    this.show("Per questo tipo di file non c'è un formattatore", true, cx)
                }
                Err(Failure::Failed(error)) => {
                    this.show(format!("Non formattato: {error}"), true, cx)
                }
            })
            .ok();
        })
        .detach();
    }

    /// Risponde vero se il testo è cambiato. Prima di un salvataggio la selezione non conta.
    fn format_editor(
        &mut self,
        editor: &Entity<Editor>,
        saving: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<bool, Failure>> {
        let document = &editor.read(cx).document;
        let Some(path) = document.path().map(Path::to_owned) else {
            let error = "salva prima il file, il linguaggio si riconosce dal nome";
            return Task::ready(Err(Failure::Failed(error.into())));
        };
        let version = document.version();
        let selection = document.selection().range();
        // Selezionare tutto è chiedere tutto il file.
        let is_part = !selection.is_empty() && selection != (0..document.len());
        let request = Request {
            root: (self.project(cx))
                .filter(|root| path.starts_with(root))
                .or_else(|| path.parent().map(Path::to_owned))
                .unwrap_or_default(),
            path,
            text: document.text(),
            selection: (is_part && !saving).then_some(selection),
            sdks: self.sdks.clone(),
            folders: self.formatters.clone(),
            time_limit: if saving {
                TIME_LIMIT_ON_SAVE
            } else {
                TIME_LIMIT
            },
        };
        let formatting = cx.background_executor().spawn(async move {
            let new = formatter::format(&request)?;
            let edits = formatter::edits(&request.text, &new);
            Ok::<_, Failure>((new, edits))
        });
        let editor = editor.clone();
        cx.spawn_in(window, async move |_, cx| {
            let (new, edits) = formatting.await?;
            let applied = editor.update_in(cx, |editor, window, cx| {
                if editor.document.version() != version {
                    // Due richieste di fila: la prima ha già fatto tutto.
                    if editor.document.text() == new {
                        return Ok(false);
                    }
                    let error = "il testo è cambiato nel frattempo";
                    return Err(Failure::Failed(error.into()));
                }
                if edits.is_empty() {
                    return Ok(false);
                }
                // La prima riga visibile resta la stessa, anche se sopra cambia il numero di righe.
                let document = &editor.document;
                let top = (editor.scroll_top as usize).min(document.line_count() - 1);
                let top = document.line_start(top);
                let above = edits.iter().filter(|edit| edit.range.end <= top);
                let added: isize = above
                    .map(|edit| {
                        let lines = |text: &str| text.matches('\n').count() as isize;
                        lines(&edit.text) - lines(&document.slice(edit.range.clone()))
                    })
                    .sum();
                (editor.document.apply_edits(edits)).map_err(|error| error.to_string())?;
                let reveal = editor.reveal_cursor;
                editor.changed(window, cx);
                editor.scroll_top = (editor.scroll_top + added as f64).max(0.);
                // Chi sta leggendo altrove non deve tornare al cursore.
                editor.reveal_cursor = reveal;
                Ok(true)
            });
            applied.unwrap_or(Ok(false))
        })
    }

    fn formats_on_save(cx: &gpui::App) -> bool {
        cx.global::<Settings>().preferences().format_on_save
    }

    /// Il salvataggio chiesto dall'utente, che prima può formattare. Un errore di
    /// formattazione non impedisce di salvare.
    pub fn save_by_hand(&mut self, ask_path: bool, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editor().clone();
        if !Self::formats_on_save(cx) {
            self.save(editor, ask_path, window, cx).detach();
            return;
        }
        self.format_and(vec![editor.clone()], window, cx, move |this, window, cx| {
            // Intanto l'utente può aver chiuso la scheda senza salvare.
            match this.all_editors().contains(&editor) {
                true => this.save(editor, ask_path, window, cx),
                false => Task::ready(false),
            }
        });
    }

    pub fn save_all_by_hand(&mut self, _: &SaveAll, window: &mut Window, cx: &mut Context<Self>) {
        if !Self::formats_on_save(cx) {
            self.save_all(window, cx);
            return;
        }
        let mut editors = self.all_editors();
        // Quello attivo anche se il salvataggio automatico l'ha già scritto.
        let active = self.editor().clone();
        editors.retain(|editor| *editor == active || editor.read(cx).document.is_modified());
        self.format_and(editors, window, cx, |this, window, cx| {
            this.save_all(window, cx);
            Task::ready(true)
        });
    }

    fn format_and(
        &mut self,
        editors: Vec<Entity<Editor>>,
        window: &mut Window,
        cx: &mut Context<Self>,
        save: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) -> Task<bool> + 'static,
    ) {
        // Un documento senza nome non ha ancora un linguaggio.
        let named =
            (editors.into_iter()).filter(|editor| editor.read(cx).document.path().is_some());
        let named: Vec<_> = named.collect();
        // Tutti insieme, perché le attese non si sommino.
        let formatting: Vec<_> = named
            .iter()
            .map(|editor| self.format_editor(editor, true, window, cx))
            .collect();
        cx.spawn_in(window, async move |this, cx| {
            let mut problems = Vec::new();
            for formatting in formatting {
                if let Err(Failure::Failed(error)) = formatting.await
                    && !problems.contains(&error)
                {
                    problems.push(error);
                }
            }
            let Ok(saving) = this.update_in(cx, save) else {
                return;
            };
            if saving.await && !problems.is_empty() {
                this.update(cx, |this, cx| {
                    // Un errore di salvataggio conta di più.
                    if !this.shows_error() {
                        let text = format!("Salvato senza formattare: {}", problems.join(" · "));
                        this.show(text, true, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }
}
