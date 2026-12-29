//! Disegna solo le righe visibili, quindi il costo non dipende dalla lunghezza del file.

use std::{ops::Range, panic::Location};

use developme_core::{DisplayLine, Document};
use gpui::{
    App, Bounds, ContentMask, Element, ElementId, ElementInputHandler, Entity, GlobalElementId,
    InspectorElementId, LayoutId, MouseMoveEvent, PaintQuad, Pixels, Point, Rgba, ShapedLine,
    SharedString, Style, TextAlign, TextRun, UnderlineStyle, Window, fill, point, px, relative,
    size,
};

use crate::{
    editor::{Editor, Severity},
    settings::{Preferences, Settings},
    theme,
};

const GUTTER_PADDING: Pixels = px(16.);
/// La parte del margine che mette e toglie i breakpoint, a sinistra dei numeri.
const BREAKPOINT_COLUMN: Pixels = px(20.);
const BREAKPOINT_SIZE: Pixels = px(10.);
/// Righe mostrate di un testo proposto. Accettandolo si inserisce tutto.
const MAX_SUGGESTED: usize = 12;
const CURSOR_WIDTH: Pixels = px(2.);

struct VisibleLine {
    display: DisplayLine,
    shaped: ShapedLine,
}

/// Geometria dell'ultimo disegno, per convertire tra punti e offset.
pub struct EditorLayout {
    /// Area del testo, senza i numeri di riga.
    text_bounds: Bounds<Pixels>,
    breakpoint_column: Option<Range<Pixels>>,
    pub line_height: Pixels,
    scroll_top: f64,
    scroll_left: Pixels,
    first_line: usize,
    lines: Vec<VisibleLine>,
}

impl EditorLayout {
    pub fn visible_rows(&self) -> usize {
        (self.text_bounds.size.height / self.line_height) as usize
    }

    pub fn offset_at(&self, position: Point<Pixels>, document: &Document) -> Option<usize> {
        let rows = (position.y - self.text_bounds.top()) / self.line_height;
        let row = self.scroll_top + f64::from(rows);
        if row < 0. {
            return Some(0);
        }
        let row = row as usize;
        if row >= document.line_count() {
            return Some(document.len());
        }
        let start = document.line_start(row);
        // Trascinando fuori dalla vista si arriva a righe non ancora disegnate.
        let Some(line) = row
            .checked_sub(self.first_line)
            .and_then(|index| self.lines.get(index))
        else {
            return Some(start);
        };
        let x = position.x - self.text_bounds.left() + self.scroll_left;
        let column = line
            .display
            .from_display(line.shaped.closest_index_for_x(x));
        Some(document.clip(start + column))
    }

    pub fn position_of(&self, offset: usize, document: &Document) -> Option<Point<Pixels>> {
        let row = document.line_of(offset);
        let line = self.lines.get(row.checked_sub(self.first_line)?)?;
        let column = line.display.to_display(offset - document.line_start(row));
        Some(point(
            self.text_bounds.left() + line.shaped.x_for_index(column) - self.scroll_left,
            self.row_top(row),
        ))
    }

    /// Il punto sta sui caratteri di una riga, non nello spazio che la segue.
    pub fn is_over_text(&self, position: Point<Pixels>) -> bool {
        let rows = f64::from((position.y - self.text_bounds.top()) / self.line_height);
        let row = (self.scroll_top + rows).max(0.) as usize;
        let line = (row.checked_sub(self.first_line)).and_then(|index| self.lines.get(index));
        let x = position.x - self.text_bounds.left() + self.scroll_left;
        self.text_bounds.contains(&position) && line.is_some_and(|line| x <= line.shaped.width())
    }

    /// La riga di cui questo punto mette o toglie il breakpoint.
    pub fn breakpoint_line_at(
        &self,
        position: Point<Pixels>,
        document: &Document,
    ) -> Option<usize> {
        let column = self.breakpoint_column.as_ref()?;
        let rows = f64::from((position.y - self.text_bounds.top()) / self.line_height);
        let row = (self.scroll_top + rows).max(0.) as usize;
        (column.contains(&position.x) && row < document.line_count()).then_some(row)
    }

