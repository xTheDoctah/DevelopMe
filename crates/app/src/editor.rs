//! Vista dell'editor: traduce input e azioni in modifiche al [`Document`].

use std::{collections::HashMap, ops::Range, path::Path, rc::Rc, time::Duration};

use developme_core::{Document, EditKind, Movement, Selection};
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Entity, EntityInputHandler, FocusHandle,
    Focusable, FontFeatures, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, ScrollEvent, Subscription, Task, UTF16Selection, Window, anchored, deferred, div, point,
    prelude::*, px,
};

use crate::{
    breakpoints::{Breakpoint, Breakpoints},
    commands::*,
    completion::{self, Completion, Item},
    editor_element::{EditorElement, EditorLayout},
    settings::Settings,
    theme,
    widgets::popup,
};

/// Quanto il mouse resta fermo su un problema prima di mostrarne il messaggio.
const HOVER_DELAY: Duration = Duration::from_millis(300);

/// Dal più grave.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// Un problema trovato nel codice.
#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
    /// Chi l'ha trovato e il suo codice, per esempio `ts 2345`. Può essere vuoto.
    pub source: String,
}

/// I suggerimenti da chiedere al server.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    /// Dove comincia la parola da completare.
    pub start: usize,
    /// Il testo scritto, se è tra quelli che aprono l'elenco, come `.`.
    pub trigger: Option<String>,
    pub asked: bool,
}

/// Un suggerimento del server appena accettato: può portare altre modifiche, come un import.
#[derive(Clone, Debug, PartialEq)]
pub struct Accepted {
    pub item: serde_json::Value,
    /// Il testo che precedeva il suggerimento.
    pub before: String,
}

pub struct Editor {
    pub document: Document,
    pub focus: FocusHandle,
    /// Falso nei campi di testo dentro pannelli e finestre.
    pub gutter: bool,
    /// Testo provvisorio del metodo di input, sottolineato.
    pub marked: Option<Range<usize>>,
    /// Prima riga visibile, con la parte frazionaria. In righe e non in pixel, per
    /// restare precisa anche nei file enormi.
    pub scroll_top: f64,
    pub scroll_left: Pixels,
    /// Al prossimo disegno, scorri finché il cursore è visibile.
    pub reveal_cursor: bool,
    pub layout: Option<EditorLayout>,
    selecting: bool,
    /// Aumenta a ogni cambiamento del testo o del cursore.
    pub revision: u64,
    /// L'utente ha scritto da quando qualcuno ha controllato.
    pub typed: bool,
    /// Il testo proposto dopo il cursore, da accettare con Tab.
    pub suggestion: Option<String>,
    pub completion: Option<Completion>,
    /// Le occorrenze da evidenziare, in ordine. Quella selezionata è l'attuale.
    pub matches: Vec<Range<usize>>,
    /// I problemi del codice, dal primo. Si spostano con il testo.
    pub diagnostics: Vec<Diagnostic>,
    /// I testi che aprono i suggerimenti, se li dà un server.
    pub triggers: Option<Rc<Vec<String>>>,
    /// Da prendere per chiedere i suggerimenti al server.
    pub wanted: Option<Wanted>,
    /// Da prendere per completare ciò che si è accettato.
    pub accepted: Option<Accepted>,
    /// Quelli di tutti i file. Assente dove non si possono mettere.
    all_breakpoints: Option<(Entity<Breakpoints>, Subscription)>,
    /// Quelli di questo file, da disegnare.
    pub breakpoints: Vec<Breakpoint>,
    /// Quelli spariti con la loro riga, che tornano se la modifica si annulla.
    lost_breakpoints: HashMap<u64, Breakpoint>,
    /// La riga su cui è fermo il programma, da evidenziare.
    pub execution_line: Option<usize>,
    /// Il problema sotto il mouse.
    pointed: Option<usize>,
    /// Il suo messaggio si vede.
    explained: bool,
    explaining: Option<Task<()>>,
}

