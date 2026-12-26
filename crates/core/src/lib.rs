//! Modello di testo dell'editor, indipendente dalla UI.
//!
//! Tutte le posizioni pubbliche sono offset in byte UTF-8 nel documento.

mod display;
mod document;
mod file;
mod movement;
mod search;
mod syntax;

pub use display::DisplayLine;
pub use document::{Document, EditError, EditKind, Selection, TextEdit};
pub use file::{LineEnding, read as read_file, write as write_file};
pub use movement::Movement;
pub use search::{Matches, Query, Replacement, SearchOptions, literal};
pub use syntax::{Token, TokenKind};
