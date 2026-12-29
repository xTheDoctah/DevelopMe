//! Un terminale: una shell vera in uno pseudoterminale, e la vista che la mostra.
//!
//! `alacritty_terminal` legge l'output in un suo thread e tiene la griglia dei caratteri;
//! qui si disegna la griglia e si mandano tasti, testo e mouse.

use std::{
    borrow::Cow,
    collections::HashMap,
    ops::Range,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::{Dimensions, Scroll},
    index::{Column, Point as Cell, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{Config, TermMode, viewport_to_point},
    tty,
};
use gpui::{
    Bounds, ClipboardItem, Context, CursorStyle, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, FontFeatures, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollEvent, Size, UTF16Selection, Window, div, prelude::*, px,
};

#[cfg(unix)]
use crate::debug_terminal::{Job, Tty};
use crate::{
    commands::{Copy, Paste, TerminalMenu},
    debug_terminal::{VARIABLES, Wanted},
    settings::Settings,
    shell::Shell,
    terminal_element, terminal_keys as keys, theme,
};

/// Righe conservate sopra quelle visibili.
const HISTORY: usize = 10_000;
/// Una shell che finisce prima di questo tempo con un errore probabilmente non è partita:
/// la scheda resta, così si legge perché.
const TOO_SOON: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub struct Listener(async_channel::Sender<Event>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        // Se c'è già qualcosa in coda la vista si aggiornerà comunque.
        if !matches!(event, Event::Wakeup) || self.0.is_empty() {
            self.0.try_send(event).ok();
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Grid {
    pub columns: usize,
    pub rows: usize,
    pub cell: Size<Pixels>,
}

impl Dimensions for Grid {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

impl From<Grid> for WindowSize {
    fn from(grid: Grid) -> Self {
        Self {
            num_lines: grid.rows as u16,
            num_cols: grid.columns as u16,
            cell_width: f32::from(grid.cell.width) as u16,
            cell_height: f32::from(grid.cell.height) as u16,
        }
    }
}

/// La shell è finita e la scheda si può chiudere.
pub struct TerminalClosed;

pub struct Terminal {
    pub name: String,
    pub focus: FocusHandle,
    pub term: Arc<FairMutex<Term<Listener>>>,
    /// `None` se la shell, o il programma, non è partita o è finita.
    shell: Option<EventLoopSender>,
    /// La sessione di debug del programma che sta qui al posto di una shell. Quando finisce la
    /// scheda resta, per leggerla.
    pub session: Option<u64>,
    /// Il terminale in cui il debugger mette il programma, se lo avvia lui.
    #[cfg(unix)]
    tty: Option<Tty>,
    pub grid: Grid,
    /// Area disegnata l'ultima volta.
    pub bounds: Bounds<Pixels>,
    /// Testo provvisorio del metodo di input.
    pub marked: Option<String>,
    /// Perché la shell non c'è.
    problem: Option<String>,
    /// Com'è finito il programma.
    ending: Option<String>,
    selecting: bool,
    /// Il pulsante premuto comunicato al programma, e l'ultima cella.
    reported: Option<(u8, Cell<usize>)>,
    /// Frazione di riga non ancora fatta scorrere.
    scrolled: f32,
    started: Instant,
}

impl EventEmitter<TerminalClosed> for Terminal {}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Terminal {
    pub fn new(shell: &Shell, directory: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let opened = |grid: Grid| open_shell(shell, directory, grid);
        let (mut this, started) = Self::open(shell.name.clone(), opened, cx);
        if let Err(error) = started {
            this.problem = Some(format!("Impossibile avviare la shell: {error}"));
        }
        this
    }

    /// Un programma in debug. Il risultato contiene il numero del suo processo, se si conosce.
    pub fn program(
        name: String,
        wanted: &Wanted,
        cx: &mut Context<Self>,
    ) -> (Self, std::io::Result<Option<u32>>) {
        let mut id = None;
        let opened = |grid: Grid| {
            let (pty, started) = wanted.job.start(grid.into())?;
            id = started;
            Ok(pty)
        };
        let (mut this, started) = Self::open(name, opened, cx);
        this.session = Some(wanted.session);
        #[cfg(unix)]
        let started = match &wanted.job {
            Job::Tty(tty) => started.and(tty.try_clone().map(|tty| this.tty = Some(tty))),
            Job::Program(_) => started,
        };
        (this, started.map(|()| id))
    }

    fn open(
        name: String,
        opened: impl FnOnce(Grid) -> std::io::Result<tty::Pty>,
        cx: &mut Context<Self>,
    ) -> (Self, std::io::Result<()>) {
        // La dimensione vera arriva con il primo disegno.
        let grid = Grid {
            columns: 80,
            rows: 24,
            cell: Size::new(px(8.), px(16.)),
        };
        let (sender, events) = async_channel::unbounded();
        let listener = Listener(sender);
        let config = Config {
            scrolling_history: HISTORY,
            ..Config::default()
        };
        let term = Term::new(config, &grid, listener.clone());
        let term = Arc::new(FairMutex::new(term));
        let started = opened(grid).and_then(|pty| start(pty, term.clone(), listener));
        let (shell, started) = match started {
            Ok(input) => (Some(input), Ok(())),
            Err(error) => (None, Err(error)),
        };
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                // Tutto ciò che è già arrivato, in un solo aggiornamento.
                let more = std::iter::from_fn(|| events.try_recv().ok());
                let events: Vec<_> = std::iter::once(event).chain(more).collect();
                let updated = this.update(cx, |this, cx| {
                    for event in events {
                        this.handle(event, cx);
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
        })
        .detach();
        let this = Self {
            name,
            focus: cx.focus_handle(),
            term,
            shell,
            session: None,
            #[cfg(unix)]
            tty: None,
            grid,
            bounds: Bounds::default(),
            marked: None,
            problem: None,
            ending: None,
            selecting: false,
            reported: None,
            scrolled: 0.,
            started: Instant::now(),
        };
        (this, started)
    }

    /// Se la shell o il programma c'è ancora.
    pub fn is_running(&self) -> bool {
        self.shell.is_some()
    }

    /// Come [`Self::is_running`], ma guarda anche il programma avviato dal debugger.
    pub fn is_busy(&self) -> bool {
        #[cfg(unix)]
        if let Some(tty) = &self.tty {
            return tty.is_used();
        }
        self.is_running()
    }

    /// Ferma ciò che c'è e lascia leggere ciò che ha scritto.
    pub fn end(&mut self, cx: &mut Context<Self>) {
        self.stop();
        self.ending.get_or_insert("Terminato".into());
        cx.notify();
    }

    /// Chiude lo pseudoterminale: la shell e ciò che ci gira dentro ricevono SIGHUP.
    pub fn stop(&mut self) {
        if let Some(shell) = self.shell.take() {
            shell.send(Msg::Shutdown).ok();
        }
        #[cfg(unix)]
        {
            self.tty = None;
        }
    }

    fn handle(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::PtyWrite(text) => self.write(text.into_bytes()),
            Event::TextAreaSizeRequest(answer) => self.write(answer(self.grid.into()).into_bytes()),
            Event::ColorRequest(index, answer) => {
                let color = terminal_element::rgb(index, theme::colors(cx));
                self.write(answer(color).into_bytes());
            }
            Event::ClipboardStore(_, text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text))
            }
            Event::ChildExit(status) => {
                if self.session.is_some() {
                    self.ending = Some(format!("Terminato: {status}"));
                } else if !status.success() && self.started.elapsed() < TOO_SOON {
                    self.problem = Some(format!("La shell è finita subito: {status}"));
                }
            }
            Event::Exit => {
                self.shell = None;
                if self.session.is_some() {
                    self.ending.get_or_insert("Terminato".into());
                } else if self.problem.is_none() {
                    cx.emit(TerminalClosed);
                }
            }
            _ => {}
        }
    }

    fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if let Some(shell) = &self.shell
            && !bytes.is_empty()
        {
            shell.send(Msg::Input(bytes)).ok();
        }
    }

    /// Ciò che scrive l'utente: torna in fondo e toglie la selezione.
    fn input(&mut self, text: String, cx: &mut Context<Self>) {
        let mut term = self.term.lock();
        term.scroll_display(Scroll::Bottom);
        term.selection = None;
        drop(term);
        self.write(text.into_bytes());
        cx.notify();
    }

    /// Da chiamare a ogni disegno.
    pub fn resize(&mut self, bounds: Bounds<Pixels>, cell: Size<Pixels>) {
        self.bounds = bounds;
        let count = |size: Pixels, cell: Pixels| (size / cell).clamp(2., 1000.) as usize;
        let grid = Grid {
            columns: count(bounds.size.width, cell.width),
            rows: count(bounds.size.height, cell.height),
            cell,
        };
        if grid != self.grid {
            self.grid = grid;
            self.term.lock().resize(grid);
            if let Some(shell) = &self.shell {
                shell.send(Msg::Resize(grid.into())).ok();
            }
        }
    }

    #[cfg(all(test, unix))]
    pub fn text(&self) -> String {
        let term = self.term.lock();
        let end = Cell::new(
            alacritty_terminal::index::Line(self.grid.rows as i32 - 1),
            Column(self.grid.columns - 1),
        );
        term.bounds_to_string(Cell::new(term.topmost_line(), Column(0)), end)
    }

    fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    // --- Appunti ---

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.term.lock().selection_to_string();
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste_clipboard(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = keys::paste(&text, self.mode());
            self.input(text, cx);
        }
    }

    // --- Tastiera ---

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let key = keystroke.key.as_str();
        // Ctrl+C serve a fermare i programmi, quindi qui copia Ctrl+Maiusc+C.
        let clipboard = match cfg!(target_os = "macos") {
            true => modifiers.platform,
            false => modifiers.control && modifiers.shift,
        };
        let page = self.grid.rows as i32 - 1;
        let alternate = self.mode().contains(TermMode::ALT_SCREEN);
        match key {
            "c" if clipboard => self.copy(&Copy, window, cx),
            "v" if clipboard => self.paste_clipboard(&Paste, window, cx),
            "insert" if modifiers.shift => self.paste_clipboard(&Paste, window, cx),
            "pageup" if modifiers.shift && !alternate => self.scroll_by(page, cx),
            "pagedown" if modifiers.shift && !alternate => self.scroll_by(-page, cx),
            _ => match keys::encode(keystroke, self.mode()) {
                Some(text) => self.input(text, cx),
                None => return,
            },
        }
        cx.stop_propagation();
    }

    fn scroll_by(&mut self, rows: i32, cx: &mut Context<Self>) {
        self.term.lock().scroll_display(Scroll::Delta(rows));
        cx.notify();
    }

    // --- Mouse ---

    /// La cella sotto il puntatore, contando dalla prima riga visibile, e la sua metà.
    fn cell_at(&self, position: Point<Pixels>) -> (Cell<usize>, Side) {
        let x = ((position.x - self.bounds.left()) / self.grid.cell.width).max(0.);
        let y = ((position.y - self.bounds.top()) / self.grid.cell.height).max(0.);
        let column = (x as usize).min(self.grid.columns - 1);
        let side = match x - column as f32 {
            ..0.5 => Side::Left,
            _ => Side::Right,
        };
        let row = (y as usize).min(self.grid.rows - 1);
        (Cell::new(row, Column(column)), side)
    }

    /// Il programma vuole il mouse. Con Maiusc si seleziona comunque.
    fn wants_mouse(&self, shift: bool) -> bool {
        !shift && self.mode().intersects(TermMode::MOUSE_MODE)
    }

    fn report(&self, button: u8, pressed: bool, cell: Cell<usize>) {
        self.write(keys::mouse(
            button,
            pressed,
            cell.column.0,
            cell.line,
            self.mode(),
        ));
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.notify();
        let (cell, side) = self.cell_at(event.position);
        let button = match event.button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            _ => return,
        };
        if self.wants_mouse(event.modifiers.shift) {
            self.report(button, true, cell);
            self.reported = Some((button, cell));
            return;
        }
        let mut term = self.term.lock();
        match event.button {
            MouseButton::Left => {
                let kind = match event.click_count {
                    2 => SelectionType::Semantic,
                    3.. => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                let point = viewport_to_point(term.grid().display_offset(), cell);
                term.selection = Some(Selection::new(kind, point, side));
                self.selecting = true;
            }
            MouseButton::Right => {
                let selected = term.selection_to_string();
                let menu = TerminalMenu {
                    position: event.position,
                    has_selection: selected.is_some_and(|text| !text.is_empty()),
                };
                window.dispatch_action(Box::new(menu), cx);
            }
            _ => {}
        }
    }

    pub fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let (cell, side) = self.cell_at(event.position);
        if event.pressed_button.is_none() {
            self.selecting = false;
            self.reported = None;
        }
        if let Some((button, last)) = self.reported {
            let dragging = TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION;
            if last != cell && self.mode().intersects(dragging) {
                self.report(button + 32, true, cell);
                self.reported = Some((button, cell));
            }
        } else if self.selecting {
            let mut term = self.term.lock();
            // Oltre i bordi si scorre.
            if event.position.y < self.bounds.top() {
                term.scroll_display(Scroll::Delta(1));
            } else if event.position.y > self.bounds.bottom() {
                term.scroll_display(Scroll::Delta(-1));
            }
            let point = viewport_to_point(term.grid().display_offset(), cell);
            if let Some(selection) = &mut term.selection {
                selection.update(point, side);
            }
            cx.notify();
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
        if let Some((button, _)) = self.reported.take() {
            self.report(button, false, self.cell_at(event.position).0);
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let speed = if event.delta.precise() { 1. } else { 3. };
        let height = self.grid.cell.height;
        self.scrolled += event.delta.pixel_delta(height).y / height * speed;
        let rows = self.scrolled.trunc();
        self.scrolled -= rows;
        let rows = rows as i32;
        if rows == 0 {
            return;
        }
        let mode = self.mode();
        let count = rows.unsigned_abs() as usize;
        if self.wants_mouse(event.modifiers.shift) {
            let button = if rows > 0 { 64 } else { 65 };
            let (cell, _) = self.cell_at(event.position);
            (0..count).for_each(|_| self.report(button, true, cell));
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            // Programmi come `less` non hanno righe sopra: si muovono con le frecce.
            let start = match mode.contains(TermMode::APP_CURSOR) {
                true => "\x1bO",
                false => "\x1b[",
            };
            let arrow = if rows > 0 { 'A' } else { 'B' };
            self.write(format!("{start}{arrow}").repeat(count).into_bytes());
        } else {
            self.scroll_by(rows, cx);
        }
    }
}

