use std::{
    cell::RefCell,
    fmt, fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    ops::Range,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    LineEnding, Movement, Token, file,
    syntax::{Language, State},
};

/// Oltre questa dimensione il testo resta di un solo colore.
const HIGHLIGHT_LIMIT: usize = 10 * 1024 * 1024;

/// Modifiche ricordate per [`Document::take_changes`]. Oltre, si dimenticano.
const MAX_CHANGES: usize = 4096;

/// `anchor` resta ferma mentre `head`, il cursore, si muove.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn cursor(offset: usize) -> Self {
        Self {
            anchor: offset,
            head: offset,
        }
    }

    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }
}

/// Decide quali modifiche consecutive si annullano insieme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Deleting,
    /// Testo provvisorio di un metodo di input (accenti, cinese, giapponese...).
    Composing,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range<usize>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    InvalidRange(Range<usize>),
    Overlapping,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRange(range) => write!(f, "intervallo non valido: {range:?}"),
            Self::Overlapping => write!(f, "modifiche sovrapposte"),
        }
    }
}

impl std::error::Error for EditError {}

#[derive(Debug)]
struct Change {
    start: usize,
    removed: String,
    inserted: String,
    /// Le righe seguite che sono sparite l'ultima volta che è stata fatta o annullata.
    lost: Vec<Lost>,
}

/// Una riga seguita che non c'è più: un numero che la distingue e dov'era.
type Lost = (u64, usize);

#[derive(Debug)]
struct Transaction {
    changes: Vec<Change>,
    before: Selection,
    after: Selection,
    kind: EditKind,
}

#[derive(Debug)]
pub struct Document {
    rope: Rope,
    /// Vedi [`Document::version`].
    version: u64,
    selection: Selection,
    /// Colonna da mantenere attraversando righe più corte.
    goal_column: Option<usize>,
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    /// Profondità di `undo` che corrisponde al file su disco.
    saved_at: Option<usize>,
    path: Option<PathBuf>,
    /// Impronta del file letto o scritto l'ultima volta. `None` se non esisteva.
    on_disk: Option<u64>,
    /// Nome da mostrare se manca il percorso.
    title: Option<String>,
    line_ending: LineEnding,
    read_only: bool,
    /// Stato della sintassi all'inizio di ogni riga già vista. Una modifica cancella
    /// quelli delle righe successive.
    syntax: RefCell<Vec<State>>,
    /// Vedi [`Document::take_changes`].
    changes: Vec<(Range<usize>, usize)>,
    /// Vedi [`Document::track_lines`].
    tracked: Vec<(usize, Option<usize>)>,
    /// Vedi [`Document::lost_lines`].
    lost: Vec<(usize, u64)>,
    /// Vedi [`Document::restored_lines`].
    restored: Vec<(u64, usize)>,
}

fn next_version() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed)
}

fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

impl Default for Document {
    fn default() -> Self {
        Self::new("")
    }
}

impl Document {
    pub fn new(text: &str) -> Self {
        Self {
            rope: Rope::from_str(text),
            version: next_version(),
            selection: Selection::default(),
            goal_column: None,
            undo: Vec::new(),
            redo: Vec::new(),
            saved_at: Some(0),
            path: None,
            on_disk: None,
            title: None,
            line_ending: LineEnding::native(),
            read_only: false,
            syntax: RefCell::default(),
            changes: Vec::new(),
            tracked: Vec::new(),
            lost: Vec::new(),
            restored: Vec::new(),
        }
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let bytes = fs::read(path)?;
        let on_disk = Some(fingerprint(&bytes));
        let (text, line_ending) = file::decode(bytes)?;
        Ok(Self {
            on_disk,
            path: Some(path.to_owned()),
            line_ending,
            ..Self::new(&text)
        })
    }

    /// Un documento vuoto che verrà creato in `path` al primo salvataggio.
    pub fn new_at(path: &Path) -> Self {
        Self {
            path: Some(path.to_owned()),
            ..Self::default()
        }
    }

