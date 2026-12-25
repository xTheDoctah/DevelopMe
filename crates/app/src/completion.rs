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

pub struct Completion {
    /// Dove comincia la parola da completare.
    pub start: usize,
    pub items: Vec<String>,
    pub selected: usize,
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
        let row = document.line_of(cursor);
        let line_start = document.line_start(row);
        let line = document.slice(line_start..cursor);
        let typed = &line[line.trim_end_matches(is_word).len()..];
        let start = cursor - typed.len();
        if !asked {
            let column = start - line_start;
            let tokens = document.highlight(row..row + 1);
            let in_text = tokens.iter().flatten().any(|token| {
                matches!(token.kind, TokenKind::Comment | TokenKind::String)
                    && token.range.contains(&column)
            });
            let is_number = typed.starts_with(|ch: char| ch.is_ascii_digit());
            let complete = keywords.iter().flatten().any(|keyword| *keyword == typed);
            if typed.chars().count() < 2 || in_text || is_number || complete {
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
            items: items.iter().map(|(word, _)| (*word).to_owned()).collect(),
            selected: 0,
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
        let rows = items.map(|(index, word)| {
            div()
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
                .child(word.clone())
        });
        let rows: Vec<_> = rows.collect();
        let menu = popup(colors)
            .debug_selector(|| "completion".into())
            .occlude()
            .min_w(px(180.))
            .max_w(px(480.))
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