/// Dove finisce un problema dopo una modifica. `None` se il suo testo non c'è più.
fn moved(range: Range<usize>, removed: &Range<usize>, inserted: usize) -> Option<Range<usize>> {
    let after = |offset: usize| offset - removed.len() + inserted;
    if removed.start >= range.end {
        return Some(range);
    }
    if removed.end <= range.start {
        return Some(after(range.start)..after(range.end));
    }
    if removed.start <= range.start && removed.end >= range.end {
        return None;
    }
    let start = match removed.start <= range.start {
        true => removed.start + inserted,
        false => range.start,
    };
    let end = match removed.end <= range.end {
        true => after(range.end),
        false => removed.start,
    };
    Some(start..end)
}

impl Editor {
    pub fn new(document: Document, cx: &mut Context<Self>) -> Self {
        Self {
            document,
            focus: cx.focus_handle(),
            gutter: true,
            marked: None,
            scroll_top: 0.,
            scroll_left: px(0.),
            reveal_cursor: true,
            layout: None,
            selecting: false,
            revision: 0,
            typed: false,
            suggestion: None,
            completion: None,
            matches: Vec::new(),
            diagnostics: Vec::new(),
            triggers: None,
            wanted: None,
            accepted: None,
            all_breakpoints: None,
            breakpoints: Vec::new(),
            lost_breakpoints: HashMap::new(),
            execution_line: None,
            pointed: None,
            explained: false,
            explaining: None,
        }
    }

    /// Un campo di testo, senza numeri di riga.
    pub fn field(text: &str, cx: &mut Context<Self>) -> Self {
        Self {
            gutter: false,
            ..Self::new(Document::new(text), cx)
        }
    }

    /// Un registro da sola lettura, senza numeri di riga.
    pub fn log(cx: &mut Context<Self>) -> Self {
        Self {
            gutter: false,
            ..Self::new(Document::log(), cx)
        }
    }

    pub fn set_document(&mut self, document: Document, window: &Window, cx: &mut Context<Self>) {
        self.document = document;
        self.diagnostics.clear();
        self.accepted = None;
        self.scroll_top = 0.;
        self.scroll_left = px(0.);
        self.selecting = false;
        self.execution_line = None;
        self.lost_breakpoints.clear();
        self.update_breakpoints(cx);
        self.changed(window, cx);
    }

    /// Un metodo di input sta componendo un carattere.
    pub fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    /// Da chiamare dopo ogni modifica del testo o del cursore fatta fuori dall'IME.
    pub fn changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.marked = None;
        self.suggestion = None;
        self.completion = None;
        self.wanted = None;
        self.move_diagnostics();
        self.move_breakpoints(cx);
        self.stop_explaining();
        self.revision += 1;
        self.reveal_cursor = true;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    // --- Breakpoint ---

    /// Mostra i breakpoint del file e permette di cambiarli.
    pub fn show_breakpoints(&mut self, all: Entity<Breakpoints>, cx: &mut Context<Self>) {
        let changed = cx.observe(&all, |this, _, cx| this.update_breakpoints(cx));
        self.all_breakpoints = Some((all, changed));
        self.update_breakpoints(cx);
    }

    pub fn has_breakpoint_column(&self) -> bool {
        self.all_breakpoints.is_some()
    }

    /// Riprende quelli del file, dopo che sono cambiati o che è cambiato il percorso.
    pub fn update_breakpoints(&mut self, cx: &mut Context<Self>) {
        let Some((all, _)) = &self.all_breakpoints else {
            return;
        };
        let line_count = self.document.line_count();
        let found = self.document.path().map_or(Vec::new(), |path| {
            all.update(cx, |all, cx| {
                all.clip(path, line_count, cx);
                all.of(path).to_vec()
            })
        });
        self.document
            .track_lines(found.iter().map(|breakpoint| breakpoint.line));
        if found != self.breakpoints {
            self.breakpoints = found;
            cx.notify();
        }
    }

