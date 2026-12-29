//! Pannello Terminale: una scheda per ogni shell aperta.

use std::path::{Path, PathBuf};

use gpui::{
    Context, Entity, EventEmitter, Focusable, SharedString, Subscription, Window, div, prelude::*,
    px,
};

use crate::{
    commands::{ChooseShell, Copy, NewTerminal, Paste, TerminalMenu},
    context_menu::MenuItem,
    debug_terminal::Wanted,
    docks::{TERMINAL, hint},
    icons,
    palette::PaletteItem,
    settings::Settings,
    shell::{self, Shell},
    terminal::{Terminal, TerminalClosed},
    theme,
    widgets::icon_button,
    workspace::Workspace,
};

struct Tab {
    terminal: Entity<Terminal>,
    /// Distingue le schede con la stessa shell.
    number: usize,
    _subscriptions: [Subscription; 2],
}

pub enum TerminalPanelEvent {
    /// Chiusa l'ultima scheda.
    Empty,
    /// Il cursore ha lasciato il terminale, dove si possono aver cambiato dei file.
    Left,
    /// Chiusa la scheda di un programma in debug, che era ancora in esecuzione.
    Interrupted(u64),
}

pub struct TerminalPanel {
    tabs: Vec<Tab>,
    active: usize,
}

impl EventEmitter<TerminalPanelEvent> for TerminalPanel {}

impl TerminalPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.on_app_quit(|this, cx| {
            for tab in &this.tabs {
                tab.terminal.update(cx, |terminal, _| terminal.stop());
            }
            async {}
        })
        .detach();
        Self {
            tabs: Vec::new(),
            active: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn terminal(&self) -> Option<&Entity<Terminal>> {
        self.tabs.get(self.active).map(|tab| &tab.terminal)
    }

    pub fn add(
        &mut self,
        shell: &Shell,
        directory: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let terminal = cx.new(|cx| Terminal::new(shell, directory, cx));
        self.insert(terminal, window, cx);
    }

    /// Una scheda con un programma in debug. Restituisce il suo numero di processo, se si
    /// conosce.
    pub fn add_program(
        &mut self,
        name: String,
        wanted: &Wanted,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Option<u32>, String> {
        let mut started = Ok(None);
        let terminal = cx.new(|cx| {
            let (terminal, result) = Terminal::program(name.clone(), wanted, cx);
            started = result;
            terminal
        });
        let id = started.map_err(|error| error.to_string())?;
        // Le schede delle volte precedenti non servono più.
        let active = self.terminal().cloned();
        self.tabs.retain(|tab| {
            let terminal = tab.terminal.read(cx);
            terminal.session.is_none() || terminal.is_running() || terminal.name != name
        });
        let position = (self.tabs.iter()).position(|tab| Some(&tab.terminal) == active.as_ref());
        self.active = position.unwrap_or(0);
        self.insert(terminal, window, cx);
        Ok(id)
    }

    /// La sessione di debug è finita: i suoi programmi finiscono, le schede restano.
    pub fn end_programs(&self, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            tab.terminal.update(cx, |terminal, cx| {
                if terminal.session.is_some() && terminal.is_running() {
                    terminal.expire(cx);
                }
            });
        }
    }

    fn insert(&mut self, terminal: Entity<Terminal>, window: &mut Window, cx: &mut Context<Self>) {
        let closed = cx.subscribe_in(
            &terminal,
            window,
            |this, terminal, _: &TerminalClosed, window, cx| {
                let index = this.tabs.iter().position(|tab| tab.terminal == *terminal);
                if let Some(index) = index {
                    this.close(index, window, cx);
                }
            },
        );
        let focus = terminal.focus_handle(cx);
        let left = cx.on_blur(&focus, window, |_, _, cx| cx.emit(TerminalPanelEvent::Left));
        let same = |tab: &&Tab| tab.terminal.read(cx).name == terminal.read(cx).name;
        let last = self.tabs.iter().filter(same).map(|tab| tab.number).max();
        self.tabs.push(Tab {
            terminal,
            number: last.unwrap_or(0) + 1,
            _subscriptions: [closed, left],
        });
        self.active = self.tabs.len() - 1;
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(terminal) = self.terminal() {
            window.focus(&terminal.focus_handle(cx), cx);
        }
    }

    fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.tabs[index]
            .terminal
            .focus_handle(cx)
            .is_focused(window);
        let terminal = self.tabs[index].terminal.read(cx);
        if let Some(session) = terminal.session.filter(|_| terminal.is_running()) {
            cx.emit(TerminalPanelEvent::Interrupted(session));
        }
        self.tabs.remove(index);
        if index < self.active || self.active == self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        if self.tabs.is_empty() {
            cx.emit(TerminalPanelEvent::Empty);
        } else if focused {
            self.focus(window, cx);
        }
        cx.notify();
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let tabs = self.tabs.iter().enumerate().map(|(index, tab)| {
            let name = &tab.terminal.read(cx).name;
            let title = match tab.number {
                1 => name.clone(),
                number => format!("{name} ({number})"),
            };
            div()
                .id(("terminal", index))
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .h(px(26.))
                .pl_2()
                .pr_1()
                .rounded(px(4.))
                .cursor_pointer()
                .when(index == self.active, |tab| tab.bg(colors.pressed()))
                .hover(move |tab| tab.bg(colors.hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.active = index;
                    this.focus(window, cx);
                    cx.notify();
                }))
                .child(SharedString::from(title))
                .child(
                    icon_button(
                        ("close-terminal", index),
                        icons::CLOSE,
                        colors.muted,
                        18.,
                        colors,
                    )
                    .debug_selector(move || format!("close-terminal-{index}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close(index, window, cx);
                    })),
                )
        });
        let tabs: Vec<_> = tabs.collect();
        let new = icon_button("new-terminal", icons::PLUS, colors.muted, 26., colors)
            .debug_selector(|| "new-terminal".into())
            .tooltip(hint("Nuovo terminale".into()))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(NewTerminal::default()), cx));
        let choose = icon_button(
            "choose-shell",
            icons::CHEVRON_DOWN,
            colors.muted,
            26.,
            colors,
        )
        .tooltip(hint("Scegli la shell".into()))
        .on_click(|_, window, cx| window.dispatch_action(Box::new(ChooseShell), cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("terminals")
                    .flex()
                    .flex_none()
                    .gap_1()
                    .px_2()
                    .pb_1()
                    .overflow_x_scroll()
                    .children(tabs)
                    .child(new)
                    .child(choose),
            )
            .child(div().flex_1().min_h_0().children(self.terminal().cloned()))
    }
}

