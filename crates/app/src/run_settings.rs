//! Finestra per creare e modificare le configurazioni di esecuzione.

use std::path::PathBuf;

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Window, div,
    prelude::*, px, relative,
};

use crate::{
    commands::{Indent, Newline, Outdent},
    editor::Editor,
    run::{self, RunConfiguration},
    settings::Settings,
    settings_view::button,
    theme,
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
    /// Nome, comando, cartella, variabili d'ambiente.
    fields: [Entity<Editor>; 4],
    error: Option<String>,
}

const LABELS: [&str; 4] = [
    "Nome",
    "Comando",
    "Cartella, relativa al progetto",
    "Variabili d'ambiente, una per riga: NOME=valore",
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
        let texts = [
            configuration.name,
            configuration.command,
            configuration.directory,
            environment.join("\n"),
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
        let new = RunConfiguration {
            name: text(0).trim().to_owned(),
            command: text(1).trim().to_owned(),
            directory: text(2).trim().to_owned(),
            environment,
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
            if configuration.command.is_empty() {
                return Err(format!("«{name}» non ha un comando"));
            }
            if !self.project.join(&configuration.directory).is_dir() {
                return Err(format!("«{name}»: la cartella non esiste"));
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

    fn move_focus(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        let focused = |field: &Entity<Editor>| field.read(cx).focus.is_focused(window);
        let current = self.fields.iter().position(focused).unwrap_or(0);
        let next = (current + step) % self.fields.len();
        let focus = self.fields[next].focus_handle(cx);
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

impl Focusable for RunSettings {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.fields[0].focus_handle(cx)
    }
}

impl Render for RunSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let fields = self.fields.iter().enumerate().map(|(index, field)| {
            let multiline = index == 3;
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_color(colors.muted).child(LABELS[index]))
                .child(
                    div()
                        .debug_selector(|| format!("run-field-{index}"))
                        .h(line_height * if multiline { 5. } else { 1. } + px(2.))
                        .border_1()
                        .border_color(colors.border)
                        .when(!multiline, |field| {
                            // Su una riga sola, Invio conferma.
                            field.capture_action(cx.listener(|this, _: &Newline, _, cx| {
                                cx.stop_propagation();
                                this.save(cx);
                            }))
                        })
                        .child(field.clone()),
                )
        });
        let fields: Vec<_> = fields.collect();
        let empty = self.configurations.is_empty();
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(760.))
                    .max_w(relative(0.94))
                    .max_h(relative(0.94))
                    .rounded_md()
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.panel)
                    .shadow_lg()
                    .on_key_down(cx.listener(Self::key_down))
                    .capture_action(cx.listener(|this, _: &Indent, window, cx| {
                        cx.stop_propagation();
                        this.move_focus(1, window, cx);
                    }))
                    .capture_action(cx.listener(|this, _: &Outdent, window, cx| {
                        cx.stop_propagation();
                        this.move_focus(this.fields.len() - 1, window, cx);
                    }))
                    .child(
                        div()
                            .px_4()
                            .py_2()
                            .border_b_1()
                            .border_color(colors.border)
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
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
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
                                button("run-save", "Salva", colors)
                                    .bg(colors.selection)
                                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                            ),
                    ),
            )
    }
}
