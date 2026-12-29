//! Pannello Esecuzione: una scheda per ogni programma avviato, con l'output in diretta.

use std::time::Duration;

use developme_core::Document;
use developme_plugin_api::Process;
use gpui::{Context, Entity, EventEmitter, SharedString, Task, Window, div, prelude::*, px};

use crate::{
    docks::hint,
    editor::Editor,
    icons::{self, icon},
    process::{self, Running, StreamEvent},
    theme,
    widgets::icon_button,
};

/// Oltre, si perde l'output più vecchio.
pub const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;

/// Quanto può metterci a chiudersi un programma che non serve più.
const FAREWELL: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct ConsoleSpec {
    pub title: String,
    /// La riga mostrata prima dell'output.
    pub description: String,
    pub process: Process,
    /// Il plugin da avvisare alla fine, se il processo ha un `callback`.
    pub plugin: Option<String>,
}

pub struct ConsoleFinished {
    pub spec: ConsoleSpec,
    pub success: bool,
}

struct Console {
    spec: ConsoleSpec,
    output: Entity<Editor>,
    running: Option<Running>,
    /// Il secondo tentativo di fermarlo è forzato.
    stopping: bool,
    restart: bool,
    success: Option<bool>,
    /// Il numero di questo avvio.
    run: u64,
    _reader: Option<Task<()>>,
}

pub struct ConsoleView {
    consoles: Vec<Console>,
    active: usize,
    last_run: u64,
}

impl EventEmitter<ConsoleFinished> for ConsoleView {}