impl Workspace {
    /// Apre un terminale, nella cartella del progetto se non se ne indica un'altra.
    pub fn new_terminal(
        &mut self,
        action: &NewTerminal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_terminal(action, window, cx);
        self.open_tool(TERMINAL, window, cx);
    }

    fn add_terminal(&mut self, action: &NewTerminal, window: &mut Window, cx: &mut Context<Self>) {
        let settings = cx.global_mut::<Settings>();
        if let Some(shell) = &action.shell {
            let shell = Some(shell.clone());
            if let Err(error) = settings.change(|preferences| preferences.shell = shell) {
                self.show(error, true, cx);
            }
        }
        let chosen = action.shell.clone();
        let chosen = chosen.or_else(|| cx.global::<Settings>().preferences().shell.clone());
        let shell = match chosen {
            Some(program) => Shell::new(Path::new(&program)),
            None => match shell::installed().into_iter().next() {
                Some(shell) => shell,
                None => return self.show("Nessuna shell trovata", true, cx),
            },
        };
        let directory = action.directory.clone().or_else(|| self.project(cx));
        self.terminals.update(cx, |terminals, cx| {
            terminals.add(&shell, directory, window, cx)
        });
    }

    /// Il pannello è appena diventato visibile.
    pub fn terminal_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminals.read(cx).is_empty() {
            self.add_terminal(&NewTerminal::default(), window, cx);
        }
    }

    pub fn terminal_event(
        &mut self,
        _: &Entity<TerminalPanel>,
        event: &TerminalPanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalPanelEvent::Empty if self.is_tool_open(TERMINAL) => {
                self.toggle_tool(TERMINAL, window, cx)
            }
            TerminalPanelEvent::Empty => {}
            TerminalPanelEvent::Left => self.refresh_all(window, cx),
            TerminalPanelEvent::Interrupted(session) => {
                if self.debugger.read(cx).is_session(*session) {
                    self.stop_debugging(cx);
                }
            }
        }
    }

    pub fn choose_shell(&mut self, _: &ChooseShell, window: &mut Window, cx: &mut Context<Self>) {
        let items = shell::installed().into_iter().map(|shell| {
            let program = shell.program.display().to_string();
            PaletteItem {
                title: shell.name.into(),
                source: program.clone().into(),
                action: Box::new(NewTerminal {
                    shell: Some(program),
                    directory: None,
                }),
            }
        });
        let items = items.collect();
        self.close_overlays(window, cx);
        self.show_palette(items, "Shell del terminale", window, cx);
    }

    pub fn terminal_menu(&mut self, menu: &TerminalMenu, _: &mut Window, cx: &mut Context<Self>) {
        let can_paste = (cx.read_from_clipboard()).is_some_and(|item| item.text().is_some());
        let items = vec![
            MenuItem::new("copy", "Copia", Copy).map(|item| item.enabled(menu.has_selection)),
            MenuItem::new("paste", "Incolla", Paste).map(|item| item.enabled(can_paste)),
            None,
            MenuItem::new("new-terminal", "Nuovo terminale", NewTerminal::default()),
            MenuItem::new("choose-shell", "Shell del terminale…", ChooseShell),
        ];
        self.show_context_menu(menu.position, items, cx);
    }
}
