//! Modello di testo dell'editor, indipendente dalla UI.
//!
//! Tutte le posizioni pubbliche sono offset in byte UTF-8 nel documento.

mod display;
mod document;
mod file;
mod movement;

pub use display::DisplayLine;
pub use document::{Document, EditError, EditKind, Selection, TextEdit};
pub use file::{LineEnding, write as write_file};
pub use movement::Movement;

pub const TAB_WIDTH: usize = 4;
