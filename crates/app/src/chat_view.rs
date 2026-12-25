//! Disegna i messaggi di una conversazione, con il Markdown che usano gli assistenti.

use std::{ops::Range, rc::Rc};

use developme_plugin_api::{ChatEntry, ChatKind};
use gpui::{
    AnyElement, App, ClipboardItem, Div, FontWeight, HighlightStyle, SharedString, StyledText,
    Window, div, prelude::*, px,
};

use crate::{
    docks::hint,
    icons,
    settings::Settings,
    theme::{self, Colors},
    widgets::{self, icon_button, primary_button},
};

/// Chiamata con il valore del pulsante premuto.
pub type Press = Rc<dyn Fn(&String, &mut Window, &mut App)>;

/// Oltre, un blocco di codice si accorcia: copiandolo si ha tutto.
const MAX_LINES: usize = 200;

pub fn entry(index: usize, entry: &ChatEntry, press: Press, cx: &App) -> AnyElement {
    let colors = theme::colors(cx);
    let font = SharedString::from(cx.global::<Settings>().editor_font().to_owned());
    let title_color = match entry.kind {
        ChatKind::Error => colors.error,
        ChatKind::Question => colors.text,
        _ => colors.muted,
    };
    let title = (!entry.title.is_empty()).then(|| {
        div()
            .text_color(title_color)
            .when(entry.kind == ChatKind::Question, |title| {
                title.font_weight(FontWeight::SEMIBOLD)
            })
            .child(entry.title.clone())
    });
    let blocks = parse(&entry.text).into_iter().enumerate();
    let blocks: Vec<_> = blocks
        .map(|(part, block)| draw(index, part, block, &font, colors))
        .collect();
    let buttons = entry.buttons.iter().enumerate().map(|(number, button)| {
        let make = if number == 0 {
            primary_button
        } else {
            widgets::button
        };
        let (value, selector) = (button.value.clone(), format!("button-{}", button.value));
        let press = press.clone();
        make(("chat-button", number), button.title.clone(), colors)
            .debug_selector(|| selector)
            .on_click(move |_, window, cx| press(&value, window, cx))
    });
    let buttons: Vec<_> = buttons.collect();
    let copy = (entry.kind == ChatKind::Assistant && !entry.text.is_empty()).then(|| {
        div()
            .flex()
            .child(copy_button(index, 0, &entry.text, colors))
    });
    let body = div()
        .flex()
        .flex_col()
        .gap_2()
        .min_w_0()
        .children(title)
        .children(blocks)
        .when(!buttons.is_empty(), |body| {
            body.child(div().flex().flex_wrap().gap_2().children(buttons))
        })
        .children(copy);
    let framed = |body: Div| body.p_2().rounded(px(6.)).border_1();
    div()
        .id(("entry", index))
        .w_full()
        .px_3()
        .py_1()
        .child(match entry.kind {
            ChatKind::User => framed(body)
                .bg(colors.pressed())
                .border_color(gpui::transparent_black()),
            ChatKind::Question => framed(body).border_color(colors.accent),
            ChatKind::Error => framed(body).border_color(colors.error),
            ChatKind::Assistant | ChatKind::Tool => body,
        })
        .into_any_element()
}

fn copy_button(index: usize, part: usize, text: &str, colors: Colors) -> impl IntoElement + use<> {
    let text = text.to_owned();
    let id = SharedString::from(format!("copy-{index}-{part}"));
    icon_button(id, icons::COPY, colors.muted, 22., colors)
        .tooltip(hint("Copia".into()))
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
}

#[derive(Debug, PartialEq)]
enum Block {
    Text(String),
    Heading(String),
    Code { language: String, code: String },
}

/// Un blocco di codice ancora aperto vale fino alla fine: il resto sta arrivando.
fn parse(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph = String::new();
    let mut lines = text.lines();
    let flush = |paragraph: &mut String, blocks: &mut Vec<Block>| {
        let text = std::mem::take(paragraph);
        if !text.trim().is_empty() {
            blocks.push(Block::Text(text.trim_end().to_owned()));
        }
    };
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let ticks = trimmed.len() - trimmed.trim_start_matches('`').len();
        if ticks >= 3 && !trimmed[ticks..].contains('`') {
            flush(&mut paragraph, &mut blocks);
            let indent = line.len() - trimmed.len();
            let mut code = Vec::new();
            for line in lines.by_ref() {
                let end = line.trim();
                if end.len() >= ticks && end.chars().all(|ch| ch == '`') {
                    break;
                }
                // Dentro un elenco il codice è rientrato come il suo inizio.
                let spaces = line.len() - line.trim_start_matches(' ').len();
                code.push(&line[spaces.min(indent)..]);
            }
            blocks.push(Block::Code {
                language: trimmed[ticks..].trim().to_owned(),
                code: code.join("\n"),
            });
        } else if let Some(title) = heading(trimmed) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Heading(title.to_owned()));
        } else if trimmed.is_empty() {
            flush(&mut paragraph, &mut blocks);
        } else {
            let indent = &line[..line.len() - trimmed.len()];
            let item = ["- ", "* ", "+ "]
                .iter()
                .find_map(|mark| trimmed.strip_prefix(mark));
            match item {
                Some(item) => paragraph += &format!("{indent}• {item}\n"),
                None => paragraph += &format!("{line}\n"),
            }
        }
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