    /// Li sposta con il testo.
    fn move_breakpoints(&mut self, cx: &mut Context<Self>) {
        let moved = self.document.tracked_lines();
        let restored = self.document.restored_lines();
        if restored.is_empty() && moved.iter().all(|(from, to)| Some(*from) == *to) {
            return;
        }
        for (line, id) in self.document.lost_lines() {
            if let Some(lost) = self.breakpoints.iter().find(|found| found.line == *line) {
                self.lost_breakpoints.insert(*id, lost.clone());
            }
        }
        let back = restored.iter().filter_map(|(id, line)| {
            let lost = self.lost_breakpoints.remove(id)?;
            Some(Breakpoint {
                line: *line,
                ..lost
            })
        });
        let back = back.collect();
        if let (Some((all, _)), Some(path)) = (&self.all_breakpoints, self.document.path()) {
            all.update(cx, |all, cx| {
                all.follow(path, moved, cx);
                all.restore(path, back, cx);
            });
        }
        self.update_breakpoints(cx);
    }

    /// Cambia i breakpoint del file. Restituisce `false` se qui non se ne possono mettere.
    fn edit_breakpoints(
        &self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Breakpoints, &Path, &mut Context<Breakpoints>),
    ) -> bool {
        let (Some((all, _)), Some(path)) = (&self.all_breakpoints, self.document.path()) else {
            return false;
        };
        all.update(cx, |all, cx| edit(all, path, cx));
        true
    }

    fn toggle_breakpoint(&mut self, _: &ToggleBreakpoint, _: &mut Window, cx: &mut Context<Self>) {
        let line = self.document.line_of(self.document.selection().head);
        if !self.edit_breakpoints(cx, |all, path, cx| all.toggle(path, line, cx)) {
            // La finestra spiega perché.
            cx.propagate();
        }
    }

    /// `None` quando il programma riparte o finisce.
    pub fn set_execution_line(&mut self, line: Option<usize>, cx: &mut Context<Self>) {
        self.execution_line = line;
        cx.notify();
    }

    // --- Problemi ---

    pub fn set_diagnostics(&mut self, mut found: Vec<Diagnostic>, cx: &mut Context<Self>) {
        for diagnostic in &mut found {
            diagnostic.range = self.visible_range(&diagnostic.range);
        }
        found.sort_by_key(|found| (found.range.start, found.severity));
        self.diagnostics = found;
        self.stop_explaining();
        cx.notify();
    }

    /// Un intervallo vuoto si allarga al carattere dopo, o a quello prima a fine riga.
    fn visible_range(&self, range: &Range<usize>) -> Range<usize> {
        let document = &self.document;
        let start = document.clip(range.start);
        let end = document.clip(range.end.max(start));
        if start < end {
            return start..end;
        }
        let row = document.line_of(start);
        let line = document.line_text(row);
        let (before, after) = line.split_at((start - document.line_start(row)).min(line.len()));
        let width = |ch: Option<char>| ch.map(char::len_utf8);
        match (
            width(after.chars().next()),
            width(before.chars().next_back()),
        ) {
            (Some(next), _) => start..start + next,
            (None, Some(previous)) => start - previous..start,
            (None, None) => start..start,
        }
    }

    fn move_diagnostics(&mut self) {
        let changes = self.document.take_changes();
        let document = &self.document;
        self.diagnostics.retain_mut(|diagnostic| {
            // Quelli su una riga vuota non hanno testo da perdere.
            let was_empty = diagnostic.range.is_empty();
            for (removed, inserted) in &changes {
                match moved(diagnostic.range.clone(), removed, *inserted) {
                    Some(range) => diagnostic.range = range,
                    None => return false,
                }
            }
            let range = &diagnostic.range;
            diagnostic.range = document.clip(range.start)..document.clip(range.end);
            was_empty || !diagnostic.range.is_empty()
        });
    }

    /// Il più grave dei problemi in quel punto.
    fn diagnostic_at(&self, offset: usize) -> Option<usize> {
        let found = self.diagnostics.iter().enumerate();
        found
            .take_while(|(_, found)| found.range.start <= offset)
            .filter(|(_, found)| offset <= found.range.end)
            .min_by_key(|(_, found)| found.severity)
            .map(|(index, _)| index)
    }

    pub fn diagnostic_at_cursor(&self) -> Option<&Diagnostic> {
        let index = self.diagnostic_at(self.document.selection().head)?;
        self.diagnostics.get(index)
    }

    /// Va al problema dopo o prima del cursore. Finché ci sono errori, solo a quelli.
    fn go_to_problem(&mut self, forward: bool, window: &Window, cx: &mut Context<Self>) {
        let worst = |found: &&Diagnostic| found.severity == Severity::Error;
        let has_errors = self.diagnostics.iter().any(|found| worst(&found));
        let starts: Vec<_> = (self.diagnostics.iter())
            .filter(|found| !has_errors || worst(found))
            .map(|found| found.range.start)
            .collect();
        let cursor = self.document.selection().head;
        let next = match forward {
            true => (starts.iter().find(|start| **start > cursor)).or(starts.first()),
            false => (starts.iter().rfind(|start| **start < cursor)).or(starts.last()),
        };
        if let Some(&start) = next {
            self.select(start..start, window, cx);
        }
    }

    fn stop_explaining(&mut self) {
        self.pointed = None;
        self.explained = false;
        self.explaining = None;
    }

    /// Il mouse si è mosso sopra l'editor.
    fn point_at(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let over = (self.layout.as_ref())
            .filter(|layout| !self.selecting && layout.is_over_text(event.position))
            .and_then(|layout| layout.offset_at(event.position, &self.document));
        let pointed = over.and_then(|offset| self.diagnostic_at(offset));
        if pointed == self.pointed {
            return;
        }
        let was_explained = self.explained;
        self.stop_explaining();
        self.pointed = pointed;
        if was_explained {
            cx.notify();
        }
        if pointed.is_some() {
            self.explaining = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HOVER_DELAY).await;
                this.update(cx, |this, cx| {
                    this.explained = true;
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    /// Il messaggio del problema sotto il mouse.
    fn explanation(&self, colors: theme::Colors) -> Option<impl IntoElement + use<>> {
        let index = self.pointed.filter(|_| self.explained)?;
        let diagnostic = self.diagnostics.get(index)?;
        let layout = self.layout.as_ref()?;
        let start = layout.position_of(diagnostic.range.start, &self.document)?;
        let below = point(start.x, start.y + layout.line_height + px(2.));
        let text = popup(colors)
            .debug_selector(|| "problem".into())
            .max_w(px(560.))
            .px_3()
            .py_2()
            .child(diagnostic.message.clone())
            .when(!diagnostic.source.is_empty(), |text| {
                let source = div().text_color(colors.muted);
                text.child(source.child(diagnostic.source.clone()))
            });
        let text = anchored().position(below).snap_to_window().child(text);
        Some(deferred(text).with_priority(1))
    }

    pub fn select(&mut self, range: Range<usize>, window: &Window, cx: &mut Context<Self>) {
        self.document.set_selection(Selection {
            anchor: range.start,
            head: range.end,
        });
        self.changed(window, cx);
    }

    /// La posizione in `matches` dell'occorrenza selezionata.
    pub fn current_match(&self) -> Option<usize> {
        let selection = self.document.selection().range();
        let at = (self.matches).partition_point(|found| found.start < selection.start);
        (self.matches.get(at) == Some(&selection)).then_some(at)
    }

    /// L'occorrenza dopo o prima del cursore. Agli estremi ricomincia dall'altra parte.
    pub fn neighbour(&self, forward: bool) -> Option<Range<usize>> {
        let start = self.document.selection().range().start;
        let current = usize::from(self.current_match().is_some());
        let at = self.matches.partition_point(|found| found.start < start);
        let last = self.matches.len().checked_sub(1)?;
        let at = match forward {
            true if at + current > last => 0,
            true => at + current,
            false => at.checked_sub(1).unwrap_or(last),
        };
        self.matches.get(at).cloned()
    }

    fn edit(&mut self, window: &Window, cx: &mut Context<Self>, edit: impl FnOnce(&mut Document)) {
        edit(&mut self.document);
        self.changed(window, cx);
    }

    /// Il codice, non un registro o un campo di testo.
    fn is_code(&self) -> bool {
        self.gutter && !self.document.is_read_only()
    }

    pub fn suggest(&mut self, text: String, cx: &mut Context<Self>) {
        let selection = self.document.selection();
        let row = self.document.line_of(selection.head);
        let column = selection.head - self.document.line_start(row);
        // Altrove coprirebbe il testo che segue.
        let at_end = self.document.line_text(row)[column..].trim().is_empty();
        if self.is_code() && selection.is_empty() && at_end && !text.is_empty() {
            self.suggestion = Some(text);
            cx.notify();
        }
    }

    /// `typed` è il testo appena scritto, `previous` l'elenco che era aperto.
    fn complete(
        &mut self,
        asked: bool,
        typed: &str,
        previous: Option<Completion>,
        cx: &mut Context<Self>,
    ) {
        let enabled = asked || cx.global::<Settings>().preferences().completion;
        if !self.is_code() || !enabled || self.is_composing() {
            return;
        }
        cx.notify();
        let Some(triggers) = &self.triggers else {
            self.completion = Completion::new(&self.document, asked, cx);
            return;
        };
        if !self.document.selection().is_empty() {
            return;
        }
        let start = completion::word_start(&self.document);
        let wanted = |trigger| Wanted {
            start,
            trigger,
            asked,
        };
        // L'elenco del server vale finché si scrive la stessa parola.
        let known = previous.filter(|previous| previous.start == start && !asked);
        if let Some((known, incomplete)) =
            known.and_then(|previous| Some((previous.known?, previous.incomplete)))
        {
            self.completion = Completion::offered(&self.document, known, incomplete, false);
            if incomplete {
                self.wanted = Some(wanted(None));
            }
            return;
        }
        let is_trigger = !["", " ", "*"].contains(&typed) && triggers.iter().any(|t| t == typed);
        if asked || is_trigger {
            self.wanted = Some(wanted(is_trigger.then(|| typed.to_owned())));
        } else if !typed.is_empty() && completion::is_name(&self.document) {
            self.wanted = Some(wanted(None));
        }
    }

    /// I suggerimenti del server per la parola che comincia a `start`. Intanto l'utente può
    /// averne scritta un'altra parte, o essere andato altrove.
    pub fn offer(
        &mut self,
        items: Vec<Item>,
        start: usize,
        incomplete: bool,
        asked: bool,
        cx: &mut Context<Self>,
    ) {
        if self.is_composing()
            || !self.document.selection().is_empty()
            || completion::word_start(&self.document) != start
        {
            return;
        }
        if items.is_empty() {
            self.completion = match asked {
                true => Completion::new(&self.document, true, cx),
                false => None,
            };
            cx.notify();
            return;
        }
        // Una risposta più precisa non cambia la riga scelta.
        let chosen = (self.completion.as_ref())
            .and_then(|old| Some(old.items.get(old.selected)?.label.clone()))
            .filter(|_| self.completion.as_ref().is_some_and(|old| old.selected > 0));
        self.completion = Completion::offered(&self.document, Rc::new(items), incomplete, asked);
        if let (Some(completion), Some(chosen)) = (&mut self.completion, chosen) {
            let at = completion
                .items
                .iter()
                .position(|item| item.label == chosen);
            completion.selected = at.unwrap_or(0);
        }
        cx.notify();
    }

    pub fn accept_completion(&mut self, item: usize, window: &Window, cx: &mut Context<Self>) {
        let Some(completion) = self.completion.take() else {
            return;
        };
        let Some(item) = completion.items.into_iter().nth(item) else {
            return;
        };
        let before = (item.data.as_ref()).map(|_| self.document.slice(0..item.from));
        let range = item.from..self.document.selection().head;
        self.edit(window, cx, |document| {
            document.replace(range, &item.insert, EditKind::Other)
        });
        self.accepted = (item.data.zip(before)).map(|(item, before)| Accepted { item, before });
        self.typed = true;
    }

    fn tab(&mut self, _: &Indent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.suggestion.take() {
            self.edit(window, cx, |document| {
                document.insert(&text, EditKind::Other)
            });
            self.typed = true;
        } else if let Some(completion) = &self.completion {
            self.accept_completion(completion.selected, window, cx);
        } else {
            let tab_width = cx.global::<Settings>().preferences().tab_width;
            self.edit(window, cx, |document| document.indent(tab_width));
        }
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(completion) = &self.completion {
            self.accept_completion(completion.selected, window, cx);
            return;
        }
        self.edit(window, cx, Document::newline);
        self.typed = true;
    }

    fn move_cursor(&mut self, action: &Move, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(completion), Movement::Lines(rows), false) =
            (&mut self.completion, action.movement, action.extend)
        {
            completion.select(rows);
            cx.notify();
            return;
        }
        self.edit(window, cx, |document| {
            document.move_cursor(action.movement, action.extend)
        });
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        let previous = self.completion.take();
        self.edit(window, cx, |document| document.delete(Movement::Left));
        if previous.is_some() {
            self.complete(false, "", previous, cx);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let open = self.completion.is_some() || self.suggestion.is_some();
        if open && event.keystroke.key == "escape" {
            self.completion = None;
            self.suggestion = None;
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn move_page(&mut self, action: &MovePage, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self
            .layout
            .as_ref()
            .map_or(1, |layout| layout.visible_rows().max(2) - 1);
        let rows = rows as isize * if action.down { 1 } else { -1 };
        self.edit(window, cx, |document| {
            document.move_cursor(Movement::Lines(rows), action.extend)
        });
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.document.selection().is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.document.selected_text()));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.document.selection().is_empty() {
            self.copy(&Copy, window, cx);
            self.edit(window, cx, |document| document.insert("", EditKind::Other));
        }
    }

    fn paste_clipboard(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = text.replace("\r\n", "\n");
            self.edit(window, cx, |document| {
                document.insert(&text, EditKind::Other)
            });
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(offset) = self.offset_at(event.position) else {
            return;
        };
        window.focus(&self.focus, cx);
        let marked = (self.layout.as_ref())
            .and_then(|layout| layout.breakpoint_line_at(event.position, &self.document));
        if let Some(line) = marked
            && self.edit_breakpoints(cx, |all, path, cx| match event.modifiers.alt {
                true => all.toggle_enabled(path, line, cx),
                false => all.toggle(path, line, cx),
            })
        {
            return;
        }
        self.selecting = event.click_count == 1;
        self.edit(window, cx, |document| match event.click_count {
            2 => document.select_word_at(offset),
            3.. => document.select_line_at(offset),
            _ if event.modifiers.shift => {
                let anchor = document.selection().anchor;
                document.set_selection(Selection {
                    anchor,
                    head: offset,
                });
            }
            _ => document.set_selection(Selection::cursor(offset)),
        });
    }

    fn right_click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.focus(&self.focus, cx);
        let marked = (self.layout.as_ref())
            .and_then(|layout| layout.breakpoint_line_at(event.position, &self.document));
        if let (Some(line), Some(path)) = (marked, self.document.path()) {
            let menu = BreakpointMenu {
                position: event.position,
                path: path.to_owned(),
                line,
            };
            window.dispatch_action(Box::new(menu), cx);
            return;
        }
        // Dentro la selezione il menu agisce su quella; fuori, sul punto cliccato.
        if let Some(offset) = self.offset_at(event.position)
            && !self.document.selection().range().contains(&offset)
        {
            self.edit(window, cx, |document| {
                document.set_selection(Selection::cursor(offset))
            });
        }
        let menu = EditorMenu {
            position: event.position,
            read_only: self.document.is_read_only(),
            has_selection: !self.document.selection().is_empty(),
            is_file: self.gutter,
        };
        window.dispatch_action(Box::new(menu), cx);
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
            return;
        }
        if let Some(head) = self.offset_at(event.position) {
            self.edit(window, cx, |document| {
                let anchor = document.selection().anchor;
                document.set_selection(Selection { anchor, head });
            });
        }
    }

    /// I limiti superiori si applicano al disegno, quando le misure sono note.
    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let line_height = cx.global::<Settings>().preferences().editor_line_height();
        let mut delta = event.delta.pixel_delta(line_height);
        if event.modifiers.shift && delta.x == px(0.) {
            delta = point(delta.y, px(0.));
        }
        // Una tacca della rotella vale tre righe.
        let speed = if event.delta.precise() { 1. } else { 3. };
        self.stop_explaining();
        self.scroll_top = (self.scroll_top - f64::from(delta.y / line_height) * speed).max(0.);
        self.scroll_left = (self.scroll_left - delta.x * speed as f32).max(px(0.));
        cx.notify();
    }

    fn offset_at(&self, position: Point<Pixels>) -> Option<usize> {
        self.layout.as_ref()?.offset_at(position, &self.document)
    }

    fn utf16_range(&self, range: &Range<usize>) -> Range<usize> {
        self.document.to_utf16(range.start)..self.document.to_utf16(range.end)
    }

    fn byte_range(&self, range: &Range<usize>) -> Range<usize> {
        let start = self.document.from_utf16(range.start);
        start..self.document.from_utf16(range.end).max(start)
    }

    fn input_range(&self, range: Option<Range<usize>>) -> Range<usize> {
        range
            .map(|range| self.byte_range(&range))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.document.selection().range())
    }
}

