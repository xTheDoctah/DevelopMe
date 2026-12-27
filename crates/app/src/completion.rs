//! L'elenco dei suggerimenti sotto il cursore: parole chiave del linguaggio e nomi già
//! presenti in questo e negli altri file aperti. Non conosce i tipi.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
};

use developme_core::{Document, TokenKind};
use gpui::{
    App, Context, Entity, Global, IntoElement, MouseButton, Pixels, Point, anchored, deferred, div,
    prelude::*, px,
};

use crate::{editor::Editor, theme::Colors, widgets::popup};

/// Con un server, dopo il filtro.
const MAX_OFFERED: usize = 200;
/// Attorno al cursore, in byte: nei file enormi contano i nomi vicini.
const NEARBY: usize = 200_000;
const MAX_ITEMS: usize = 50;
const MAX_VISIBLE: usize = 10;

/// Le parole dei file aperti da quando è partito l'editor.
#[derive(Default)]
struct OpenWords(HashMap<PathBuf, Rc<HashSet<String>>>);

impl Global for OpenWords {}

/// Da chiamare quando si apre, si mostra o si salva un file.
pub fn remember_words(editor: &Entity<Editor>, cx: &mut App) {
    let document = &editor.read(cx).document;
    let Some(path) = document.path().map(PathBuf::from) else {
        return;
    };
    if document.keywords().is_none() || document.len() > NEARBY * 2 {
        return;
    }
    let text = document.text();
    let words = words(&text).map(|(_, word)| word.to_owned()).collect();
    (cx.default_global::<OpenWords>().0).insert(path, Rc::new(words));
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

/// Le parole che possono essere nomi, con la loro posizione.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let parts = text.split(|ch| !is_word(ch));
    parts
        .map(move |word| (word.as_ptr() as usize - text.as_ptr() as usize, word))
        .filter(|(_, word)| word.len() > 2 && !word.starts_with(|ch: char| ch.is_ascii_digit()))
}

/// Quanto una parola somiglia a ciò che si è scritto: meno è meglio.
fn distance(word: &str, typed: &str) -> Option<u8> {
    if word.starts_with(typed) {
        return Some(0);
    }
    let mut letters = word.chars().flat_map(char::to_lowercase).peekable();
    let mut wanted = typed.chars().flat_map(char::to_lowercase).peekable();
    if letters.peek() != wanted.peek() {
        return None;
    }
    let mut skipped = false;
    for ch in wanted {
        loop {
            match letters.next() {
                Some(letter) if letter == ch => break,
                Some(_) => skipped = true,
                None => return None,
            }
        }
    }
    Some(if skipped { 2 } else { 1 })
}

/// Un suggerimento.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub label: String,
    /// Per esempio il modulo da importare. Può essere vuoto.
    pub detail: String,
    pub kind: &'static str,
    pub insert: String,
    /// Da qui al cursore il testo si sostituisce con `insert`.
    pub from: usize,
    pub sort: String,
    /// La voce come l'ha mandata il server, per chiedergli il resto quando si accetta.
    pub data: Option<serde_json::Value>,
}

impl Item {
    fn word(word: &str, from: usize) -> Self {
        Self {
            label: word.into(),
            detail: String::new(),
            kind: "",
            insert: word.into(),
            from,
            sort: String::new(),
            data: None,
        }
    }
}

/// Dove comincia la parola che finisce al cursore.
pub fn word_start(document: &Document) -> usize {
    let cursor = document.selection().head;
    let line = document.slice(document.line_start(document.line_of(cursor))..cursor);
    cursor - (line.len() - line.trim_end_matches(is_word).len())
}

/// `offset` sta in un commento o in una stringa.
fn in_text(document: &Document, offset: usize) -> bool {
    let row = document.line_of(offset);
    let column = offset - document.line_start(row);
    let tokens = document.highlight(row..row + 1);
    tokens.iter().flatten().any(|token| {
        matches!(token.kind, TokenKind::Comment | TokenKind::String)
            && token.range.contains(&column)
    })
}

/// Il cursore è alla fine di un nome che si sta scrivendo, non di un numero né di un testo.
pub fn is_name(document: &Document) -> bool {
    let start = word_start(document);
    let word = document.slice(start..document.selection().head);
    let first = word.chars().next();
    first.is_some_and(|ch| !ch.is_ascii_digit()) && !in_text(document, start)
}

pub struct Completion {
    /// Dove comincia la parola da completare.
    pub start: usize,
    pub items: Vec<Item>,
    pub selected: usize,
    /// Tutto ciò che ha risposto il server. Assente per le parole dei file.
    pub known: Option<Rc<Vec<Item>>>,
    /// Scrivendo ancora, il server potrebbe rispondere altro.
    pub incomplete: bool,
}

