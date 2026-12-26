//! Legge le voci di un elenco Markdown con le caselle.

use std::{collections::HashMap, ops::Range};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Todo,
    Doing,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Riconosce la voce anche se nel file si sposta: il testo e quante uguali la precedono.
    pub key: String,
    pub title: String,
    /// L'ultimo titolo che la precede.
    pub section: String,
    pub state: State,
    /// La voce con le righe rientrate sotto di lei.
    pub block: Range<usize>,
    /// Il carattere tra le parentesi quadre.
    mark: Range<usize>,
}

pub fn parse(text: &str) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    // Le voci che possono ancora avere righe sotto, con il loro rientro.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut section = String::new();
    let mut fence: Option<&str> = None;
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let end = start + line.len();
        let content = line.trim();
        let indent = line.len() - line.trim_start().len();
        if !content.is_empty() {
            open.retain(|(_, parent)| indent > *parent);
            for (index, _) in &open {
                items[*index].block.end = end;
            }
        }
        let is_fence = ["```", "~~~"].into_iter().find(|f| content.starts_with(f));
        match (fence, is_fence) {
            (None, Some(_)) => fence = is_fence,
            (Some(opened), Some(found)) if opened == found => fence = None,
            (Some(_), _) => {}
            (None, None) => {
                if let Some(title) = heading(content) {
                    section = title.to_owned();
                } else if let Some((at, state, title)) = checkbox(content) {
                    let same = seen.entry(title.to_owned()).or_default();
                    let at = start + indent + at;
                    open.push((items.len(), indent));
                    items.push(Item {
                        key: format!("{same}:{title}"),
                        title: title.to_owned(),
                        section: section.clone(),
                        state,
                        block: start..end,
                        mark: at..at + 1,
                    });
                    *same += 1;
                }
            }
        }
        start = end;
    }
    items
}

/// Il testo con un altro stato per una voce. Tutto il resto non cambia.
pub fn mark(text: &str, item: &Item, state: State) -> String {
    let mark = match state {
        State::Todo => " ",
        State::Doing => "~",
        State::Done => "x",
    };
    let mut text = text.to_owned();
    text.replace_range(item.mark.clone(), mark);
    text
}

fn heading(line: &str) -> Option<&str> {
    let title = line.trim_start_matches('#');
    let level = line.len() - title.len();
    (1..=6).contains(&level).then_some(())?;
    title.strip_prefix(' ').map(str::trim)
}

/// Dove sta il segno, lo stato e il testo di una riga come `- [ ] testo` o `1. [x] testo`.
fn checkbox(line: &str) -> Option<(usize, State, &str)> {
    let number = line.len()
        - line
            .trim_start_matches(|ch: char| ch.is_ascii_digit())
            .len();
    let bullets: &[char] = if number > 0 {
        &['.', ')']
    } else {
        &['-', '*', '+']
    };
    let rest = line[number..].strip_prefix(bullets)?;
    let rest = rest.strip_prefix(' ')?.trim_start().strip_prefix('[')?;
    let state = match rest.chars().next()? {
        ' ' => State::Todo,
        '~' | '/' => State::Doing,
        'x' | 'X' => State::Done,
        _ => return None,
    };
    let title = rest[1..].strip_prefix("] ")?.trim();
    (!title.is_empty()).then_some((line.len() - rest.len(), state, title))
}