fn open_shell(shell: &Shell, directory: Option<PathBuf>, grid: Grid) -> std::io::Result<tty::Pty> {
    let program = shell.program.display().to_string();
    let (program, arguments) = match std::env::consts::OS {
        // Windows riceve una riga di comando, dove gli spazi dividono.
        "windows" => (format!("\"{program}\""), Vec::new()),
        // Le app di macOS non hanno il PATH dell'utente: lo imposta la shell di accesso.
        "macos" => (program, vec!["-l".to_owned()]),
        _ => (program, Vec::new()),
    };
    let options = tty::Options {
        shell: Some(tty::Shell::new(program, arguments)),
        working_directory: directory.or_else(dirs::home_dir),
        drain_on_exit: true,
        env: HashMap::from(VARIABLES.map(|(name, value)| (name.to_owned(), value.to_owned()))),
        #[cfg(windows)]
        escape_args: true,
    };
    tty::new(&options, grid.into(), 0)
}

fn start(
    pty: tty::Pty,
    term: Arc<FairMutex<Term<Listener>>>,
    listener: Listener,
) -> std::io::Result<EventLoopSender> {
    let event_loop = EventLoop::new(term, listener, pty, true, false)?;
    let sender = event_loop.channel();
    event_loop.spawn();
    Ok(sender)
}