    /// Un testo generato, che non nasce da un file.
    pub fn with_title(title: &str, text: &str) -> Self {
        Self {
            title: Some(title.to_owned()),
            ..Self::new(text)
        }
    }

    /// Il contenuto di un file da leggere e copiare, non da modificare.
    pub fn preview(path: &Path, text: &str) -> Self {
        Self {
            path: Some(path.to_owned()),
            read_only: true,
            ..Self::new(text)
        }
    }

    /// Un registro che cresce solo con [`Document::append`]: l'utente può leggerlo e
    /// copiarlo, non modificarlo.
    pub fn log() -> Self {
        Self {
            read_only: true,
            ..Self::default()
        }
    }

    /// Aggiunge in fondo a un registro. Un `\r` riscrive la riga corrente, come in un
    /// terminale. Oltre `limit` byte si perde la parte più vecchia.
    pub fn append(&mut self, text: &str, limit: usize) {
        let follow = self.selection == Selection::cursor(self.len());
        for (index, part) in text.split('\r').enumerate() {
            if index > 0 {
                let start = self.line_start(self.line_count() - 1);
                self.remove(start..self.len());
            }
            self.will_change(self.len());
            self.rope.insert(self.rope.len_chars(), part);
        }
        if self.len() > limit {
            // Metà alla volta, per non tagliare a ogni riga.
            let line = self.line_of(self.clip(self.len() - limit / 2));
            self.remove(0..self.line_start(line));
        }
        let end = self.len();
        self.set_selection(if follow {
            Selection::cursor(end)
        } else {
            self.selection
        });
    }

