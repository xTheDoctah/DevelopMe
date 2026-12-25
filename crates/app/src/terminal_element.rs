//! Disegna la griglia di un terminale.

use std::ops::Range;

use alacritty_terminal::{
    index::Point as Cell,
    term::{cell::Flags, point_to_viewport},
    vte::ansi::{Color, CursorShape, NamedColor, Rgb},
};
use gpui::{
    Bounds, ContentMask, ElementInputHandler, Entity, FontStyle, FontWeight, IntoElement,
    MouseMoveEvent, PaintQuad, Pixels, Point, Rgba, ShapedLine, Size, StrikethroughStyle, Styled,
    TextAlign, TextRun, UnderlineStyle, Window, canvas, fill, outline, point, px, rgb as hex, size,
};

use crate::{terminal::Terminal, theme, theme::Colors};

const LINE_HEIGHT: f32 = 1.3;

struct Drawing {
    backgrounds: Vec<PaintQuad>,
    texts: Vec<(Point<Pixels>, ShapedLine)>,
    cursor: Option<PaintQuad>,
    line_height: Pixels,
}

/// Celle vicine con lo stesso aspetto, disegnate insieme.
struct Piece {
    row: usize,
    column: usize,
    /// Quante celle copre.
    width: usize,
    text: String,
    style: Look,
}

#[derive(Clone, Copy, PartialEq)]
struct Look {
    color: Rgba,
    flags: Flags,
}

pub fn element(terminal: Entity<Terminal>) -> impl IntoElement {
    let view = terminal.clone();
    canvas(
        move |bounds, window, cx| {
            let colors = theme::colors(cx);
            terminal.update(cx, |terminal, _| prepare(terminal, bounds, colors, window))
        },
        move |bounds, drawing, window, cx| {
            let focus = view.read(cx).focus.clone();
            window.handle_input(&focus, ElementInputHandler::new(bounds, view.clone()), cx);
            // A livello di finestra: la selezione continua anche fuori.
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase.bubble() {
                    view.update(cx, |terminal, cx| terminal.mouse_move(event, cx));
                }
            });
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for quad in drawing.backgrounds {
                    window.paint_quad(quad);
                }
                if let Some(cursor) = drawing.cursor {
                    window.paint_quad(cursor);
                }
                for (origin, text) in drawing.texts {
                    text.paint(
                        origin,
                        drawing.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    )
                    .ok();
                }
            });
        },
    )
    .size_full()
}