impl EntityInputHandler for Terminal {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        // Senza una posizione alcuni sistemi non mandano testo.
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let marked = self.marked.as_ref()?;
        Some(0..marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        self.input(text.replace('\n', "\r"), cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = Some(text.to_owned()).filter(|text| !text.is_empty());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let cursor = self.term.lock().grid().cursor.point;
        let cell = self.grid.cell;
        let origin = Point::new(
            self.bounds.left() + cell.width * cursor.column.0 as f32,
            self.bounds.top() + cell.height * cursor.line.0 as f32,
        );
        Some(Bounds::new(origin, cell))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Focusable for Terminal {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Terminal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let settings = cx.global::<Settings>();
        let problem = self.problem.clone().map(|problem| {
            div()
                .flex_none()
                .px_2()
                .py_1()
                .text_color(colors.error)
                .child(problem)
        });
        let ending = self.ending.clone().map(|ending| {
            div()
                .debug_selector(|| "terminal-ending".into())
                .flex_none()
                .px_2()
                .py_1()
                .text_color(colors.muted)
                .child(ending)
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.background)
            .children(problem)
            .child(
                div()
                    .debug_selector(|| "terminal".into())
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .font_family(settings.editor_font().to_owned())
                    .font_features(FontFeatures::disable_ligatures())
                    .text_size(px(settings.preferences().editor_font_size))
                    .key_context("Terminal")
                    .track_focus(&self.focus)
                    .cursor(CursorStyle::IBeam)
                    .on_key_down(cx.listener(Self::key_down))
                    .on_action(cx.listener(Self::copy))
                    .on_action(cx.listener(Self::paste_clipboard))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
                    .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
                    .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
                    .on_scroll(cx.listener(Self::scroll))
                    .child(terminal_element::element(cx.entity())),
            )
            .children(ending)
    }
}