    /// Le parole chiave del linguaggio. `None` se non è codice in un linguaggio conosciuto.
    pub fn keywords(&self) -> Option<Vec<&'static str>> {
        let title = self.title.as_deref().map(Path::new);
        let language = self.path.as_deref().or(title).and_then(Language::of)?;
        Some(language.keywords().collect())
    }

    /// Le parti da colorare delle righe richieste, secondo il tipo di file.
    pub fn highlight(&self, lines: Range<usize>) -> Vec<Vec<Token>> {
        let title = self.title.as_deref().map(Path::new);
        let language = self.path.as_deref().or(title).and_then(Language::of);
        let Some(language) = language.filter(|_| self.len() <= HIGHLIGHT_LIMIT) else {
            return vec![Vec::new(); lines.len()];
        };
        let mut states = self.syntax.borrow_mut();
        if states.is_empty() {
            states.push(State::default());
        }
        for line in states.len() - 1..lines.start {
            let (_, next) = language.highlight(&self.line_text(line), states[line]);
            states.push(next);
        }
        lines
            .map(|line| {
                let (tokens, next) = language.highlight(&self.line_text(line), states[line]);
                if states.len() == line + 1 {
                    states.push(next);
                }
                tokens
            })
            .collect()
    }

    /// Da chiamare prima di cambiare il testo da `offset` in poi.
    fn will_change(&mut self, offset: usize) {
        self.version = next_version();
        let line = self.line_of(offset);
        self.syntax.get_mut().truncate(line + 1);
    }

    fn remove(&mut self, range: Range<usize>) {
        self.will_change(range.start);
        let chars = self.rope.byte_to_char(range.start)..self.rope.byte_to_char(range.end);
        self.rope.remove(chars);
        let moved = |offset: usize| match offset {
            offset if offset >= range.end => offset - range.len(),
            offset => offset.min(range.start),
        };
        self.selection = Selection {
            anchor: moved(self.selection.anchor),
            head: moved(self.selection.head),
        };
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Rilegge il file se è cambiato sul disco. Non tocca un documento modificato.
    pub fn reload(&mut self) -> io::Result<bool> {
        match self.is_modified() {
            true => Ok(false),
            false => self.read_again(),
        }
    }

    /// Rinuncia alle modifiche non salvate. Le annulla una per una, così le righe seguite
    /// tornano dov'erano, comprese quelle eliminate. Se il file nel frattempo è cambiato, o
    /// il punto salvato non si raggiunge più, lo rilegge.
    pub fn discard_changes(&mut self) -> io::Result<()> {
        if let Some(saved) = self.saved_at {
            while self.undo.len() > saved && self.undo() {}
            while self.undo.len() < saved && self.redo() {}
        }
        self.read_again().map(drop)
    }

    fn read_again(&mut self) -> io::Result<bool> {
        let Some(path) = self.path.clone() else {
            return Ok(false);
        };
        let new = Self::open(&path)?;
        if new.rope == self.rope && new.line_ending == self.line_ending {
            return Ok(false);
        }
        let selection = self.selection;
        self.move_tracked(&(0..self.len()), &new.text());
        *self = Self {
            tracked: std::mem::take(&mut self.tracked),
            lost: std::mem::take(&mut self.lost),
            restored: std::mem::take(&mut self.restored),
            ..new
        };
        self.set_selection(selection);
        Ok(true)
    }

    /// Un altro programma ha cambiato, creato o tolto il file: salvando si perderebbe
    /// il suo lavoro. Vale anche se il file non si riesce a leggere.
    pub fn changed_on_disk(&self) -> bool {
        let Some(path) = &self.path else {
            return false;
        };
        match fs::read(path) {
            Ok(bytes) => self.on_disk != Some(fingerprint(&bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => self.on_disk.is_some(),
            Err(_) => true,
        }
    }

    pub fn save_to(&mut self, path: &Path) -> io::Result<()> {
        let contents = file::encode(self.text(), self.line_ending);
        file::write(path, &contents)?;
        self.on_disk = Some(fingerprint(contents.as_bytes()));
        self.path = Some(path.to_owned());
        // Il nuovo nome può indicare un altro linguaggio.
        self.syntax.get_mut().clear();
        self.saved_at = Some(self.undo.len());
        Ok(())
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Il file aperto ha cambiato nome o cartella, con lo stesso contenuto.
    pub fn moved_to(&mut self, path: &Path) {
        self.path = Some(path.to_owned());
        self.syntax.get_mut().clear();
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    /// Un documento nuovo mai toccato, che si può sostituire senza perdere nulla.
    pub fn is_pristine(&self) -> bool {
        self.path.is_none() && self.is_empty() && !self.is_modified()
    }

    pub fn is_modified(&self) -> bool {
        self.saved_at != Some(self.undo.len())
    }

    // --- Lettura ---

    pub fn len(&self) -> usize {
        self.rope.len_bytes()
    }

    /// Cambia a ogni modifica del testo. Due documenti non hanno mai la stessa.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        self.rope.byte_slice(range).to_string()
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn line_of(&self, offset: usize) -> usize {
        self.rope.byte_to_line(offset)
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_byte(line)
    }

    /// Il testo della riga senza `\n`.
    pub fn line_text(&self, line: usize) -> String {
        let mut text = self.rope.line(line).to_string();
        if text.ends_with('\n') {
            text.pop();
        }
        text
    }

    /// Riga e colonna del cursore, a partire da 1.
    pub fn cursor_position(&self) -> (usize, usize) {
        let line = self.line_of(self.selection.head);
        (line + 1, self.column_of(self.selection.head) + 1)
    }

    pub fn to_utf16(&self, offset: usize) -> usize {
        self.rope.char_to_utf16_cu(self.rope.byte_to_char(offset))
    }

    pub fn from_utf16(&self, offset: usize) -> usize {
        let offset = offset.min(self.rope.len_utf16_cu());
        self.rope.char_to_byte(self.rope.utf16_cu_to_char(offset))
    }

    /// Porta un offset qualsiasi al confine di carattere valido precedente.
    pub fn clip(&self, offset: usize) -> usize {
        let offset = offset.min(self.len());
        self.rope.char_to_byte(self.rope.byte_to_char(offset))
    }

    fn column_of(&self, offset: usize) -> usize {
        let line = self.line_of(offset);
        self.line_text(line)[..offset - self.line_start(line)]
            .graphemes(true)
            .count()
    }

    fn offset_at(&self, line: usize, column: usize) -> usize {
        let text = self.line_text(line);
        self.line_start(line)
            + text
                .grapheme_indices(true)
                .nth(column)
                .map_or(text.len(), |(index, _)| index)
    }

    // --- Selezione ---

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn selected_text(&self) -> String {
        self.slice(self.selection.range())
    }

    pub fn set_selection(&mut self, selection: Selection) {
        self.selection = Selection {
            anchor: self.clip(selection.anchor),
            head: self.clip(selection.head),
        };
        self.goal_column = None;
    }

    pub fn move_cursor(&mut self, movement: Movement, extend: bool) {
        let range = self.selection.range();
        let mut goal = None;
        let head = match movement {
            Movement::Left if !extend && !range.is_empty() => range.start,
            Movement::Right if !extend && !range.is_empty() => range.end,
            Movement::Lines(delta) => {
                let head = self.selection.head;
                let column = self.goal_column.unwrap_or_else(|| self.column_of(head));
                goal = Some(column);
                match self.line_of(head).checked_add_signed(delta) {
                    None => 0,
                    Some(line) if line >= self.line_count() => self.len(),
                    Some(line) => self.offset_at(line, column),
                }
            }
            _ => self.target(self.selection.head, movement),
        };
        self.selection = Selection {
            anchor: if extend { self.selection.anchor } else { head },
            head,
        };
        self.goal_column = goal;
    }

    pub fn select_all(&mut self) {
        self.set_selection(Selection {
            anchor: 0,
            head: self.len(),
        });
    }

    pub fn select_word_at(&mut self, offset: usize) {
        let offset = self.clip(offset);
        let line = self.line_of(offset);
        let start = self.line_start(line);
        let text = self.line_text(line);
        let word = text
            .split_word_bound_indices()
            .take_while(|(index, _)| *index <= offset - start)
            .last();
        if let Some((index, word)) = word {
            let anchor = start + index;
            self.set_selection(Selection {
                anchor,
                head: anchor + word.len(),
            });
        }
    }

    /// Seleziona la riga, `\n` compreso.
    pub fn select_line_at(&mut self, offset: usize) {
        let line = self.line_of(self.clip(offset));
        self.set_selection(Selection {
            anchor: self.line_start(line),
            head: self.line_end(line),
        });
    }

    /// Inizio della riga successiva, o fine del documento.
    fn line_end(&self, line: usize) -> usize {
        if line + 1 < self.line_count() {
            self.line_start(line + 1)
        } else {
            self.len()
        }
    }

    // --- Modifica ---

    /// Sostituisce la selezione.
    pub fn insert(&mut self, text: &str, kind: EditKind) {
        self.replace(self.selection.range(), text, kind);
    }

    /// Sostituisce `range` e mette il cursore dopo il testo inserito.
    pub fn replace(&mut self, range: Range<usize>, text: &str, kind: EditKind) {
        let range = self.clip(range.start)..self.clip(range.end.max(range.start));
        if self.read_only || range.is_empty() && text.is_empty() {
            return;
        }
        let after = Selection::cursor(range.start + text.len());
        let merge = self.can_merge(&range, text, kind);
        let before = self.selection;
        let change = self.apply(range, text);
        self.record(vec![change], before, after, kind, merge);
    }

    /// Applica più modifiche come un solo passo di annullamento. Gli intervalli si
    /// riferiscono al testo attuale. Se uno non è valido, non cambia nulla.
    pub fn apply_edits(&mut self, mut edits: Vec<TextEdit>) -> Result<(), EditError> {
        edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
        for edit in &edits {
            let Range { start, end } = edit.range;
            if start > end || end > self.len() || self.clip(start) != start || self.clip(end) != end
            {
                return Err(EditError::InvalidRange(edit.range.clone()));
            }
        }
        if edits
            .windows(2)
            .any(|pair| pair[0].range.end > pair[1].range.start)
        {
            return Err(EditError::Overlapping);
        }
        edits.retain(|edit| self.slice(edit.range.clone()) != edit.text);
        if self.read_only || edits.is_empty() {
            return Ok(());
        }

        let before = self.selection;
        let after = Selection {
            anchor: shift(before.anchor, &edits),
            head: shift(before.head, &edits),
        };
        // Dal fondo, così gli intervalli precedenti restano validi.
        let changes = edits
            .into_iter()
            .rev()
            .map(|edit| self.apply(edit.range, &edit.text))
            .collect();
        self.record(changes, before, after, EditKind::Other, false);
        // Un offset spostato può cadere a metà carattere nel testo nuovo.
        self.set_selection(after);
        Ok(())
    }

    pub fn delete(&mut self, movement: Movement) {
        let range = if self.selection.is_empty() {
            let head = self.selection.head;
            let target = self.target(head, movement);
            head.min(target)..head.max(target)
        } else {
            self.selection.range()
        };
        self.replace(range, "", EditKind::Deleting);
    }

    /// Va a capo mantenendo l'indentazione.
    pub fn newline(&mut self) {
        let start = self.selection.range().start;
        let line = self.line_of(start);
        let indent: String = self.line_text(line)[..start - self.line_start(line)]
            .chars()
            .take_while(|ch| matches!(ch, ' ' | '\t'))
            .collect();
        self.insert(&format!("\n{indent}"), EditKind::Other);
    }

    /// Inserisce spazi fino al prossimo tab stop, o indenta le righe selezionate.
    pub fn indent(&mut self, tab_width: usize) {
        let range = self.selection.range();
        if self.line_of(range.start) == self.line_of(range.end) {
            let line = self.line_of(range.start);
            let before = self.slice(self.line_start(line)..range.start);
            let column = crate::DisplayLine::new(&before, tab_width)
                .text
                .chars()
                .count();
            let width = tab_width - column % tab_width;
            self.insert(&" ".repeat(width), EditKind::Typing);
            return;
        }
        let edits = self
            .selected_lines()
            .filter(|line| !self.line_text(*line).is_empty())
            .map(|line| {
                let start = self.line_start(line);
                TextEdit {
                    range: start..start,
                    text: " ".repeat(tab_width),
                }
            })
            .collect();
        self.apply_edits(edits).expect("inizi di riga distinti");
    }

    pub fn outdent(&mut self, tab_width: usize) {
        let edits = self
            .selected_lines()
            .filter_map(|line| {
                let text = self.line_text(line);
                let width = if text.starts_with('\t') {
                    1
                } else {
                    text.bytes()
                        .take(tab_width)
                        .take_while(|byte| *byte == b' ')
                        .count()
                };
                let start = self.line_start(line);
                (width > 0).then(|| TextEdit {
                    range: start..start + width,
                    text: String::new(),
                })
            })
            .collect();
        self.apply_edits(edits).expect("inizi di riga distinti");
    }

    /// Apre una riga sotto quella corrente senza spezzarla.
    pub fn newline_below(&mut self) {
        self.move_cursor(Movement::LineEnd, false);
        self.newline();
    }

    /// Duplica la selezione, o la riga se non c'è selezione.
    pub fn duplicate(&mut self) {
        let selection = self.selection;
        let (at, text) = if selection.is_empty() {
            let line = self.line_of(selection.head);
            (
                self.content_end(line),
                format!("\n{}", self.line_text(line)),
            )
        } else {
            (selection.range().end, self.selected_text())
        };
        self.edit_and_move(at..at, &text, text.len() as isize);
    }

    /// Elimina le righe toccate dalla selezione e mantiene la colonna.
    pub fn delete_lines(&mut self) {
        let column = self.column_of(self.selection.head);
        let (first, last) = self.selected_lines().into_inner();
        let mut range = self.line_start(first)..self.line_end(last);
        // Dell'ultima riga va tolto l'a capo che la precede.
        if last + 1 == self.line_count() {
            range.start = range.start.saturating_sub(1);
        }
        self.edit_and_move(range, "", 0);
        let line = first.min(self.line_count() - 1);
        self.select_after_edit(Selection::cursor(self.offset_at(line, column)));
    }

    /// Scambia le righe selezionate con quella sopra o sotto.
    pub fn move_lines(&mut self, down: bool) {
        let (first, last) = self.selected_lines().into_inner();
        if (down && last + 1 == self.line_count()) || (!down && first == 0) {
            return;
        }
        let block = self.slice(self.line_start(first)..self.content_end(last));
        if down {
            let next = self.line_text(last + 1);
            let range = self.line_start(first)..self.content_end(last + 1);
            self.edit_and_move(range, &format!("{next}\n{block}"), next.len() as isize + 1);
        } else {
            let previous = self.line_text(first - 1);
            let range = self.line_start(first - 1)..self.content_end(last);
            let distance = -(previous.len() as isize + 1);
            self.edit_and_move(range, &format!("{block}\n{previous}"), distance);
        }
    }

    /// Sostituisce `range` e sposta la selezione attuale di `distance` byte.
    fn edit_and_move(&mut self, range: Range<usize>, text: &str, distance: isize) {
        let Selection { anchor, head } = self.selection;
        self.replace(range, text, EditKind::Other);
        self.select_after_edit(Selection {
            anchor: anchor.saturating_add_signed(distance),
            head: head.saturating_add_signed(distance),
        });
    }

    /// Come `set_selection`, ma anche "ripeti" tornerà qui.
    fn select_after_edit(&mut self, selection: Selection) {
        self.set_selection(selection);
        if let Some(last) = self.undo.last_mut() {
            last.after = self.selection;
        }
    }

    fn content_end(&self, line: usize) -> usize {
        self.line_start(line) + self.line_text(line).len()
    }

    /// Se la selezione finisce a inizio riga, quella riga è esclusa.
    fn selected_lines(&self) -> std::ops::RangeInclusive<usize> {
        let range = self.selection.range();
        let first = self.line_of(range.start);
        let last = self.line_of(range.end);
        if last > first && self.line_start(last) == range.end {
            first..=last - 1
        } else {
            first..=last
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(mut transaction) = self.undo.pop() else {
            return false;
        };
        for change in transaction.changes.iter_mut().rev() {
            let end = change.start + change.inserted.len();
            let lost = self.splice(change.start..end, &change.removed);
            self.restored
                .extend(std::mem::replace(&mut change.lost, lost));
        }
        self.set_selection(transaction.before);
        self.redo.push(transaction);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(mut transaction) = self.redo.pop() else {
            return false;
        };
        for change in &mut transaction.changes {
            let end = change.start + change.removed.len();
            let lost = self.splice(change.start..end, &change.inserted);
            self.restored
                .extend(std::mem::replace(&mut change.lost, lost));
        }
        self.set_selection(transaction.after);
        self.undo.push(transaction);
        true
    }

    fn can_merge(&self, range: &Range<usize>, text: &str, kind: EditKind) -> bool {
        let Some(last) = self.undo.last() else {
            return false;
        };
        // Unire a una transazione già salvata farebbe sembrare pulito il documento.
        if last.kind != kind || !self.redo.is_empty() || self.saved_at == Some(self.undo.len()) {
            return false;
        }
        let cursor = last.after.head;
        match kind {
            EditKind::Typing => {
                let after_space = last
                    .changes
                    .last()
                    .is_some_and(|change| change.inserted.ends_with(char::is_whitespace));
                let starts_word = after_space && !text.starts_with(char::is_whitespace);
                range.is_empty() && range.start == cursor && !text.contains('\n') && !starts_word
            }
            EditKind::Deleting => {
                last.after == self.selection && (range.end == cursor || range.start == cursor)
            }
            EditKind::Composing => true,
            EditKind::Other => false,
        }
    }

    /// Chiude il gruppo corrente: la prossima modifica si annulla da sola.
    pub fn seal_undo_group(&mut self) {
        if let Some(last) = self.undo.last_mut() {
            last.kind = EditKind::Other;
        }
    }

    fn record(
        &mut self,
        changes: Vec<Change>,
        before: Selection,
        after: Selection,
        kind: EditKind,
        merge: bool,
    ) {
        if merge && let Some(last) = self.undo.last_mut() {
            last.changes.extend(changes);
            last.after = after;
        } else {
            // Il punto salvato era tra i passi annullati, che ora spariscono.
            if self.saved_at.is_some_and(|saved| saved > self.undo.len()) {
                self.saved_at = None;
            }
            self.redo.clear();
            self.undo.push(Transaction {
                changes,
                before,
                after,
                kind,
            });
        }
        self.selection = after;
        self.goal_column = None;
    }

    fn apply(&mut self, range: Range<usize>, text: &str) -> Change {
        let removed = self.slice(range.clone());
        let start = range.start;
        let lost = self.splice(range, text);
        Change {
            start,
            removed,
            inserted: text.to_owned(),
            lost,
        }
    }

    /// Le modifiche dall'ultima chiamata, in ordine: l'intervallo tolto e i byte inseriti
    /// al suo posto. Serve a spostare ciò che indica un punto del testo. Non comprende
    /// quelle dei registri, né un file riletto dal disco.
    pub fn take_changes(&mut self) -> Vec<(Range<usize>, usize)> {
        std::mem::take(&mut self.changes)
    }

    /// Segue queste righe mentre il testo cambia, al posto di quelle di prima.
    pub fn track_lines(&mut self, lines: impl IntoIterator<Item = usize>) {
        self.tracked = lines.into_iter().map(|line| (line, Some(line))).collect();
        self.lost.clear();
        self.restored.clear();
    }

    /// Le righe passate a [`Document::track_lines`] e dove sono ora. `None` se non ci sono
    /// più. Vale anche per un file riletto dal disco, non per i registri.
    pub fn tracked_lines(&self) -> &[(usize, Option<usize>)] {
        &self.tracked
    }

    /// Le righe passate a [`Document::track_lines`] che non ci sono più, con un numero che
    /// le riconosce se la modifica si annulla.
    pub fn lost_lines(&self) -> &[(usize, u64)] {
        &self.lost
    }

    /// Le righe sparite che annullando, o ripetendo, sono tornate: il numero dato da
    /// [`Document::lost_lines`] e dove sono ora. Bisogna ricominciare a seguirle.
    pub fn restored_lines(&self) -> &[(u64, usize)] {
        &self.restored
    }

    /// Da chiamare prima di sostituire `range` con `text`. Restituisce le righe sparite.
    fn move_tracked(&mut self, range: &Range<usize>, text: &str) -> Vec<Lost> {
        if self.tracked.is_empty() && self.restored.is_empty() {
            return Vec::new();
        }
        let (first, last) = (self.line_of(range.start), self.line_of(range.end));
        let inserted = text.matches('\n').count();
        let tracked = self.tracked.iter().filter_map(|(_, line)| *line);
        let mut lines = tracked.chain(self.restored.iter().map(|(_, line)| *line));
        let touched = lines.any(|line| (first..=last).contains(&line));
        let (old, new) = match touched {
            true => {
                let (start, end) = (self.line_start(first), self.content_end(last));
                let before = self.slice(start..range.start);
                let after = self.slice(range.end..end);
                (self.slice(start..end), format!("{before}{text}{after}"))
            }
            false => Default::default(),
        };
        let moves = LineMoves::new(&old, &new);
        let moved = |line: usize| match line {
            line if line > last => Some(line - last + first + inserted),
            line if line >= first => moves.find(line - first).map(|at| first + at),
            unchanged => Some(unchanged),
        };
        let mut lost = Vec::new();
        for (from, line) in &mut self.tracked {
            let Some(before) = *line else {
                continue;
            };
            *line = moved(before);
            if line.is_none() {
                let id = next_version();
                self.lost.push((*from, id));
                lost.push((id, before));
            }
        }
        self.restored.retain_mut(|(_, line)| {
            let now = moved(*line);
            *line = now.unwrap_or_default();
            now.is_some()
        });
        lost
    }

    /// Restituisce le righe seguite che sono sparite.
    fn splice(&mut self, range: Range<usize>, text: &str) -> Vec<Lost> {
        let lost = self.move_tracked(&range, text);
        self.will_change(range.start);
        // Nessuno le sta prendendo.
        if self.changes.len() >= MAX_CHANGES {
            self.changes.clear();
        }
        self.changes.push((range.clone(), text.len()));
        let start = self.rope.byte_to_char(range.start);
        let end = self.rope.byte_to_char(range.end);
        self.rope.remove(start..end);
        self.rope.insert(start, text);
        lost
    }
}

/// Dove finisce `offset` dopo le modifiche, ordinate e non sovrapposte.
fn shift(offset: usize, edits: &[TextEdit]) -> usize {
    let mut delta = 0isize;
    for edit in edits {
        if edit.range.end <= offset {
            delta += edit.text.len() as isize - edit.range.len() as isize;
        } else {
            if edit.range.start < offset {
                let inside = (offset - edit.range.start).min(edit.text.len());
                return edit.range.start.strict_add_signed(delta) + inside;
            }
            break;
        }
    }
    offset.strict_add_signed(delta)
}

/// Dove finiscono le righe di un pezzo di testo sostituito da un altro.
struct LineMoves<'a> {
    old: Vec<&'a str>,
    new: Vec<&'a str>,
    /// Righe uguali all'inizio e alla fine.
    prefix: usize,
    suffix: usize,
}

impl<'a> LineMoves<'a> {
    fn new(old: &'a str, new: &'a str) -> Self {
        let old: Vec<_> = old.split('\n').collect();
        let new: Vec<_> = new.split('\n').collect();
        let same = |(old, new): &(&&str, &&str)| old == new;
        let prefix = old.iter().zip(&new).take_while(same).count();
        let rest = (old[prefix..].iter().rev()).zip(new[prefix..].iter().rev());
        let suffix = rest.take_while(same).count();
        Self {
            old,
            new,
            prefix,
            suffix,
        }
    }

    fn find(&self, line: usize) -> Option<usize> {
        if line < self.prefix {
            return Some(line);
        }
        if line >= self.old.len() - self.suffix {
            return Some(line + self.new.len() - self.old.len());
        }
        let old = &self.old[self.prefix..self.old.len() - self.suffix];
        let new = &self.new[self.prefix..self.new.len() - self.suffix];
        let line = line - self.prefix;
        // Una riga spostata o rientrata. Tra più righe uguali conta l'ordine.
        let text = old[line].trim();
        let equal = |other: &&str| !text.is_empty() && other.trim() == text;
        let earlier = old[..line].iter().filter(|other| equal(other)).count();
        let mut found = (0..new.len()).filter(|at| equal(&new[*at]));
        let at = match found.nth(earlier) {
            Some(at) => at,
            None if new.is_empty() => return None,
            // Righe riscritte, spezzate o unite: gli estremi restano estremi.
            None if old.len() == new.len() => line,
            None if line == 0 => 0,
            None if line + 1 == old.len() => new.len() - 1,
            None => return None,
        };
        Some(self.prefix + at)
    }
}