/// Input di testo del sistema: tastiera, tasti morti, IME.
impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.byte_range(&range);
        actual.replace(self.utf16_range(&range));
        Some(self.document.slice(range))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let selection = self.document.selection();
        Some(UTF16Selection {
            range: self.utf16_range(&selection.range()),
            reversed: selection.head < selection.anchor,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.byte_range(&range);
        self.document.set_selection(Selection {
            anchor: range.start,
            head: range.end,
        });
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.document.to_utf16(self.document.len()))
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.utf16_range(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.marked.take().is_some() {
            self.document.seal_undo_group();
        }
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.input_range(range);
        let composing = self.marked.is_some();
        // Scrivendo proprio ciò che era proposto, il resto rimane.
        let at_cursor = range.is_empty() && range.start == self.document.selection().head;
        let remaining = (self.suggestion.take())
            .filter(|_| at_cursor && !composing)
            .and_then(|suggestion| Some(suggestion.strip_prefix(text)?.to_owned()))
            .filter(|remaining| !remaining.is_empty());
        let kind = if composing {
            EditKind::Composing
        } else {
            EditKind::Typing
        };
        self.document.replace(range, text, kind);
        if composing {
            self.document.seal_undo_group();
        }
        let previous = self.completion.take();
        self.changed(window, cx);
        self.typed = remaining.is_none();
        self.suggestion = remaining;
        self.complete(false, text, previous, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.input_range(range);
        let start = range.start;
        self.document.replace(range, text, EditKind::Composing);
        if let Some(selected) = selected {
            let base = self.document.to_utf16(start);
            let selected = self.byte_range(&(base + selected.start..base + selected.end));
            self.document.set_selection(Selection {
                anchor: selected.start,
                head: selected.end,
            });
        }
        self.changed(window, cx);
        if text.is_empty() {
            self.document.seal_undo_group();
        } else {
            self.marked = Some(start..start + text.len());
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.byte_range(&range);
        let layout = self.layout.as_ref()?;
        let start = layout.position_of(range.start, &self.document)?;
        let end = layout
            .position_of(range.end, &self.document)
            .unwrap_or(start);
        let bottom = point(end.x.max(start.x), start.y + layout.line_height);
        Some(Bounds::from_corners(start, bottom))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.offset_at(point)
            .map(|offset| self.document.to_utf16(offset))
    }
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let focused = self.focus.is_focused(window);
        let completion = self.completion.as_ref().filter(|_| focused);
        let menu = completion.and_then(|completion| {
            let layout = self.layout.as_ref()?;
            let start = layout.position_of(completion.start, &self.document)?;
            let below = point(start.x, start.y + layout.line_height + px(2.));
            Some(completion.menu(below, colors, cx))
        });
        let explanation = self.explanation(colors);
        let settings = cx.global::<Settings>();
        let preferences = settings.preferences();
        let tab_width = preferences.tab_width;
        div()
            .id("editor")
            .font_family(settings.editor_font().to_owned())
            .font_features(FontFeatures::disable_ligatures())
            .text_size(px(preferences.editor_font_size))
            .line_height(preferences.editor_line_height())
            .size_full()
            .key_context("Editor")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .bg(colors.background)
            .text_color(colors.text)
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(Self::move_cursor))
            .on_action(cx.listener(|this, _: &Complete, _, cx| this.complete(true, "", None, cx)))
            .on_action(
                cx.listener(|this, _: &NextProblem, window, cx| {
                    this.go_to_problem(true, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &PreviousProblem, window, cx| {
                this.go_to_problem(false, window, cx)
            }))
            .on_action(cx.listener(Self::move_page))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(|this, _: &Delete, window, cx| {
                this.edit(window, cx, |document| document.delete(Movement::Right))
            }))
            .on_action(cx.listener(|this, _: &DeleteWordLeft, window, cx| {
                this.edit(window, cx, |document| document.delete(Movement::WordLeft))
            }))
            .on_action(cx.listener(|this, _: &DeleteWordRight, window, cx| {
                this.edit(window, cx, |document| document.delete(Movement::WordRight))
            }))
            .on_action(cx.listener(|this, _: &MoveLineUp, window, cx| {
                this.edit(window, cx, |document| document.move_lines(false))
            }))
            .on_action(cx.listener(|this, _: &MoveLineDown, window, cx| {
                this.edit(window, cx, |document| document.move_lines(true))
            }))
            .on_action(cx.listener(|this, _: &NewlineBelow, window, cx| {
                this.edit(window, cx, Document::newline_below)
            }))
            .on_action(cx.listener(|this, _: &DuplicateLine, window, cx| {
                this.edit(window, cx, Document::duplicate)
            }))
            .on_action(cx.listener(|this, _: &DeleteLine, window, cx| {
                this.edit(window, cx, Document::delete_lines)
            }))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(move |this, _: &Outdent, window, cx| {
                this.edit(window, cx, |document| document.outdent(tab_width))
            }))
            .on_action(cx.listener(|this, _: &SelectAll, window, cx| {
                this.document.select_all();
                window.notify_text_selection_changed(&this.focus);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Undo, window, cx| {
                this.edit(window, cx, |document| {
                    document.undo();
                })
            }))
            .on_action(cx.listener(|this, _: &Redo, window, cx| {
                this.edit(window, cx, |document| {
                    document.redo();
                })
            }))
            .on_action(cx.listener(Self::toggle_breakpoint))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste_clipboard))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::right_click))
            .on_scroll(cx.listener(Self::scroll))
            .on_mouse_move(cx.listener(Self::point_at))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over && this.pointed.is_some() {
                    this.stop_explaining();
                    cx.notify();
                }
            }))
            .child(EditorElement::new(
                cx.entity(),
                cx.listener(Self::mouse_move),
            ))
            .children(menu)
            .children(explanation)
    }
}