fn prepare(
    terminal: &mut Terminal,
    bounds: Bounds<Pixels>,
    colors: Colors,
    window: &mut Window,
) -> Drawing {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let text_system = window.text_system();
    let font = text_system.resolve_font(&style.font());
    let width = text_system.ch_advance(font, font_size);
    let cell = Size::new(
        width.unwrap_or(font_size * 0.6).max(px(1.)),
        (font_size * LINE_HEIGHT).round(),
    );
    terminal.resize(bounds, cell);

    let focused = terminal.focus.is_focused(window);
    let place = |row: usize, column: usize| {
        let offset = point(cell.width * column as f32, cell.height * row as f32);
        bounds.origin + offset
    };
    let area = |row: usize, columns: Range<usize>| {
        let width = cell.width * columns.len() as f32;
        Bounds::new(place(row, columns.start), size(width, cell.height))
    };

    let term = terminal.term.lock();
    let content = term.renderable_content();
    let offset = content.display_offset;
    let cursor = point_to_viewport(offset, content.cursor.point)
        .filter(|cursor| cursor.line < terminal.grid.rows)
        .filter(|_| content.cursor.shape != CursorShape::Hidden);
    let block = focused && content.cursor.shape == CursorShape::Block;

    let color = |color: Color| match color {
        Color::Spec(color) => rgba(color),
        Color::Indexed(index) => rgba(
            content.colors[usize::from(index)].unwrap_or_else(|| rgb(usize::from(index), colors)),
        ),
        Color::Named(name) => {
            rgba(content.colors[name as usize].unwrap_or_else(|| rgb(name as usize, colors)))
        }
    };
    let mut pieces: Vec<Piece> = Vec::new();
    let mut fills: Vec<(usize, Range<usize>, Rgba)> = Vec::new();
    for item in content.display_iter {
        let Some(at) = point_to_viewport(offset, item.point) else {
            continue;
        };
        let (row, column) = (at.line, at.column.0);
        let flags = item.flags;
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let columns = column
            ..column
                + if flags.contains(Flags::WIDE_CHAR) {
                    2
                } else {
                    1
                };
        let (mut front, mut back) = (color(item.fg), color(item.bg));
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut front, &mut back);
        }
        if flags.contains(Flags::DIM) {
            front.a *= 0.65;
        }
        if (content.selection).is_some_and(|range| range.contains(item.point)) {
            back = colors.selection;
        }
        if block && cursor.is_some_and(|cursor| cursor == at) {
            // Il cursore pieno sta sotto il carattere, che deve restare leggibile.
            front = colors.background;
        }
        if back != colors.background {
            match fills.last_mut() {
                Some((r, range, c)) if *r == row && range.end == column && *c == back => {
                    range.end = columns.end
                }
                _ => fills.push((row, columns.clone(), back)),
            }
        }
        let decorated = flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
        if flags.contains(Flags::HIDDEN) || (item.c == ' ' && !decorated) || item.c == '\t' {
            continue;
        }
        let look = Look {
            color: front,
            flags: flags & (Flags::BOLD_ITALIC | Flags::ALL_UNDERLINES | Flags::STRIKEOUT),
        };
        let combining = item.zerowidth().unwrap_or_default();
        // Larghezze diverse romperebbero l'allineamento del pezzo.
        let single = item.c.is_ascii() || ('\u{2500}'..'\u{25a0}').contains(&item.c);
        match pieces.last_mut() {
            Some(piece)
                if single
                    && combining.is_empty()
                    && piece.row == row
                    && piece.column + piece.width == column
                    && piece.width == piece.text.chars().count()
                    && piece.style == look =>
            {
                piece.text.push(item.c);
                piece.width += 1;
            }
            _ => pieces.push(Piece {
                row,
                column,
                // Zero impedisce di allungarlo.
                width: usize::from(single && combining.is_empty()),
                text: std::iter::once(item.c)
                    .chain(combining.iter().copied())
                    .collect(),
                style: look,
            }),
        }
    }
    let cursor_shape = content.cursor.shape;
    drop(term);

    let shape = |text: String, look: Look, force: bool| {
        let mut font = style.font();
        if look.flags.contains(Flags::BOLD) {
            font.weight = FontWeight::BOLD;
        }
        if look.flags.contains(Flags::ITALIC) {
            font.style = FontStyle::Italic;
        }
        let run = TextRun {
            len: text.len(),
            font,
            color: look.color.into(),
            background_color: None,
            underline: (look.flags.intersects(Flags::ALL_UNDERLINES)).then(|| UnderlineStyle {
                color: Some(look.color.into()),
                thickness: px(1.),
                wavy: look.flags.contains(Flags::UNDERCURL),
            }),
            strikethrough: (look.flags.contains(Flags::STRIKEOUT)).then(|| StrikethroughStyle {
                color: Some(look.color.into()),
                thickness: px(1.),
            }),
        };
        let width = force.then_some(cell.width);
        (window.text_system()).shape_line(text.into(), font_size, &[run], width)
    };
    let mut texts: Vec<_> = (pieces.into_iter())
        .map(|piece| {
            let origin = place(piece.row, piece.column);
            (origin, shape(piece.text, piece.style, piece.width > 0))
        })
        .collect();
    let mut backgrounds: Vec<_> = (fills.into_iter())
        .map(|(row, columns, color)| fill(area(row, columns), color))
        .collect();
    if let (Some(cursor), Some(marked)) = (cursor, &terminal.marked) {
        let look = Look {
            color: colors.text,
            flags: Flags::UNDERLINE,
        };
        let text = shape(marked.clone(), look, false);
        let origin = place(cursor.line, cursor.column.0);
        let covered = Bounds::new(origin, size(text.width(), cell.height));
        backgrounds.push(fill(covered, colors.background));
        texts.push((origin, text));
    }
    let cursor = cursor
        .filter(|_| terminal.marked.is_none())
        .map(|cursor: Cell<usize>| {
            let column = cursor.column.0;
            let whole = area(cursor.line, column..column + 1);
            match cursor_shape {
                _ if !focused => outline(whole, colors.muted, gpui::BorderStyle::Solid),
                CursorShape::Beam => fill(
                    Bounds::new(whole.origin, size(px(2.), cell.height)),
                    colors.text,
                ),
                CursorShape::Underline => {
                    let bottom = whole.origin + point(px(0.), cell.height - px(2.));
                    fill(Bounds::new(bottom, size(cell.width, px(2.))), colors.text)
                }
                _ => fill(whole, colors.text),
            }
        });
    Drawing {
        backgrounds,
        texts,
        cursor,
        line_height: cell.height,
    }
}

fn rgba(color: Rgb) -> Rgba {
    let part = |value: u8| f32::from(value) / 255.;
    Rgba {
        r: part(color.r),
        g: part(color.g),
        b: part(color.b),
        a: 1.,
    }
}

/// Il colore di un indice: i 16 di base dal tema, poi quelli fissi di xterm.
pub fn rgb(index: usize, colors: Colors) -> Rgb {
    let cube = |value: usize| if value == 0 { 0 } else { 55 + value as u8 * 40 };
    let dark = colors.is_dark();
    let color = match index {
        0 | 259 => hex(0x000000),
        1 | 9 | 260 => colors.error,
        2 | 10 | 261 => colors.added,
        3 | 11 | 262 => colors.annotation,
        4 | 12 | 263 => colors.modified,
        5 | 13 | 264 => colors.constant,
        6 | 14 | 265 => colors.number,
        7 | 266 => hex(if dark { 0xbcbec4 } else { 0x6c707e }),
        8 => colors.muted,
        15 => hex(if dark { 0xffffff } else { 0x3c3f41 }),
        16..=231 => {
            let index = index - 16;
            return Rgb {
                r: cube(index / 36),
                g: cube(index / 6 % 6),
                b: cube(index % 6),
            };
        }
        232..=255 => {
            let grey = 8 + (index as u8 - 232) * 10;
            return Rgb {
                r: grey,
                g: grey,
                b: grey,
            };
        }
        index if index == NamedColor::Background as usize => colors.background,
        _ => colors.text,
    };
    let part = |value: f32| (value * 255.).round() as u8;
    Rgb {
        r: part(color.r),
        g: part(color.g),
        b: part(color.b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;

    #[test]
    fn background_is_exactly_the_one_of_the_theme() {
        for theme in Theme::builtin() {
            let background = rgb(NamedColor::Background as usize, theme.colors);
            assert_eq!(rgba(background), theme.colors.background);
        }
        let orange = Rgb {
            r: 255,
            g: 135,
            b: 0,
        };
        assert_eq!(rgb(208, Theme::builtin()[0].colors), orange);
    }
}