impl ConsoleView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.on_app_quit(|this, _| {
            this.consoles.clear();
            async {}
        })
        .detach();
        Self {
            consoles: Vec::new(),
            active: 0,
            last_run: 0,
        }
    }

    pub fn is_running(&self) -> bool {
        self.consoles
            .iter()
            .any(|console| console.running.is_some())
    }

    #[cfg(test)]
    pub fn output(&self, cx: &gpui::App) -> String {
        self.consoles[self.active].output.read(cx).document.text()
    }

    /// L'avvio in corso nella scheda con questo titolo.
    pub fn running(&self, title: &str) -> Option<u64> {
        let mut consoles = self.consoles.iter();
        let found = consoles.find(|console| console.spec.title == title)?;
        found.running.is_some().then_some(found.run)
    }

    /// Falso quando quel programma è finito.
    pub fn is_run(&self, run: u64) -> bool {
        self.position(run).is_some()
    }

    fn position(&self, run: u64) -> Option<usize> {
        let mut consoles = self.consoles.iter();
        consoles.position(|console| console.run == run && console.running.is_some())
    }

    /// Ferma quel programma, con la forza se non finisce da sé.
    pub fn end(&mut self, run: u64, cx: &mut Context<Self>) {
        let Some(index) = self.position(run) else {
            return;
        };
        self.stop(index, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FAREWELL).await;
            this.update(cx, |this, cx| {
                if let Some(index) = this.position(run) {
                    this.stop(index, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Riusa la scheda con lo stesso titolo. Se è ancora in corso, prima la ferma.
    pub fn run(&mut self, spec: ConsoleSpec, window: &mut Window, cx: &mut Context<Self>) {
        let existing = (self.consoles.iter()).position(|console| console.spec.title == spec.title);
        let index = existing.unwrap_or_else(|| {
            self.consoles.push(Console {
                spec: spec.clone(),
                output: cx.new(Editor::log),
                running: None,
                stopping: false,
                restart: false,
                success: None,
                run: 0,
                _reader: None,
            });
            self.consoles.len() - 1
        });
        self.active = index;
        self.consoles[index].spec = spec;
        if self.consoles[index].running.is_some() {
            self.consoles[index].restart = true;
            self.stop(index, cx);
        } else {
            self.start(index, window, cx);
        }
        cx.notify();
    }

    fn start(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.last_run += 1;
        let console = &mut self.consoles[index];
        console.run = self.last_run;
        console.stopping = false;
        console.restart = false;
        console.success = None;
        let header = format!("> {}\n", console.spec.description);
        console.output.update(cx, |output, cx| {
            output.set_document(Document::log(), window, cx);
            output.document.append(&header, OUTPUT_LIMIT);
        });
        let output = console.output.clone();
        let (running, events) = match process::stream(&console.spec.process) {
            Ok(started) => started,
            Err(error) => {
                let text = format!("Impossibile avviare: {error}\n");
                append(&output, &text, window, cx);
                self.finished(&output, false, window, cx);
                return;
            }
        };
        console.running = Some(running);
        console._reader = Some(cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events.recv().await {
                // Tutto ciò che è già arrivato, in un solo aggiornamento.
                let mut text = String::new();
                let mut finished = None;
                for event in
                    std::iter::once(event).chain(std::iter::from_fn(|| events.try_recv().ok()))
                {
                    match event {
                        StreamEvent::Text(part) => text += &part,
                        StreamEvent::Finished {
                            success, summary, ..
                        } => {
                            text += &format!("\n{summary}\n");
                            finished = Some(success);
                        }
                    }
                }
                let updated = this.update_in(cx, |this, window, cx| {
                    append(&output, &text, window, cx);
                    if let Some(success) = finished {
                        this.finished(&output, success, window, cx);
                    }
                });
                if updated.is_err() {
                    return;
                }
            }
        }));
    }

    fn finished(
        &mut self,
        output: &Entity<Editor>,
        success: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .consoles
            .iter()
            .position(|console| console.output == *output)
        else {
            return;
        };
        let console = &mut self.consoles[index];
        console.running = None;
        console.success = Some(success);
        cx.emit(ConsoleFinished {
            spec: console.spec.clone(),
            success,
        });
        cx.notify();
        if console.restart {
            // Non subito: questo aggiornamento arriva dal lettore che `start` sostituisce.
            cx.defer_in(window, move |this, window, cx| {
                if index < this.consoles.len() && this.consoles[index].running.is_none() {
                    this.start(index, window, cx);
                    cx.notify();
                }
            });
        }
    }

    fn stop(&mut self, index: usize, cx: &mut Context<Self>) {
        let console = &mut self.consoles[index];
        if let Some(running) = &console.running {
            running.stop(console.stopping);
            console.stopping = true;
            cx.notify();
        }
    }

    /// Ferma il programma mostrato o, se è già finito, l'ultimo avviato ancora in corso.
    pub fn stop_current(&mut self, cx: &mut Context<Self>) {
        let running = |console: &Console| console.running.is_some();
        let index = match self.consoles.get(self.active) {
            Some(console) if running(console) => Some(self.active),
            _ => self.consoles.iter().rposition(running),
        };
        if let Some(index) = index {
            self.stop(index, cx);
        }
    }

    fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let console = self.consoles.remove(index);
        if console.output.read(cx).focus.is_focused(window) {
            window.dispatch_action(Box::new(crate::commands::FocusEditor), cx);
        }
        if index < self.active || self.active == self.consoles.len() {
            self.active = self.active.saturating_sub(1);
        }
        cx.notify();
    }
}

/// Aggiunge in fondo a un registro, che scorre se il cursore era alla fine.
pub fn append<T>(output: &Entity<Editor>, text: &str, window: &mut Window, cx: &mut Context<T>) {
    output.update(cx, |output, cx| {
        let end = output.document.len();
        let follow = output.document.selection().head == end;
        output.document.append(text, OUTPUT_LIMIT);
        if follow {
            output.changed(window, cx);
        }
        cx.notify();
    });
}

impl Render for ConsoleView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let Some(active) = self.consoles.get(self.active) else {
            return div()
                .px_3()
                .py_2()
                .text_color(colors.muted)
                .child("Nessun programma avviato");
        };
        let tool = |id: &'static str, source: &'static str, name: &str| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .flex()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded_sm()
                .cursor_pointer()
                .hover(move |button| button.bg(colors.hover))
                .tooltip(hint(name.to_owned()))
                .child(icon(source, 16., colors.text))
        };
        let index = self.active;
        let running = active.running.is_some();
        let output = active.output.clone();
        let tabs = self.consoles.iter().enumerate().map(|(index, console)| {
            let color = match (&console.running, console.success) {
                (Some(_), _) => colors.added,
                (None, Some(false)) => colors.error,
                (None, _) => colors.muted,
            };
            div()
                .id(("console", index))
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.active = index;
                    cx.notify();
                }))
                .child(div().size(px(7.)).rounded_full().bg(color))
                .child(SharedString::from(console.spec.title.clone()))
                .child(
                    icon_button(
                        ("close-console", index),
                        icons::CLOSE,
                        colors.muted,
                        18.,
                        colors,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close(index, window, cx);
                    })),
                )
        });
        let tabs: Vec<_> = tabs.collect();
        div()
            .size_full()
            .flex()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .w(px(34.))
                    .child(
                        tool("console-rerun", icons::RERUN, "Esegui di nuovo").on_click(
                            cx.listener(move |this, _, window, cx| {
                                let spec = this.consoles[index].spec.clone();
                                this.run(spec, window, cx);
                            }),
                        ),
                    )
                    .when(running, |tools| {
                        tools.child(
                            tool("console-stop", icons::STOP, "Ferma (due volte: forza)")
                                .on_click(cx.listener(move |this, _, _, cx| this.stop(index, cx))),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id("consoles")
                            .flex()
                            .flex_none()
                            .gap_1()
                            .pb_1()
                            .overflow_x_scroll()
                            .children(tabs),
                    )
                    .child(div().flex_1().min_h_0().child(output)),
            )
    }
}