    /// Dove si disegna il breakpoint di una riga.
    pub fn breakpoint_bounds(&self, row: usize) -> Option<Bounds<Pixels>> {
        let column = self.breakpoint_column.as_ref()?;
        let center = point(
            (column.start + column.end) / 2.,
            self.row_top(row) + self.line_height / 2.,
        );
        let side = BREAKPOINT_SIZE.min(self.line_height);
        Some(Bounds::centered_at(center, size(side, side)))
    }

    fn row_top(&self, row: usize) -> Pixels {
        self.text_bounds.top() + self.line_height * ((row as f64 - self.scroll_top) as f32)
    }
}

type MouseMoveListener = Box<dyn Fn(&MouseMoveEvent, &mut Window, &mut App)>;

pub struct EditorElement {
    editor: Entity<Editor>,
    on_mouse_move: Option<MouseMoveListener>,
}

impl EditorElement {
    pub fn new(
        editor: Entity<Editor>,
        on_mouse_move: impl Fn(&MouseMoveEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            editor,
            on_mouse_move: Some(Box::new(on_mouse_move)),
        }
    }
}

pub struct Prepaint {
    layout: EditorLayout,
    numbers: Vec<ShapedLine>,
    current_line: Option<PaintQuad>,
    execution_line: Option<PaintQuad>,
    breakpoints: Vec<PaintQuad>,
    /// Occorrenze della ricerca e selezione, dal basso verso l'alto.
    selections: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
    /// Le righe del testo proposto, con lo sfondo di quelle che coprono altro testo.
    suggestion: Vec<(Option<PaintQuad>, Point<Pixels>, ShapedLine)>,
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let colors = theme::colors(cx);
        let preferences = cx.global::<Settings>().preferences().clone();
        self.editor.update(cx, |editor, _| {
            prepaint(editor, bounds, colors, &preferences, window)
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.editor.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        // A livello di finestra: la selezione continua anche fuori dall'editor.
        if let Some(listener) = self.on_mouse_move.take() {
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.bubble() {
                    listener(event, window, cx);
                }
            });
        }

        let layout = &prepaint.layout;
        let line_height = layout.line_height;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let lines = [prepaint.current_line.take(), prepaint.execution_line.take()];
            for quad in lines.into_iter().flatten() {
                window.paint_quad(quad);
            }
            for quad in prepaint.breakpoints.drain(..) {
                window.paint_quad(quad);
            }
            for (index, number) in prepaint.numbers.iter().enumerate() {
                let right = layout.text_bounds.left() - GUTTER_PADDING;
                let origin = point(
                    right - number.width(),
                    layout.row_top(layout.first_line + index),
                );
                number
                    .paint(origin, line_height, TextAlign::Left, None, window, cx)
                    .ok();
            }
        });
        // Il cursore a inizio riga resta visibile per intero.
        let mut text_mask = layout.text_bounds;
        text_mask.origin.x -= CURSOR_WIDTH;
        text_mask.size.width += CURSOR_WIDTH;
        window.with_content_mask(Some(ContentMask { bounds: text_mask }), |window| {
            for quad in prepaint.selections.drain(..) {
                window.paint_quad(quad);
            }
            for (index, line) in layout.lines.iter().enumerate() {
                let origin = point(
                    layout.text_bounds.left() - layout.scroll_left,
                    layout.row_top(layout.first_line + index),
                );
                line.shaped
                    .paint(origin, line_height, TextAlign::Left, None, window, cx)
                    .ok();
            }
            for (background, origin, line) in prepaint.suggestion.drain(..) {
                if let Some(background) = background {
                    window.paint_quad(background);
                }
                line.paint(origin, line_height, TextAlign::Left, None, window, cx)
                    .ok();
            }
            if focus.is_focused(window)
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
        });
    }
}

