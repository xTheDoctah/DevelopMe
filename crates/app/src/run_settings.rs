//! Finestra per creare e modificare le configurazioni di esecuzione.

use std::path::PathBuf;

use gpui::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Stateful,
    Window, div, prelude::*, px, relative,
};

use crate::{
    commands::{Indent, Newline, Outdent},
    dev_server::Address,
    editor::Editor,
    run::{self, Attach, DebugConfiguration, RunConfiguration},
    settings::Settings,
    theme::{self, Colors},
    widgets::{button, field, popup, primary_button},
};

pub enum RunSettingsEvent {
    Closed,
    /// Il nome della configurazione selezionata.
    Saved(Option<String>),
}

pub struct RunSettings {
    project: PathBuf,
    configurations: Vec<RunConfiguration>,
    selected: usize,
    /// Nome, comando, cartella, variabili d'ambiente; con il debug, programma e argomenti, o
    /// indirizzo, cartella locale e remota; per Java, il classpath; per un browser, la cartella
    /// web.
    fields: [Entity<Editor>; 10],
    /// Il tipo di debug scelto. Vuoto se non è configurato.
    adapter: String,
    target: Target,
    terminal: bool,
    error: Option<String>,
}

/// Dove cominciano i campi del debug.
const DEBUG_FIELDS: usize = 4;
const PROGRAM: usize = 4;
const ARGUMENTS: usize = 5;
const LOCAL: usize = 6;
const REMOTE: usize = 7;
const CLASSPATH: usize = 8;
const WEB_ROOT: usize = 9;
const LABELS: [&str; 10] = [
    "Nome",
    "Comando",
    "Cartella, relativa al progetto",
    "Variabili d'ambiente, una per riga: NOME=valore",
    "Programma da esaminare, relativo alla cartella",
    "Argomenti del programma, uno per riga",
    "Cartella dei sorgenti qui, relativa alla cartella",
    "La stessa cartella dove gira il programma, se è diversa, come /app",
    "Classpath, una voce per riga: vuoto se deve compilare Fucina",
    "Cartella web, da cui partono i percorsi delle source map: di solito vuota",
];
const ADAPTERS: [(&str, &str); 6] = [
    ("", "Nessuno"),
    (run::PYTHON, "Python"),
    (run::NATIVE, "Programma nativo"),
    (run::JAVA, "Java"),
    (run::NODE, "Node"),
    (run::BROWSER, "Browser"),
];

/// Cosa si esamina con Python.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    File,
    Module,
    /// Un programma già avviato, che aspetta a un indirizzo.
    Address,
}

const TARGETS: [(Target, &str); 3] = [
    (Target::File, "File"),
    (Target::Module, "Modulo"),
    (Target::Address, "Programma in ascolto"),
];

impl EventEmitter<RunSettingsEvent> for RunSettings {}

impl RunSettings {
    pub fn new(
        project: PathBuf,
        mut configurations: Vec<RunConfiguration>,
        selected: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if configurations.is_empty() {
            configurations.push(RunConfiguration::default());
        }
        let mut this = Self {
            project,
            selected: selected.min(configurations.len() - 1),
            configurations,
            fields: std::array::from_fn(|_| cx.new(|cx| Editor::field("", cx))),
            adapter: String::new(),
            target: Target::File,
            terminal: false,
            error: None,
        };
        this.show_selected(window, cx);
        this
    }

