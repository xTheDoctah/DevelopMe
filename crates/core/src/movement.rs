use unicode_segmentation::UnicodeSegmentation;

use crate::Document;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Movement {
    Left,
    Right,
    WordLeft,
    WordRight,
    /// Righe da percorrere: negativo verso l'alto.
    Lines(isize),
    LineStart,
    LineEnd,
    DocumentStart,
    DocumentEnd,
}

impl Document {
    pub(crate) fn target(&self, from: usize, movement: Movement) -> usize {
        let line = self.line_of(from);
        let start = self.line_start(line);
        let text = self.line_text(line);
        let column = from - start;
        match movement {
            Movement::Left if column == 0 => from.saturating_sub(1),
            Movement::Left => start + previous_grapheme(&text, column),
            Movement::Right if column >= text.len() => (from + 1).min(self.len()),
            Movement::Right => start + next_grapheme(&text, column),
            Movement::WordLeft if column == 0 => from.saturating_sub(1),
            Movement::WordLeft => {
                start
                    + text
                        .split_word_bound_indices()
                        .rfind(|(index, word)| *index < column && !word.trim().is_empty())
                        .map_or(0, |(index, _)| index)
            }
            Movement::WordRight if column >= text.len() => (from + 1).min(self.len()),
            Movement::WordRight => {
                start
                    + text
                        .split_word_bound_indices()
                        .map(|(index, word)| (index + word.len(), word))
                        .find(|(end, word)| *end > column && !word.trim().is_empty())
                        .map_or(text.len(), |(end, _)| end)
            }
            Movement::Lines(_) => unreachable!("gestito da move_cursor, che conosce la colonna"),
            Movement::LineStart => {
                let indent = text.len() - text.trim_start().len();
                start + if column == indent { 0 } else { indent }
            }
            Movement::LineEnd => start + text.len(),
            Movement::DocumentStart => 0,
            Movement::DocumentEnd => self.len(),
        }
    }
}

fn previous_grapheme(text: &str, column: usize) -> usize {
    text[..column]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(index, _)| index)
}

fn next_grapheme(text: &str, column: usize) -> usize {
    text[column..]
        .graphemes(true)
        .next()
        .map_or(text.len(), |grapheme| column + grapheme.len())
}
