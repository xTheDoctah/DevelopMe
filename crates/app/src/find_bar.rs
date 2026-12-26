//! Cerca e sostituisci nel file aperto, con una barra sopra l'editor.
//!
//! L'occorrenza attuale è quella selezionata: non c'è un altro stato da tenere allineato.

use std::ops::Range;

use developme_core::{EditKind, SearchOptions};
use gpui::{
    Context, Entity, KeyDownEvent, PromptButton, PromptLevel, Subscription, Task, WeakEntity,
    Window, div, prelude::*, px,
};

use crate::{
    commands::{Find, FindNext, FindPrevious, Indent, Newline, NewlineBelow, Outdent, Replace},
    docks::hint,
    editor::Editor,
    icons,
    search_input::{ROW, SearchInput},
    search_panel::distinct_texts,
    theme,
    widgets::{button, icon_button},
    workspace::Workspace,
};

/// Oltre, il conteggio diventa "100000+".
const MAX_MATCHES: usize = 100_000;

pub struct FindBar {
    pub input: Entity<SearchInput>,
    pub open: bool,
    /// Il documento e la ricerca a cui si riferiscono le occorrenze mostrate.
    searched: Option<(u64, String, SearchOptions)>,
    /// L'editor che mostra le occorrenze.
    editor: WeakEntity<Editor>,
    /// Da dove si cerca mentre si scrive: dov'era il cursore, non l'ultima occorrenza.
    origin: usize,
    /// L'occorrenza selezionata scrivendo. Se la selezione è un'altra, l'utente si è mosso.
    placed: Option<Range<usize>>,
    /// Alla fine della ricerca seleziona l'occorrenza più vicina.
    reveal: bool,
    /// Alla fine della ricerca va alla successiva (vero) o alla precedente.
    pending: Option<bool>,
    truncated: bool,
    pub error: Option<String>,
    /// La ricerca in corso.
    task: Option<Task<()>>,
    _changed: Subscription,
}

impl FindBar {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| SearchInput::new("find", cx));
        let changed = cx.subscribe_in(&input, window, |this: &mut Workspace, _, _, window, cx| {
            this.update_find(window, cx)
        });
        Self {
            input,
            open: false,
            searched: None,
            editor: WeakEntity::new_invalid(),
            origin: 0,
            placed: None,
            reveal: false,
            pending: None,
            truncated: false,
            error: None,
            task: None,
            _changed: changed,
        }
    }
}

impl Workspace {
    /// Il testo da cui partire: la selezione, se sta su una riga sola.
    pub fn text_to_find(&self, cx: &gpui::App) -> Option<String> {
        let text = self.editor().read(cx).document.selected_text();
        Some(text).filter(|text| !text.is_empty() && !text.contains('\n'))
    }