    fn show_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let configuration = self
            .configurations
            .get(self.selected)
            .cloned()
            .unwrap_or_default();
        let environment: Vec<_> = configuration
            .environment
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let debug = configuration.debug.unwrap_or_default();
        self.adapter = debug.adapter;
        self.terminal = debug.terminal;
        self.target = match (debug.module, &debug.attach) {
            (_, Some(_)) => Target::Address,
            (true, None) => Target::Module,
            (false, None) => Target::File,
        };
        let attach = debug.attach.unwrap_or_default();
        let texts = [
            configuration.name,
            configuration.command,
            configuration.directory,
            environment.join("\n"),
            debug.program,
            debug.arguments.join("\n"),
            attach.local,
            attach.remote,
            debug.classpath.join("\n"),
            debug.web_root,
        ];
        for (field, text) in self.fields.iter().zip(texts) {
            field.update(cx, |field, cx| {
                field.set_document(developme_core::Document::new(&text), window, cx)
            });
        }
        cx.notify();
    }

    /// Riporta i campi nella configurazione selezionata.
    fn collect(&mut self, cx: &App) -> Result<(), String> {
        let text = |index: usize| self.fields[index].read(cx).document.text();
        let environment = run::parse_environment(&text(3))?;
        let old = self.configurations.get(self.selected);
        let old = old.and_then(|configuration| configuration.debug.as_ref());
        let debug = (!self.adapter.is_empty()).then(|| {
            let arguments = text(ARGUMENTS);
            // Scritti a mano nel file possono essere vuoti o su più righe: se nessuno li
            // tocca restano così.
            let same = old.filter(|old| old.arguments.join("\n") == arguments);
            let classpath = text(CLASSPATH);
            let old = old.filter(|old| old.adapter == self.adapter);
            DebugConfiguration {
                adapter: self.adapter.clone(),
                program: text(PROGRAM).trim().to_owned(),
                arguments: same.map_or_else(
                    || run::parse_arguments(&arguments),
                    |old| old.arguments.clone(),
                ),
                module: self.target == Target::Module,
                terminal: self.terminal,
                attach: (self.target == Target::Address).then(|| Attach {
                    local: text(LOCAL).trim().to_owned(),
                    remote: text(REMOTE).trim().to_owned(),
                }),
                web_root: match self.adapter == run::BROWSER {
                    true => text(WEB_ROOT).trim().to_owned(),
                    false => String::new(),
                },
                classpath: match old {
                    Some(old) if old.classpath.join("\n") == classpath => old.classpath.clone(),
                    _ if self.adapter == run::JAVA => run::parse_arguments(&classpath),
                    _ => Vec::new(),
                },
            }
        });
        let new = RunConfiguration {
            name: text(0).trim().to_owned(),
            command: text(1).trim().to_owned(),
            directory: text(2).trim().to_owned(),
            environment,
            debug,
        };
        if let Some(configuration) = self.configurations.get_mut(self.selected) {
            *configuration = new;
        }
        Ok(())
    }

    /// Esegue `change` solo se i campi attuali sono validi.
    fn switch(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Self),
    ) {
        self.error = self.collect(cx).err();
        if self.error.is_none() {
            change(self);
            self.show_selected(window, cx);
            window.focus(&self.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected < self.configurations.len() {
            self.configurations.remove(self.selected);
        }
        self.selected = self
            .selected
            .min(self.configurations.len().saturating_sub(1));
        self.error = None;
        self.show_selected(window, cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let result = self
            .collect(cx)
            .and_then(|()| self.validate())
            .and_then(|()| run::save(&self.project, self.configurations.clone()));
        match result {
            Ok(()) => {
                let selected = self.configurations.get(self.selected);
                let name = selected.map(|configuration| configuration.name.clone());
                cx.emit(RunSettingsEvent::Saved(name));
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    fn validate(&self) -> Result<(), String> {
        for (index, configuration) in self.configurations.iter().enumerate() {
            let name = &configuration.name;
            if name.is_empty() {
                return Err("ogni configurazione ha bisogno di un nome".into());
            }
            let debug = configuration.debug.as_ref();
            let address = debug.filter(|debug| debug.attach.is_some());
            let page = debug.filter(|debug| debug.adapter == run::BROWSER);
            // Per collegarsi a ciò che è già avviato non serve.
            if configuration.command.is_empty() && address.is_none() && page.is_none() {
                return Err(format!("«{name}» non ha un comando"));
            }
            if !self.project.join(&configuration.directory).is_dir() {
                return Err(format!("«{name}»: la cartella non esiste"));
            }
            if let Some(debug) = page {
                Address::parse(&debug.program).map_err(|error| format!("«{name}»: {error}"))?;
            } else if let Some(debug) = debug.filter(|debug| debug.program.is_empty()) {
                let what = match (debug.module, address) {
                    (_, Some(_)) => "l'indirizzo, come localhost:5678",
                    (true, None) => "il modulo",
                    (false, None) => "il programma",
                };
                return Err(format!(
                    "«{name}»: per il debug indica {what}, oppure scegli Nessuno"
                ));
            }
            if let Some(debug) = address {
                run::parse_address(&debug.program).map_err(|error| format!("«{name}»: {error}"))?;
            }
            if self.configurations[..index]
                .iter()
                .any(|other| other.name == *name)
            {
                return Err(format!("ci sono due configurazioni «{name}»"));
            }
        }
        Ok(())
    }

    /// I campi del debug si vedono solo se è configurato, e se servono.
    fn visible(&self) -> Vec<usize> {
        let debug: &[usize] = match (self.adapter.as_str(), self.target) {
            ("", _) => &[],
            (run::BROWSER, _) => &[PROGRAM, WEB_ROOT, ARGUMENTS],
            (run::JAVA, _) => &[PROGRAM, ARGUMENTS, CLASSPATH],
            (_, Target::Address) => &[PROGRAM, LOCAL, REMOTE],
            (_, _) => &[PROGRAM, ARGUMENTS],
        };
        (0..DEBUG_FIELDS).chain(debug.iter().copied()).collect()
    }

    fn label(&self, field: usize) -> &'static str {
        if self.adapter == run::BROWSER {
            match field {
                PROGRAM => return "Indirizzo della pagina. Vuoto: http://localhost:4200",
                ARGUMENTS => return "Argomenti per il browser, uno per riga",
                _ => {}
            }
        }
        match (field, self.target) {
            (PROGRAM, _) if self.adapter == run::JAVA => {
                "File .java relativo alla cartella, o classe come it.prova.Main"
            }
            (PROGRAM, Target::Module) => "Modulo da esaminare, come pytest o pacchetto.modulo",
            (PROGRAM, Target::Address) => "Indirizzo di debugpy: computer:porta",
            _ => LABELS[field],
        }
    }

    /// Cambia tipo di debug, togliendo le scelte che non ha.
    fn choose_adapter(&mut self, adapter: &str) {
        if self.adapter == adapter {
            return;
        }
        self.adapter = adapter.to_owned();
        if adapter != run::PYTHON {
            self.target = Target::File;
        }
        self.terminal &= run::has_terminal(adapter);
    }

    fn move_focus(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let fields = self.visible();
        let focused = |&field: &usize| self.fields[field].read(cx).focus.is_focused(window);
        let current = fields.iter().position(focused).unwrap_or(0);
        let step = if back { fields.len() - 1 } else { 1 };
        let next = (current + step) % fields.len();
        let focus = self.fields[fields[next]].focus_handle(cx);
        window.focus(&focus, cx);
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => cx.emit(RunSettingsEvent::Closed),
            "enter" if event.keystroke.modifiers.secondary(cx) => self.save(cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

/// Le scelte del debug.
impl RunSettings {
    fn target_choice(&self, colors: Colors, cx: &Context<Self>) -> Div {
        let buttons = TARGETS
            .into_iter()
            .enumerate()
            .map(|(index, (target, title))| {
                button(("run-target", index), title, colors)
                    .debug_selector(move || format!("run-target-{index}"))
                    .when(self.target == target, |button| button.bg(colors.selection))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.target = target;
                        // Il programma, qui, lo avvia qualcun altro.
                        this.terminal &= target != Target::Address;
                        window.focus(&this.fields[PROGRAM].focus_handle(cx), cx);
                        cx.notify();
                    }))
            });
        choice("Cosa esaminare", buttons, colors)
    }

    fn terminal_choice(&self, colors: Colors, cx: &Context<Self>) -> Div {
        let titles = ["Pannello Debug", "Terminale, con l'input da tastiera"];
        let buttons = titles.into_iter().enumerate().map(|(index, title)| {
            let terminal = index == 1;
            button(("run-terminal", index), title, colors)
                .debug_selector(move || format!("run-terminal-{index}"))
                .when(self.terminal == terminal, |button| {
                    button.bg(colors.selection)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.terminal = terminal;
                    cx.notify();
                }))
        });
        choice("Input e output del programma", buttons, colors)
    }
}

fn choice(
    title: &'static str,
    buttons: impl Iterator<Item = Stateful<Div>>,
    colors: Colors,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_color(colors.muted).child(title))
        .child(div().flex().flex_wrap().gap_1().children(buttons))
}

impl Focusable for RunSettings {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.fields[0].focus_handle(cx)
    }
}

impl Render for RunSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let line_height = cx.global::<Settings>().preferences().editor_line_height();
        let names = self
            .configurations
            .iter()
            .enumerate()
            .map(|(index, configuration)| {
                let name = match configuration.name.as_str() {
                    "" => "Senza nome".to_owned(),
                    name => name.to_owned(),
                };
                div()
                    .id(("configuration", index))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .truncate()
                    .cursor_pointer()
                    .when(index == self.selected, |row| row.bg(colors.selection))
                    .hover(move |row| row.bg(colors.hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.switch(window, cx, |this| this.selected = index)
                    }))
                    .child(name)
            });
        let names: Vec<_> = names.collect();
        let fields = self.visible().into_iter().map(|index| {
            let editor = &self.fields[index];
            let rows = [1., 1., 1., 5., 1., 3., 1., 1., 3., 1.][index];
            let multiline = rows > 1.;
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_color(colors.muted).child(self.label(index)))
                .child(
                    field(editor, colors, window, cx)
                        .debug_selector(|| format!("run-field-{index}"))
                        .h(line_height * rows + px(6.))
                        .when(!multiline, |input| {
                            // Su una riga sola, Invio conferma.
                            input.capture_action(cx.listener(|this, _: &Newline, _, cx| {
                                cx.stop_propagation();
                                this.save(cx);
                            }))
                        }),
                )
        });
        let mut fields: Vec<_> = fields.collect();
        let adapters = ADAPTERS
            .iter()
            .enumerate()
            .map(|(index, (adapter, title))| {
                button(("run-debug", index), *title, colors)
                    .debug_selector(|| format!("run-debug-{index}"))
                    .when(self.adapter == *adapter, |button| {
                        button.bg(colors.selection)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_adapter(adapter);
                        let index = if adapter.is_empty() { 0 } else { DEBUG_FIELDS };
                        let focus = this.fields[index].focus_handle(cx);
                        window.focus(&focus, cx);
                        cx.notify();
                    }))
            });
        let debug = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_color(colors.muted).child("Debug"))
            .child(div().flex().flex_wrap().gap_1().children(adapters));
        let choices = [
            (self.adapter == run::PYTHON).then(|| self.target_choice(colors, cx)),
            (run::has_terminal(&self.adapter) && self.target != Target::Address)
                .then(|| self.terminal_choice(colors, cx)),
        ];
        let choices = std::iter::once(debug).chain(choices.into_iter().flatten());
        fields.splice(DEBUG_FIELDS..DEBUG_FIELDS, choices);
        let empty = self.configurations.is_empty();
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(
                popup(colors)
                    .flex()
                    .flex_col()
                    .w(px(760.))
                    .max_w(relative(0.94))
                    .max_h(relative(0.94))
                    .on_key_down(cx.listener(Self::key_down))
                    .capture_action(cx.listener(|this, _: &Indent, window, cx| {
                        cx.stop_propagation();
                        this.move_focus(false, window, cx);
                    }))
                    .capture_action(cx.listener(|this, _: &Outdent, window, cx| {
                        cx.stop_propagation();
                        this.move_focus(true, window, cx);
                    }))
                    .child(
                        div()
                            .px_4()
                            .py_2()
                            .border_b_1()
                            .border_color(colors.border)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Configurazioni di esecuzione"),
                    )
                    .child(
                        div()
                            .flex()
                            .min_h_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_none()
                                    .gap_1()
                                    .w(px(200.))
                                    .p_2()
                                    .border_r_1()
                                    .border_color(colors.border)
                                    .child(
                                        div()
                                            .id("configurations")
                                            .flex_1()
                                            .min_h(px(120.))
                                            .overflow_y_scroll()
                                            .children(names),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap_1()
                                            .child(button("run-new", "Nuova", colors).on_click(
                                                cx.listener(|this, _, window, cx| {
                                                    this.switch(window, cx, |this| {
                                                        this.configurations
                                                            .push(RunConfiguration::default());
                                                        this.selected =
                                                            this.configurations.len() - 1;
                                                    })
                                                }),
                                            ))
                                            .when(!empty, |buttons| {
                                                buttons.child(
                                                    button("run-remove", "Elimina", colors)
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.remove(window, cx)
                                                            },
                                                        )),
                                                )
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .id("run-form")
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_y_scroll()
                                    .gap_3()
                                    .p_3()
                                    .when(!empty, |form| form.children(fields)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .py_2()
                            .border_t_1()
                            .border_color(colors.border)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(colors.error)
                                    .child(self.error.clone().unwrap_or_default()),
                            )
                            .child(button("run-cancel", "Annulla", colors).on_click(
                                cx.listener(|_, _, _, cx| cx.emit(RunSettingsEvent::Closed)),
                            ))
                            .child(
                                primary_button("run-save", "Salva", colors)
                                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                            ),
                    ),
            )
    }
}
