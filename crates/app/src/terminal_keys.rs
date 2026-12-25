//! Traduce tasti e mouse nelle sequenze che si aspettano i programmi da terminale.

use alacritty_terminal::term::TermMode;
use gpui::{Keystroke, Modifiers};

/// Come xterm: 1 più un bit per ogni modificatore.
fn code(modifiers: &Modifiers) -> u8 {
    1 + u8::from(modifiers.shift) + 2 * u8::from(modifiers.alt) + 4 * u8::from(modifiers.control)
}

/// `None` se il tasto scrive del testo, che arriva dal metodo di input, o se non è per il
/// terminale.
pub fn encode(keystroke: &Keystroke, mode: TermMode) -> Option<String> {
    let Keystroke {
        modifiers,
        key,
        key_char,
    } = keystroke;
    if modifiers.platform {
        return None;
    }
    let code = code(modifiers);
    let letter = |letter: char| match code {
        1 if mode.contains(TermMode::APP_CURSOR) => format!("\x1bO{letter}"),
        1 => format!("\x1b[{letter}"),
        _ => format!("\x1b[1;{code}{letter}"),
    };
    let number = |number: u8| match code {
        1 => format!("\x1b[{number}~"),
        _ => format!("\x1b[{number};{code}~"),
    };
    // I primi quattro tasti funzione hanno una forma propria.
    let function = |letter: char| match code {
        1 => format!("\x1bO{letter}"),
        _ => format!("\x1b[1;{code}{letter}"),
    };
    let escape = if modifiers.alt { "\x1b" } else { "" };
    Some(match key.as_str() {
        "up" => letter('A'),
        "down" => letter('B'),
        "right" => letter('C'),
        "left" => letter('D'),
        "home" => letter('H'),
        "end" => letter('F'),
        "insert" => number(2),
        "delete" => number(3),
        "pageup" => number(5),
        "pagedown" => number(6),
        "f1" => function('P'),
        "f2" => function('Q'),
        "f3" => function('R'),
        "f4" => function('S'),
        "f5" => number(15),
        "f6" => number(17),
        "f7" => number(18),
        "f8" => number(19),
        "f9" => number(20),
        "f10" => number(21),
        "f11" => number(23),
        "f12" => number(24),
        "enter" => format!("{escape}\r"),
        "tab" if modifiers.shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "escape" => "\x1b".into(),
        "backspace" if modifiers.control => "\x08".into(),
        "backspace" => format!("{escape}\x7f"),
        // Su Windows AltGr è ctrl+alt: se scrive un carattere, è testo.
        _ if modifiers.control && modifiers.alt && key_char.is_some() => return None,
        "space" if modifiers.control => format!("{escape}\0"),
        key if modifiers.control && !modifiers.shift => {
            let [byte] = key.as_bytes() else { return None };
            let control = match byte {
                b'a'..=b'z' | b'[' | b'\\' | b']' => byte & 0x1f,
                b'/' | b'-' => 0x1f,
                _ => return None,
            };
            format!("{escape}{}", control as char)
        }
        // Su macOS Opzione serve a scrivere altri caratteri.
        key if modifiers.alt && !modifiers.control && !cfg!(target_os = "macos") => {
            let text = match key {
                "space" => " ",
                _ => key_char.as_deref().unwrap_or(key),
            };
            if text.chars().count() != 1 {
                return None;
            }
            match modifiers.shift {
                true => format!("\x1b{}", text.to_uppercase()),
                false => format!("\x1b{text}"),
            }
        }
        _ => return None,
    })
}

/// Toglie ciò che potrebbe far eseguire il testo incollato prima di averlo visto.
pub fn paste(text: &str, mode: TermMode) -> String {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""))
    } else {
        text
    }
}

/// Un evento del mouse per i programmi che lo chiedono. Riga e colonna partono da 0.
pub fn mouse(button: u8, pressed: bool, column: usize, row: usize, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed { 'M' } else { 'm' };
        return format!("\x1b[<{button};{};{}{end}", column + 1, row + 1).into_bytes();
    }
    // La forma vecchia non arriva oltre la colonna 223.
    if column > 222 || row > 222 {
        return Vec::new();
    }
    let button = if pressed { button } else { 3 };
    let position = [column, row].map(|value| value as u8 + 33);
    vec![0x1b, b'[', b'M', 32 + button, position[0], position[1]]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(keys: &'static str) -> Option<String> {
        encode(&Keystroke::parse(keys).unwrap(), TermMode::NONE)
    }

    #[test]
    fn keys_become_sequences() {
        for (keys, expected) in [
            ("up", "\x1b[A"),
            ("ctrl-left", "\x1b[1;5D"),
            ("ctrl-c", "\x03"),
            ("ctrl-[", "\x1b"),
            ("shift-tab", "\x1b[Z"),
            ("alt-backspace", "\x1b\x7f"),
            ("delete", "\x1b[3~"),
            ("f1", "\x1bOP"),
            ("f5", "\x1b[15~"),
            ("ctrl-space", "\0"),
        ] {
            assert_eq!(key(keys).as_deref(), Some(expected), "{keys}");
        }
        // Testo semplice e scorciatoie dell'editor.
        assert_eq!(key("a"), None);
        assert_eq!(key("ctrl-shift-a"), None);
        let up = Keystroke::parse("up").unwrap();
        assert_eq!(encode(&up, TermMode::APP_CURSOR).as_deref(), Some("\x1bOA"));
    }

    #[test]
    fn pasted_text_cannot_leave_the_brackets() {
        let text = "a\nb\x1b[201~c";
        assert_eq!(
            paste(text, TermMode::BRACKETED_PASTE),
            "\x1b[200~a\rb[201~c\x1b[201~"
        );
        assert_eq!(paste("a\r\nb", TermMode::NONE), "a\rb");
    }

    #[test]
    fn mouse_reports_have_two_forms() {
        assert_eq!(mouse(0, false, 4, 2, TermMode::SGR_MOUSE), b"\x1b[<0;5;3m");
        assert_eq!(mouse(0, true, 0, 0, TermMode::NONE), b"\x1b[M !!");
        assert!(mouse(0, true, 300, 0, TermMode::NONE).is_empty());
    }
}