    pub fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(false, window, cx);
    }

    pub fn replace(&mut self, _: &Replace, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(true, window, cx);
    }

    fn open_find(&mut self, replacing: bool, window: &mut Window, cx: &mut Context<Self>) {
        // La fusione copre l'editor finché non si chiude da sé.
        if self.merge.is_some() {
            return;
        }
        self.close_overlays(window, cx);
        let selected = self.text_to_find(cx);
        self.find.open = true;
        self.find.input.update(cx, |input, cx| {
            input.replacing = replacing;
            input.focus(selected.as_deref(), window, cx);
        });
        self.update_find(window, cx);
        cx.notify();
    }

    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.searched = None;
        self.find.task = None;
        self.find.pending = None;
        self.clear_matches(cx);
        self.close_overlays(window, cx);
    }

    fn clear_matches(&mut self, cx: &mut Context<Self>) {
        self.find
            .editor
            .update(cx, |editor, cx| {
                editor.matches.clear();
                cx.notify();
            })
            .ok();
        self.find.editor = WeakEntity::new_invalid();
    }

    /// Cerca di nuovo se è cambiato qualcosa: il testo cercato, il documento o la scheda.
    pub fn update_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find.open {
            return;
        }
        let editor = self.editor().clone();
        let input = self.find.input.read(cx);
        let document = &editor.read(cx).document;
        let version = document.version();
        let same_query = (self.find.searched.as_ref())
            .is_some_and(|(_, text, options)| text == input.text() && *options == input.options);
        if same_query && (self.find.searched.as_ref()).is_some_and(|(at, ..)| *at == version) {
            return;
        }
        let was_open = self.find.searched.is_some();
        let selection = document.selection().range();
        let query = input.query();
        self.find.searched = Some((version, input.text().to_owned(), input.options));
        if self.find.editor != editor.downgrade() {
            self.clear_matches(cx);
            self.find.editor = editor.downgrade();
            self.find.placed = None;
            self.find.reveal = false;
        }
        if self.find.placed.as_ref() != Some(&selection) {
            self.find.origin = selection.start;
        }
        // Se cambia solo il documento, il cursore resta dov'è.
        self.find.reveal |= was_open && !same_query;
        self.find.error = None;
        let query = match query {
            Ok(Some(query)) => query,
            other => {
                self.find.error = other.err();
                self.find.task = None;
                self.show_matches(&editor, Vec::new(), window, cx);
                return;
            }
        };
        let text = editor.read(cx).document.text();
        // In background: su un file enorme un'espressione lenta non deve bloccare la finestra.
        let searching = cx
            .background_executor()
            .spawn(async move { query.find(&text, MAX_MATCHES, &|| false) });
        self.find.task = Some(cx.spawn_in(window, async move |this, cx| {
            let matches = searching.await;
            this.update_in(cx, |this, window, cx| {
                this.find.task = None;
                this.find.truncated = matches.truncated;
                this.show_matches(&editor, matches.ranges, window, cx);
            })
            .ok();
        }));
    }

    fn show_matches(
        &mut self,
        editor: &Entity<Editor>,
        matches: Vec<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let origin = self.find.origin;
        let nearest = (matches.iter())
            .find(|range| range.start >= origin)
            .or(matches.first())
            .cloned();
        editor.update(cx, |editor, cx| {
            editor.matches = matches;
            cx.notify();
        });
        let reveal = std::mem::take(&mut self.find.reveal);
        if let Some(forward) = self.find.pending.take() {
            self.find_step(forward, window, cx);
        } else if reveal {
            if let Some(range) = &nearest {
                editor.update(cx, |editor, cx| editor.select(range.clone(), window, cx));
            } else if self.find.placed.is_some() {
                let start = origin..origin;
                editor.update(cx, |editor, cx| editor.select(start, window, cx));
            }
            self.find.placed = nearest;
        }
        cx.notify();
    }

    pub fn find_next(&mut self, _: &FindNext, window: &mut Window, cx: &mut Context<Self>) {
        self.find_step(true, window, cx);
    }

    pub fn find_previous(&mut self, _: &FindPrevious, window: &mut Window, cx: &mut Context<Self>) {
        self.find_step(false, window, cx);
    }

    /// Con la barra chiusa riprende l'ultima ricerca, senza spostare il cursore nel campo.
    fn find_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find.open {
            if self.find.input.read(cx).text().is_empty() {
                self.open_find(false, window, cx);
                return;
            }
            self.find.open = self.merge.is_none();
            self.update_find(window, cx);
        }
        if self.find.task.is_some() {
            self.find.pending = Some(forward);
            return;
        }
        let editor = self.editor().clone();
        let found = editor.read(cx).neighbour(forward);
        if let Some(range) = found {
            self.find.origin = range.start;
            self.find.placed = Some(range.clone());
            editor.update(cx, |editor, cx| editor.select(range, window, cx));
        }
        cx.notify();
    }

    /// Sostituisce l'occorrenza selezionata e passa alla successiva. Se non ce n'è una
    /// selezionata va solo alla prossima, così si vede cosa cambierà.
    fn replace_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Le occorrenze sono di un testo che non c'è più: arrivano tra un attimo.
        if self.find.task.is_some() {
            return;
        }
        let editor = self.editor().clone();
        let state = editor.read(cx);
        let Some(range) = state.current_match().map(|at| state.matches[at].clone()) else {
            self.find_step(true, window, cx);
            return;
        };
        let input = self.find.input.read(cx);
        let edit = input.query().and_then(|query| {
            let query = query.ok_or("non c'è nulla da cercare")?;
            let replacement = query.replacement(&input.replacement(cx))?;
            Ok(query.edit(&state.document.text(), range, &replacement))
        });
        match edit {
            Ok(Some(edit)) => {
                editor.update(cx, |editor, cx| {
                    editor
                        .document
                        .replace(edit.range, &edit.text, EditKind::Other);
                    editor.changed(window, cx);
                });
                self.update_find(window, cx);
                self.find_step(true, window, cx);
            }
            Ok(None) => {}
            Err(error) => self.find.error = Some(error),
        }
        cx.notify();
    }

    fn replace_everywhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editor().clone();
        let document = &editor.read(cx).document;
        let (version, text) = (document.version(), document.text());
        let input = self.find.input.read(cx);
        let fuzzy = input.options.fuzzy;
        let query = input.query().and_then(|query| {
            let query = query.ok_or("non c'è nulla da cercare")?;
            let replacement = query.replacement(&input.replacement(cx))?;
            Ok((query, replacement))
        });
        let (query, replacement) = match query {
            Ok(query) => query,
            Err(error) => {
                self.find.error = Some(error);
                cx.notify();
                return;
            }
        };
        if self.prompting {
            return;
        }
        // Mentre l'utente decide non si può aprire un'altra finestra di dialogo.
        self.prompting = fuzzy;
        cx.spawn_in(window, async move |this, cx| {
            let edits = cx.background_executor().spawn(async move {
                let mut edits = query.edits(&text, &replacement);
                edits.retain(|edit| text[edit.range.clone()] != edit.text);
                let texts = edits.iter().map(|edit| text[edit.range.clone()].to_owned());
                let texts = distinct_texts(&texts.collect());
                (edits, texts)
            });
            let (edits, texts) = edits.await;
            let count = edits.len();
            if fuzzy && count > 0 {
                let answer = this.update_in(cx, |_, window, cx| {
                    window.prompt(
                        PromptLevel::Warning,
                        &format!("Sostituire {}?", occurrences(count)),
                        Some(&format!("Testi diversi che verrebbero cambiati:\n{texts}")),
                        &[
                            PromptButton::new("Sostituisci"),
                            PromptButton::Cancel("Annulla".into()),
                        ],
                        cx,
                    )
                });
                let confirmed = match answer {
                    Ok(answer) => matches!(answer.await, Ok(0)),
                    Err(_) => return,
                };
                if !confirmed {
                    this.update(cx, |this, _| this.prompting = false).ok();
                    return;
                }
            }
            this.update_in(cx, |this, window, cx| {
                this.prompting &= !fuzzy;
                if editor.read(cx).document.version() != version {
                    let text = "Il documento è cambiato nel frattempo: non ho sostituito nulla";
                    this.show(text, true, cx);
                    return;
                }
                let result = editor.update(cx, |editor, cx| {
                    let result = editor.document.apply_edits(edits);
                    editor.changed(window, cx);
                    result
                });
                match result {
                    Ok(()) if count == 0 => this.show("Nulla da sostituire", false, cx),
                    Ok(()) => this.show(changed(count), false, cx),
                    Err(error) => this.show(error.to_string(), true, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn find_status(&self, cx: &gpui::App) -> String {
        let editor = self.editor().read(cx);
        let total = editor.matches.len();
        let more = if self.find.truncated { "+" } else { "" };
        match editor.current_match() {
            _ if self.find.input.read(cx).text().is_empty() => String::new(),
            _ if total == 0 && self.find.task.is_some() => "Cerco…".into(),
            _ if total == 0 => "Nessun risultato".into(),
            Some(current) => format!("{} di {total}{more}", current + 1),
            None if total == 1 => "1 risultato".into(),
            None => format!("{total}{more} risultati"),
        }
    }

    #[cfg(test)]
    pub fn find_label(&self, cx: &gpui::App) -> String {
        (self.find.error.clone()).unwrap_or_else(|| self.find_status(cx))
    }

    /// Esc chiude la barra sia dai suoi campi sia dall'editor.
    pub fn find_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.find.open && event.keystroke.key == "escape" {
            cx.stop_propagation();
            self.close_find(window, cx);
        }
    }

    pub fn find_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.find.open {
            return None;
        }
        let colors = theme::colors(cx);
        let replacing = self.find.input.read(cx).replacing;
        let status = match &self.find.error {
            Some(error) => div().text_color(colors.error).child(error.clone()),
            None => div().text_color(colors.muted).child(self.find_status(cx)),
        };
        let tool = |id: &'static str, source, name: &str| {
            icon_button(id, source, colors.text, 24., colors)
                .debug_selector(|| id.into())
                .tooltip(hint(name.to_owned()))
        };
        let top = div()
            .flex()
            .items_center()
            .gap_1()
            .h(ROW)
            .child(status.flex_1().min_w_0().truncate())
            .child(
                tool("find-previous", icons::UP, "Precedente (Shift+Invio)").on_click(
                    cx.listener(|this, _, window, cx| {
                        this.find_previous(&FindPrevious, window, cx)
                    }),
                ),
            )
            .child(
                tool("find-next", icons::DOWN, "Successiva (Invio)").on_click(
                    cx.listener(|this, _, window, cx| this.find_next(&FindNext, window, cx)),
                ),
            )
            .child(
                tool("find-close", icons::CLOSE, "Chiudi (Esc)")
                    .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
            );
        let bottom = div()
            .flex()
            .items_center()
            .gap_1()
            .h(ROW)
            .child(
                button("replace-one", "Sostituisci", colors)
                    .debug_selector(|| "replace-one".into())
                    .on_click(cx.listener(|this, _, window, cx| this.replace_current(window, cx))),
            )
            .child(
                button("replace-all", "Sostituisci tutto", colors)
                    .debug_selector(|| "replace-all".into())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.replace_everywhere(window, cx)),
                    ),
            );
        Some(
            div()
                .debug_selector(|| "find-bar".into())
                .flex()
                .flex_none()
                .gap_3()
                .px_2()
                .py_1()
                .bg(colors.panel)
                .border_b_1()
                .border_color(colors.border)
                .capture_action(cx.listener(|this, _: &Newline, window, cx| {
                    cx.stop_propagation();
                    match this.find.input.read(cx).is_replacement_focused(window, cx) {
                        true => this.replace_current(window, cx),
                        false => this.find_step(true, window, cx),
                    }
                }))
                .capture_action(cx.listener(|this, _: &NewlineBelow, window, cx| {
                    cx.stop_propagation();
                    this.find_step(false, window, cx);
                }))
                .capture_action(cx.listener(|this, _: &Indent, window, cx| {
                    cx.stop_propagation();
                    let input = this.find.input.clone();
                    input.update(cx, |input, cx| input.next_field(window, cx));
                }))
                .capture_action(cx.listener(|this, _: &Outdent, window, cx| {
                    cx.stop_propagation();
                    let input = this.find.input.clone();
                    input.update(cx, |input, cx| input.next_field(window, cx));
                }))
                .child(self.find.input.clone())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .w(px(250.))
                        .gap_1()
                        .child(top)
                        .when(replacing, |side| side.child(bottom)),
                ),
        )
    }
}

pub fn occurrences(count: usize) -> String {
    match count {
        1 => "1 occorrenza".into(),
        count => format!("{count} occorrenze"),
    }
}

pub fn changed(count: usize) -> String {
    match count {
        1 => "1 occorrenza sostituita".into(),
        count => format!("{count} occorrenze sostituite"),
    }
}