fn prepaint(
    editor: &mut Editor,
    bounds: Bounds<Pixels>,
    colors: theme::Colors,
    preferences: &Preferences,
    window: &mut Window,
) -> Prepaint {
    let line_height = preferences.editor_line_height();
    let style = window.text_style();
    let font_size = px(preferences.editor_font_size);
    // I pezzi di testo con il loro colore coprono tutta la riga, in ordine.
    // Dove le sottolineature si sovrappongono vale la prima; senza colore è quella dell'IME.
    type Underline = (Range<usize>, Option<Rgba>);
    let shape_pieces = |text: String, pieces: &[(Range<usize>, Rgba)], under: &[Underline]| {
        let mut runs = Vec::new();
        for (piece, color) in pieces {
            let edges = under.iter().flat_map(|(range, _)| [range.start, range.end]);
            let inside = edges.filter(|edge| piece.start < *edge && *edge < piece.end);
            let mut cuts: Vec<_> = inside.chain([piece.start, piece.end]).collect();
            cuts.sort_unstable();
            cuts.dedup();
            for cut in cuts.windows(2) {
                let (from, to) = (cut[0], cut[1]);
                let line = (under.iter()).find(|(range, _)| range.start <= from && to <= range.end);
                runs.push(TextRun {
                    len: to - from,
                    font: style.font(),
                    color: (*color).into(),
                    background_color: None,
                    underline: line.map(|(_, problem)| UnderlineStyle {
                        color: Some(problem.unwrap_or(*color).into()),
                        thickness: px(1.),
                        wavy: problem.is_some(),
                    }),
                    strikethrough: None,
                });
            }
        }
        window
            .text_system()
            .shape_line(SharedString::from(text), font_size, &runs, None)
    };
    let shape = |text: String, color: Rgba| {
        let whole = 0..text.len();
        shape_pieces(text, &[(whole, color)], &[])
    };

    let current_match = editor.current_match().is_some();
    let document = &editor.document;
    let line_count = document.line_count();
    let digits = line_count.to_string().len().max(3);
    let numbered = editor.gutter && preferences.line_numbers;
    let has_breakpoints = editor.has_breakpoint_column();
    let left = match has_breakpoints {
        true => BREAKPOINT_COLUMN,
        false if numbered => GUTTER_PADDING,
        false => px(0.),
    };
    let gutter = left
        + if numbered {
            shape("0".repeat(digits), colors.muted).width() + GUTTER_PADDING
        } else {
            GUTTER_PADDING / 2.
        };
    let text_bounds = Bounds::from_corners(
        point((bounds.left() + gutter).min(bounds.right()), bounds.top()),
        bounds.bottom_right(),
    );

    let selection = document.selection();
    let cursor_row = document.line_of(selection.head);
    let rows = f64::from(text_bounds.size.height / line_height);
    if editor.reveal_cursor {
        let row = cursor_row as f64;
        editor.scroll_top = editor.scroll_top.max(row + 1. - rows).min(row);
    }
    editor.scroll_top = editor.scroll_top.clamp(0., (line_count - 1) as f64);

    let first_line = editor.scroll_top as usize;
    let last_line = ((editor.scroll_top + rows).ceil() as usize).clamp(first_line + 1, line_count);
    // Solo quelli che si vedono, con i più gravi davanti.
    let visible_end = match last_line < line_count {
        true => document.line_start(last_line),
        false => document.len(),
    };
    let visible = document.line_start(first_line)..visible_end;
    let mut problems: Vec<_> = (editor.diagnostics.iter())
        .take_while(|found| found.range.start <= visible.end)
        .filter(|found| found.range.end >= visible.start)
        .collect();
    problems.sort_by_key(|found| found.severity);
    let problems: Vec<(Range<usize>, Rgba)> = (problems.into_iter())
        .map(|found| {
            let color = match found.severity {
                Severity::Error => colors.error,
                Severity::Warning => colors.conflict,
                Severity::Info => colors.muted,
            };
            (found.range.clone(), color)
        })
        .collect();
    let lines: Vec<_> = (first_line..last_line)
        .zip(document.highlight(first_line..last_line))
        .map(|(row, tokens)| {
            let text = document.line_text(row);
            let display = DisplayLine::new(&text, preferences.tab_width);
            let start = document.line_start(row);
            let shown = |range: &Range<usize>| {
                let from = range.start.max(start);
                let to = range.end.min(start + text.len());
                (from < to)
                    .then(|| display.to_display(from - start)..display.to_display(to - start))
            };
            let marked = editor
                .marked
                .iter()
                .filter_map(|range| Some((shown(range)?, None)));
            let mut under: Vec<Underline> = marked.collect();
            under.extend(
                problems
                    .iter()
                    .filter_map(|(range, color)| Some((shown(range)?, Some(*color)))),
            );
            let mut pieces = Vec::with_capacity(tokens.len() * 2 + 1);
            let mut end = 0;
            for token in tokens {
                let from = display.to_display(token.range.start);
                let to = display.to_display(token.range.end);
                pieces.push((end..from, colors.text));
                pieces.push((from..to, colors.token(token.kind)));
                end = to;
            }
            pieces.push((end..display.text.len(), colors.text));
            VisibleLine {
                shaped: shape_pieces(display.text.clone(), &pieces, &under),
                display,
            }
        })
        .collect();

    let cursor_x = cursor_row
        .checked_sub(first_line)
        .and_then(|index| lines.get(index))
        .map(|line| {
            let column = selection.head - document.line_start(cursor_row);
            line.shaped.x_for_index(line.display.to_display(column))
        });
    let width = text_bounds.size.width;
    let margin = px(24.).min(width / 2.);
    if editor.reveal_cursor
        && let Some(x) = cursor_x
    {
        let left = if x < width - margin {
            px(0.)
        } else {
            x + margin - width
        };
        editor.scroll_left = editor.scroll_left.max(left).min((x - margin).max(px(0.)));
    }
    editor.reveal_cursor = false;
    let widest = lines
        .iter()
        .map(|line| line.shaped.width())
        .fold(px(0.), Pixels::max);
    editor.scroll_left = editor
        .scroll_left
        .clamp(px(0.), (widest + margin - width).max(px(0.)));

    let breakpoint_column =
        has_breakpoints.then(|| bounds.left()..bounds.left() + BREAKPOINT_COLUMN);
    let layout = EditorLayout {
        text_bounds,
        breakpoint_column,
        line_height,
        scroll_top: editor.scroll_top,
        scroll_left: editor.scroll_left,
        first_line,
        lines,
    };

    let range = selection.range();
    let text_left = text_bounds.left() - layout.scroll_left;
    let mut selections = Vec::new();
    for (index, line) in layout.lines.iter().enumerate() {
        let row = first_line + index;
        let start = document.line_start(row);
        let end = start + document.line_text(row).len();
        let mut highlight = |range: &Range<usize>, color: Rgba| {
            if range.is_empty() || range.end < start || range.start > end {
                return;
            }
            let x = |offset: usize| {
                line.shaped
                    .x_for_index(line.display.to_display(offset - start))
            };
            let from = x(range.start.max(start));
            // Un piccolo margine mostra che anche l'a capo è selezionato.
            let to = if range.end > end {
                x(end) + px(6.)
            } else {
                x(range.end)
            };
            if to > from {
                selections.push(fill(
                    Bounds::new(
                        point(text_left + from, layout.row_top(row)),
                        size(to - from, line_height),
                    ),
                    color,
                ));
            }
        };
        // Una riga lunghissima può contenerne molte: contano solo quelle che si vedono.
        let at = |x: Pixels| {
            let column = line.shaped.closest_index_for_x(x);
            start + line.display.from_display(column)
        };
        let visible = at(layout.scroll_left)..at(layout.scroll_left + width);
        let first = (editor.matches).partition_point(|found| found.end < visible.start);
        let matches = editor.matches[first..].iter();
        for found in matches.take_while(|found| found.start <= visible.end) {
            highlight(found, colors.search_match);
        }
        let color = match current_match {
            true => colors.search_current,
            false => colors.selection,
        };
        highlight(&range, color);
    }

    let cursor = cursor_x.map(|x| {
        fill(
            Bounds::new(
                point(text_left + x, layout.row_top(cursor_row)),
                size(CURSOR_WIDTH, line_height),
            ),
            colors.text,
        )
    });
    let whole_row = |row: usize, color: Rgba| {
        let origin = point(bounds.left(), layout.row_top(row));
        fill(
            Bounds::new(origin, size(bounds.size.width, line_height)),
            color,
        )
    };
    let highlighted = editor.gutter && preferences.highlight_current_line;
    let current_line = (highlighted && range.is_empty() && cursor_x.is_some())
        .then(|| whole_row(cursor_row, colors.current_line));
    let shown = first_line..last_line;
    let execution_line = (editor.execution_line)
        .filter(|row| shown.contains(row))
        .map(|row| whole_row(row, colors.execution_line));
    let breakpoints = (editor.breakpoints.iter())
        .filter(|breakpoint| shown.contains(&breakpoint.line))
        .filter_map(|breakpoint| {
            let bounds = layout.breakpoint_bounds(breakpoint.line)?;
            // Due lineette, come un uguale, per chi ha una condizione.
            let mark = match breakpoint.enabled {
                true => colors.background,
                false => colors.error,
            };
            let lines = [-0.15, 0.15].map(|offset| {
                let center = bounds.center() + point(px(0.), bounds.size.height * offset);
                let area = size(bounds.size.width * 0.5, px(1.5));
                fill(Bounds::centered_at(center, area), mark)
            });
            let lines = (breakpoint.condition.is_some()).then_some(lines);
            // Disattivato resta solo il contorno.
            let inside = match breakpoint.enabled {
                true => colors.error,
                false => Rgba {
                    a: 0.,
                    ..colors.error
                },
            };
            let dot = fill(bounds, inside).corner_radii(bounds.size.width / 2.);
            let dot = dot.border_widths(px(1.5)).border_color(colors.error);
            Some(std::iter::once(dot).chain(lines.into_iter().flatten()))
        })
        .flatten()
        .collect();
    let numbers = (first_line..last_line)
        .filter(|_| numbered)
        .map(|row| {
            let color = if row == cursor_row {
                colors.text
            } else {
                Rgba {
                    a: colors.muted.a * 0.7,
                    ..colors.muted
                }
            };
            shape((row + 1).to_string(), color)
        })
        .collect();

    let suggested = editor.suggestion.as_deref().zip(cursor_x);
    let suggestion = suggested.map_or_else(Vec::new, |(text, x)| {
        let lines = text.lines().take(MAX_SUGGESTED).enumerate();
        // L'elenco dei suggerimenti sta sotto il cursore.
        let lines = lines.take(if editor.completion.is_some() {
            1
        } else {
            MAX_SUGGESTED
        });
        lines
            .map(|(index, line)| {
                let left = if index == 0 { text_left + x } else { text_left };
                let origin = point(left, layout.row_top(cursor_row + index));
                let background = (index > 0).then(|| {
                    let area = size(text_bounds.size.width, line_height);
                    fill(
                        Bounds::new(point(text_bounds.left(), origin.y), area),
                        colors.panel,
                    )
                });
                let text = DisplayLine::new(line, preferences.tab_width).text;
                (background, origin, shape(text, colors.muted))
            })
            .collect()
    });

    // Serve sia al disegno sia, dopo, a mouse e IME.
    editor.layout = Some(EditorLayout {
        text_bounds: layout.text_bounds,
        breakpoint_column: layout.breakpoint_column.clone(),
        line_height,
        scroll_top: layout.scroll_top,
        scroll_left: layout.scroll_left,
        first_line,
        lines: layout
            .lines
            .iter()
            .map(|line| VisibleLine {
                display: line.display.clone(),
                shaped: line.shaped.clone(),
            })
            .collect(),
    });
    Prepaint {
        layout,
        numbers,
        current_line,
        execution_line,
        breakpoints,
        selections,
        cursor,
        suggestion,
    }
}