impl Completion {
    /// `asked` se l'ha chiesto l'utente: altrimenti compare solo quando è probabile che
    /// serva, per non intercettare Invio e frecce.
    pub fn new(document: &Document, asked: bool, cx: &App) -> Option<Self> {
        let keywords = document.keywords();
        if !document.selection().is_empty() || (keywords.is_none() && !asked) {
            return None;
        }
        let cursor = document.selection().head;
        let start = word_start(document);
        let typed = &document.slice(start..cursor);
        if !asked {
            let is_number = typed.starts_with(|ch: char| ch.is_ascii_digit());
            let complete = keywords.iter().flatten().any(|keyword| keyword == typed);
            if typed.chars().count() < 2 || is_number || complete || in_text(document, start) {
                return None;
            }
        }

        let from = document.clip(start.saturating_sub(NEARBY));
        let to = document.clip((cursor + NEARBY).min(document.len()));
        let nearby = document.slice(from..to);
        // Per ogni parola: somiglianza, provenienza e distanza dal cursore.
        let mut found: HashMap<&str, (u8, u8, usize)> = HashMap::new();
        let mut add = |word, source, far| {
            if word == typed {
                return;
            }
            if let Some(distance) = distance(word, typed) {
                let rank = (distance, source, far);
                let known = found.entry(word).or_insert(rank);
                *known = rank.min(*known);
            }
        };
        for (at, word) in words(&nearby) {
            // Quella che si sta scrivendo non è un suggerimento.
            if from + at != start {
                // È già un nome intero: Invio deve andare a capo.
                if word == typed && !asked {
                    return None;
                }
                add(word, 0, (from + at).abs_diff(start));
            }
        }
        for keyword in keywords.iter().flatten() {
            add(keyword, 1, 0);
        }
        let extension = document.path().and_then(|path| path.extension());
        let open = cx.try_global::<OpenWords>();
        for (path, words) in open.iter().flat_map(|open| &open.0) {
            if path.extension() == extension && Some(path.as_path()) != document.path() {
                words.iter().for_each(|word| add(word, 2, 0));
            }
        }
        let mut items: Vec<_> = found.into_iter().collect();
        items.sort_by(|(a, rank), (b, other)| rank.cmp(other).then_with(|| a.cmp(b)));
        items.truncate(MAX_ITEMS);
        (!items.is_empty()).then(|| Self {
            start,
            items: (items.iter())
                .map(|(word, _)| Item::word(word, start))
                .collect(),
            selected: 0,
            known: None,
            incomplete: false,
        })
    }

    /// Tra le risposte del server, quelle che somigliano a ciò che si è scritto.
    pub fn offered(
        document: &Document,
        known: Rc<Vec<Item>>,
        incomplete: bool,
        asked: bool,
    ) -> Option<Self> {
        if !document.selection().is_empty() {
            return None;
        }
        let start = word_start(document);
        let typed = document.slice(start..document.selection().head);
        // È già un nome intero: Invio deve andare a capo.
        if !asked && !typed.is_empty() && known.iter().any(|item| item.label == typed) {
            return None;
        }
        let mut found: Vec<_> = known
            .iter()
            .filter_map(|item| Some((distance(&item.label, &typed)?, item)))
            .collect();
        found.sort_by(|(a, item), (b, other)| {
            (a, &item.sort, &item.label).cmp(&(b, &other.sort, &other.label))
        });
        found.truncate(MAX_OFFERED);
        let items: Vec<_> = found.into_iter().map(|(_, item)| item.clone()).collect();
        (!items.is_empty()).then_some(Self {
            start,
            items,
            selected: 0,
            known: Some(known),
            incomplete,
        })
    }

    pub fn select(&mut self, rows: isize) {
        let count = self.items.len() as isize;
        self.selected = (self.selected as isize + rows).rem_euclid(count) as usize;
    }

    pub fn menu(
        &self,
        position: Point<Pixels>,
        colors: Colors,
        cx: &mut Context<Editor>,
    ) -> impl IntoElement + use<> {
        let first = (self.selected + 1).saturating_sub(MAX_VISIBLE);
        let items = self.items.iter().enumerate().skip(first).take(MAX_VISIBLE);
        let rows = items.map(|(index, item)| {
            div()
                .flex()
                .gap_3()
                .px_2()
                .when(index == self.selected, |row| row.bg(colors.selection))
                .hover(move |row| row.bg(colors.hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.accept_completion(index, window, cx);
                    }),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w(px(320.))
                        .truncate()
                        .child(item.label.clone()),
                )
                .when(!item.kind.is_empty(), |row| {
                    let kind = div().flex_none().text_color(colors.muted);
                    row.child(kind.child(item.kind))
                })
                .when(!item.detail.is_empty(), |row| {
                    let detail = div().flex_1().min_w_0().truncate();
                    row.child(detail.text_color(colors.muted).child(item.detail.clone()))
                })
        });
        let rows: Vec<_> = rows.collect();
        let menu = popup(colors)
            .debug_selector(|| "completion".into())
            .occlude()
            .min_w(px(180.))
            .max_w(px(560.))
            .py_1()
            .children(rows);
        deferred(anchored().position(position).snap_to_window().child(menu)).with_priority(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similar_words_are_ranked() {
        assert_eq!(distance("salva_tutto", "sal"), Some(0));
        assert_eq!(distance("Salva", "sal"), Some(1));
        assert_eq!(distance("salva_tutto", "stu"), Some(2));
        assert_eq!(distance("tutto_salva", "sal"), None);
        assert_eq!(distance("sa", "sal"), None);
    }

    #[test]
    fn words_have_positions() {
        let found: Vec<_> = words("let è_così = 12px + ab;").collect();
        assert_eq!(found, [(0, "let"), (4, "è_così")]);
    }
}