fn heading(line: &str) -> Option<&str> {
    let title = line.trim_start_matches('#');
    let level = line.len() - title.len();
    (1..=6).contains(&level).then_some(())?;
    title.strip_prefix(' ').map(str::trim)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Style {
    Bold,
    Code,
}

/// Toglie i segni di grassetto e codice e dice dove si applicano.
fn inline(text: &str) -> (String, Vec<(Range<usize>, Style)>) {
    let mut plain = String::with_capacity(text.len());
    let mut styles = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(['`', '*']) {
        plain += &rest[..at];
        rest = &rest[at..];
        let (mark, style) = if rest.starts_with("**") {
            ("**", Style::Bold)
        } else if rest.starts_with('`') {
            ("`", Style::Code)
        } else {
            plain.push('*');
            rest = &rest[1..];
            continue;
        };
        let inside = &rest[mark.len()..];
        match inside.find(mark) {
            Some(end) if end > 0 && !inside[..end].contains("\n\n") => {
                let start = plain.len();
                let content = &inside[..end];
                // Il codice può stare dentro il grassetto.
                match style {
                    Style::Bold => plain += &content.replace('`', ""),
                    Style::Code => plain += content,
                }
                styles.push((start..plain.len(), style));
                rest = &inside[end + mark.len()..];
            }
            _ => {
                plain += mark;
                rest = inside;
            }
        }
    }
    plain += rest;
    (plain, styles)
}

fn draw(
    index: usize,
    part: usize,
    block: Block,
    font: &SharedString,
    colors: Colors,
) -> AnyElement {
    match block {
        Block::Text(text) => styled(&text, font, colors).into_any_element(),
        Block::Heading(text) => div()
            .pt_1()
            .font_weight(FontWeight::BOLD)
            .child(styled(&text, font, colors))
            .into_any_element(),
        Block::Code { language, code } => {
            let copy = copy_button(index, part + 1, &code, colors);
            let count = code.lines().count();
            let lines = code.lines().take(MAX_LINES).map(|line| {
                let color = match (language.as_str(), line.chars().next()) {
                    ("diff", Some('+')) => colors.added,
                    ("diff", Some('-')) => colors.error,
                    _ => colors.text,
                };
                // Una riga vuota deve occupare comunque la sua altezza.
                let line = if line.is_empty() { " " } else { line };
                div()
                    .text_color(color)
                    .child(SharedString::from(line.to_owned()))
            });
            let lines: Vec<_> = lines.collect();
            div()
                .relative()
                .p_2()
                .pr(px(28.))
                .rounded(px(4.))
                .bg(colors.background)
                .font_family(font.clone())
                .text_size(px(12.))
                .children(lines)
                .when(count > MAX_LINES, |code| {
                    let hidden = format!("… altre {} righe", count - MAX_LINES);
                    code.child(div().text_color(colors.muted).child(hidden))
                })
                .child(div().absolute().top_1().right_1().child(copy))
                .into_any_element()
        }
    }
}

fn styled(text: &str, font: &SharedString, colors: Colors) -> StyledText {
    let (plain, styles) = inline(text);
    let fonts: Vec<_> = (styles.iter())
        .filter(|(_, style)| *style == Style::Code)
        .map(|(range, _)| (range.clone(), font.clone()))
        .collect();
    let highlights = styles.into_iter().map(|(range, style)| {
        let highlight = match style {
            Style::Bold => HighlightStyle {
                font_weight: Some(FontWeight::BOLD),
                ..HighlightStyle::default()
            },
            Style::Code => HighlightStyle {
                background_color: Some(colors.pressed().into()),
                ..HighlightStyle::default()
            },
        };
        (range, highlight)
    });
    StyledText::new(plain)
        .with_highlights(highlights)
        .with_font_family_overrides(fonts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_is_split_into_blocks() {
        let text = "# Titolo\nUna riga\n- voce\n\n```rust\nfn a() {}\n\nfn b() {}\n```\nfine";
        let code = "fn a() {}\n\nfn b() {}".to_owned();
        let expected = [
            Block::Heading("Titolo".into()),
            Block::Text("Una riga\n• voce".into()),
            Block::Code {
                language: "rust".into(),
                code,
            },
            Block::Text("fine".into()),
        ];
        assert_eq!(parse(text), expected);
        // Sta ancora arrivando.
        let open = [Block::Code {
            language: String::new(),
            code: "è".into(),
        }];
        assert_eq!(parse("```\nè"), open);
        assert_eq!(parse("#include"), [Block::Text("#include".into())]);
    }

    #[test]
    fn inline_marks_become_styles() {
        let (plain, styles) = inline("è **molto `a`** e `b*c` 2 * 3 `aperto");
        assert_eq!(plain, "è molto a e b*c 2 * 3 `aperto");
        let parts: Vec<_> = (styles.iter())
            .map(|(range, style)| (&plain[range.clone()], *style))
            .collect();
        assert_eq!(parts, [("molto a", Style::Bold), ("b*c", Style::Code)]);
    }
}
