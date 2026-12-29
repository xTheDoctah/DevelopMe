//! Finestra delle impostazioni: temi e scorciatoie.

use std::{fs, path::Path};

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Keystroke,
    MouseButton, PathPromptOptions, PromptButton, PromptLevel, SharedString, Subscription, Window,
    div, prelude::*, px, relative,
};

use crate::{
    commands,
    external_plugins::Candidate,
    icons,
    sdk_page::SdkPage,
    settings::{ImportTarget, Preferences, Settings},
    theme::{self, Colors, Theme},
    widgets::{button, checkbox, icon_button, popup},
};

#[derive(Clone, Copy, PartialEq)]
enum Section {
    General,
    Editor,
    Themes,
    Keybindings,
    Plugins,
    Sdks,
}

/// Le parti che la prima schermata mostra al suo interno.
#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Customize,
    Plugins,
}

struct PreferenceOption {
    section: Section,
    id: &'static str,
    title: &'static str,
    detail: &'static str,
    kind: Kind,
}

enum Kind {
    Toggle(fn(&mut Preferences) -> &mut bool),
    Number {
        get: fn(&mut Preferences) -> &mut f32,
        step: f32,
        unit: &'static str,
    },
    Count(fn(&mut Preferences) -> &mut usize),
}

const OPTIONS: [PreferenceOption; 14] = [
    PreferenceOption {
        section: Section::General,
        id: "ui-font-size",
        title: "Dimensione del testo dell'interfaccia",
        detail: "Menu, pannelli e finestre",
        kind: Kind::Number {
            get: |preferences| &mut preferences.ui_font_size,
            step: 1.,
            unit: " px",
        },
    },
    PreferenceOption {
        section: Section::General,
        id: "status-bar",
        title: "Barra di stato",
        detail: "Se è nascosta, compare solo per i messaggi",
        kind: Kind::Toggle(|preferences| &mut preferences.status_bar),
    },
    PreferenceOption {
        section: Section::General,
        id: "reopen-project",
        title: "Riapri l'ultimo progetto",
        detail: "All'avvio, con i file che erano aperti",
        kind: Kind::Toggle(|preferences| &mut preferences.reopen_project),
    },
    PreferenceOption {
        section: Section::General,
        id: "check-updates",
        title: "Cerca aggiornamenti",
        detail: "All'avvio e una volta al giorno, su GitHub. Installa solo se lo chiedi",
        kind: Kind::Toggle(|preferences| &mut preferences.check_updates),
    },
    PreferenceOption {
        section: Section::General,
        id: "autosave",
        title: "Salvataggio automatico",
        detail: "Dopo una pausa, quando lasci la finestra e prima di chiudere. Non sovrascrive \
                 i file cambiati da altri programmi",
        kind: Kind::Toggle(|preferences| &mut preferences.autosave),
    },
    PreferenceOption {
        section: Section::General,
        id: "autosave-seconds",
        title: "Pausa prima di salvare",
        detail: "Vale solo con il salvataggio automatico attivo",
        kind: Kind::Number {
            get: |preferences| &mut preferences.autosave_seconds,
            step: 0.5,
            unit: " s",
        },
    },
    PreferenceOption {
        section: Section::General,
        id: "format-on-save",
        title: "Formatta al salvataggio",
        detail: "Solo quando salvi tu, non con il salvataggio automatico. Può eseguire il \
                 formattatore che sta nel progetto",
        kind: Kind::Toggle(|preferences| &mut preferences.format_on_save),
    },
    PreferenceOption {
        section: Section::General,
        id: "local-history",
        title: "Cronologia locale",
        detail: "Conserva per 30 giorni copie dei file di testo che salvi, rinomini o elimini",
        kind: Kind::Toggle(|preferences| &mut preferences.local_history),
    },
    PreferenceOption {
        section: Section::Editor,
        id: "editor-font-size",
        title: "Dimensione del font",
        detail: "",
        kind: Kind::Number {
            get: |preferences| &mut preferences.editor_font_size,
            step: 1.,
            unit: " px",
        },
    },
    PreferenceOption {
        section: Section::Editor,
        id: "line-height",
        title: "Altezza della riga",
        detail: "Rispetto al font",
        kind: Kind::Number {
            get: |preferences| &mut preferences.line_height,
            step: 0.1,
            unit: "×",
        },
    },
    PreferenceOption {
        section: Section::Editor,
        id: "tab-width",
        title: "Larghezza del rientro",
        detail: "Spazi inseriti con Tab e larghezza dei caratteri di tabulazione",
        kind: Kind::Count(|preferences| &mut preferences.tab_width),
    },
    PreferenceOption {
        section: Section::Editor,
        id: "completion",
        title: "Suggerimenti mentre scrivi",
        detail: "Parole chiave e nomi dei file aperti. Ctrl+Spazio li mostra comunque",
        kind: Kind::Toggle(|preferences| &mut preferences.completion),
    },
    PreferenceOption {
        section: Section::Editor,
        id: "line-numbers",
        title: "Numeri di riga",
        detail: "",
        kind: Kind::Toggle(|preferences| &mut preferences.line_numbers),
    },
    PreferenceOption {
        section: Section::Editor,
        id: "highlight-line",
        title: "Evidenzia la riga corrente",
        detail: "",
        kind: Kind::Toggle(|preferences| &mut preferences.highlight_current_line),
    },
];

pub struct SettingsClosed;

pub struct SettingsView {
    focus: FocusHandle,
    section: Section,
    /// Comando in attesa dei nuovi tasti. Finché la sottoscrizione vive, i tasti
    /// arrivano qui invece di eseguire comandi.
    recording: Option<(String, Subscription)>,
    /// Se è parte della prima schermata invece di una finestra.
    page: Option<Page>,
    /// Un plugin esterno che aspetta il consenso dell'utente.
    pub candidate: Option<Candidate>,
    /// Le versioni di Java, Node e npm. Assente nella prima schermata.
    pub sdks: Option<Entity<SdkPage>>,
    /// Esito dell'ultima operazione; `true` se è un errore.
    pub message: Option<(SharedString, bool)>,
}

impl EventEmitter<SettingsClosed> for SettingsView {}

impl SettingsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let problems = &cx.global::<Settings>().problems;
        let message = (!problems.is_empty()).then(|| (problems.join(" · ").into(), true));
        Self {
            focus: cx.focus_handle(),
            section: Section::General,
            page: None,
            recording: None,
            candidate: None,
            sdks: None,
            message,
        }
    }

    pub fn embedded(page: Page, cx: &mut Context<Self>) -> Self {
        Self {
            page: Some(page),
            message: None,
            ..Self::new(cx)
        }
    }

    /// Mostra la pagina delle versioni, con il cursore nell'elenco.
    pub fn show_sdks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.section = Section::Sdks;
        if let Some(page) = &self.sdks {
            window.focus(&page.focus_handle(cx), cx);
        }
        cx.notify();
    }

    pub fn report(&mut self, result: Result<String, String>, cx: &mut Context<Self>) {
        self.message = Some(match result {
            Ok(text) => (text.into(), false),
            Err(text) => (text.into(), true),
        });
        cx.notify();
    }

    // --- Temi ---

    fn select_theme(&mut self, name: &str, cx: &mut Context<Self>) {
        let result = cx.global_mut::<Settings>().select_theme(name);
        cx.refresh_windows();
        self.report(result.map(|()| format!("Tema attivo: {name}")), cx);
    }

    pub fn load_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = paths.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.first() {
                        this.import_theme(path, window, cx);
                    }
                }
                Ok(Err(error)) => this.report(Err(format!("{error:#}")), cx),
                Ok(Ok(None)) | Err(_) => {}
            })
            .ok();
        })
        .detach();
    }

    fn import_theme(&mut self, source: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let parsed = fs::read_to_string(source)
            .map_err(|error| error.to_string())
            .and_then(|json| Theme::parse(&json).map(|theme| (theme, json)));
        let (theme, json) = match parsed {
            Ok(parsed) => parsed,
            Err(error) => {
                self.report(Err(format!("Tema non caricato: {error}")), cx);
                return;
            }
        };
        match cx.global::<Settings>().import_target(&theme, source) {
            Err(error) => self.report(Err(error), cx),
            Ok(ImportTarget::New(target)) => self.finish_import(&theme.name, &json, &target, cx),
            Ok(ImportTarget::Replace(target)) => {
                let answer = window.prompt(
                    PromptLevel::Warning,
                    &format!("Sostituire il tema «{}»?", theme.name),
                    Some("Ne hai già caricato uno con lo stesso nome."),
                    &[
                        PromptButton::Ok("Sostituisci".into()),
                        PromptButton::Cancel("Annulla".into()),
                    ],
                    cx,
                );
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(0) = answer.await {
                        this.update(cx, |this, cx| {
                            this.finish_import(&theme.name, &json, &target, cx)
                        })
                        .ok();
                    }
                })
                .detach();
            }
        }
    }

    fn finish_import(&mut self, name: &str, json: &str, target: &Path, cx: &mut Context<Self>) {
        let result = cx.global_mut::<Settings>().import_theme(name, json, target);
        cx.refresh_windows();
        self.report(result.map(|()| format!("Tema caricato: {name}")), cx);
    }

    // --- Scorciatoie ---

    pub fn record(&mut self, id: String, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let interceptor = cx.intercept_keystrokes(move |event, _, cx| {
            cx.stop_propagation();
            view.update(cx, |this, cx| this.recorded(&event.keystroke, cx))
                .ok();
        });
        self.recording = Some((id, interceptor));
        self.message = None;
        cx.notify();
    }

    fn recorded(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let Some((id, _)) = &self.recording else {
            return;
        };
        // Un modificatore premuto da solo: la combinazione deve ancora arrivare.
        if matches!(
            keystroke.key.as_str(),
            "shift" | "control" | "alt" | "platform" | "function"
        ) {
            return;
        }
        let id = id.clone();
        if keystroke.key == "escape" {
            self.recording = None;
            cx.notify();
            return;
        }
        let result = commands::rebind(&id, keystroke, cx);
        // Con una combinazione rifiutata si resta in ascolto per riprovare.
        if result.is_ok() {
            self.recording = None;
        }
        self.report(result.map(|()| "Scorciatoia aggiornata".into()), cx);
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            cx.emit(SettingsClosed);
        }
    }

    // --- Disegno ---

    fn page(&self, page: Page, colors: Colors, cx: &mut Context<Self>) -> gpui::AnyElement {
        let heading = |text: &'static str| {
            div()
                .px_3()
                .pt_4()
                .pb_1()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(text)
        };
        let content = match page {
            Page::Plugins => self.plugins(colors, cx),
            Page::Customize => div()
                .id("customize")
                .size_full()
                .overflow_y_scroll()
                .child(heading("Tema"))
                .child(div().child(self.themes(colors, cx)))
                .child(heading("Generale"))
                .child(self.options(Section::General, colors, cx))
                .child(
                    div().flex().p_3().child(
                        button("all-settings", "Tutte le impostazioni…", colors)
                            .debug_selector(|| "all-settings".into())
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(commands::OpenSettings), cx)
                            }),
                    ),
                )
                .into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .child(div().flex_1().min_h_0().p_3().child(content))
            .children(self.message_bar(colors))
            .into_any_element()
    }

    fn message_bar(&self, colors: Colors) -> Option<impl IntoElement + use<>> {
        let (text, is_error) = self.message.clone()?;
        Some(
            div()
                .flex_none()
                .px_4()
                .py_2()
                .border_t_1()
                .border_color(colors.border)
                .text_color(if is_error { colors.error } else { colors.muted })
                .child(text),
        )
    }

    /// Righe con un interruttore o un numero, dalla tabella [`OPTIONS`].
    fn options(
        &self,
        section: Section,
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut preferences = cx.global::<Settings>().preferences().clone();
        let mut rows = Vec::new();
        for option in OPTIONS.iter().filter(|option| option.section == section) {
            let id = option.id;
            let control = match option.kind {
                Kind::Toggle(get) => toggle(id, *get(&mut preferences), colors)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(cx, |preferences| {
                            let value = get(preferences);
                            *value = !*value;
                        })
                    }))
                    .into_any_element(),
                Kind::Number { get, step, unit } => {
                    let value = *get(&mut preferences);
                    let change = move |step: f32| {
                        move |preferences: &mut Preferences| {
                            let value = get(preferences);
                            *value = ((*value + step) * 100.).round() / 100.;
                        }
                    };
                    stepper(id, format!("{value}{unit}"), step, colors, change, cx)
                }
                Kind::Count(get) => {
                    let value = *get(&mut preferences);
                    let change = move |step: f32| {
                        move |preferences: &mut Preferences| {
                            let value = get(preferences);
                            *value = value.saturating_add_signed(step as isize);
                        }
                    };
                    stepper(id, value.to_string(), 1., colors, change, cx)
                }
            };
            rows.push(option_row(option.title, option.detail, colors).child(control));
        }
        div().flex().flex_col().children(rows)
    }

    fn general(&self, colors: Colors, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("general")
            .size_full()
            .overflow_y_scroll()
            .child(self.options(Section::General, colors, cx))
            .child(
                option_row(
                    "File delle impostazioni",
                    "Contiene ogni valore, comprese scorciatoie e font. Le modifiche valgono appena lo salvi.",
                    colors,
                )
                .child(button("open-settings-file", "Apri", colors).debug_selector(|| "open-settings-file".into()).on_click(cx.listener(
                    |this, _, window, cx| match cx.global::<Settings>().ensure_file() {
                        Ok(path) => {
                            cx.emit(SettingsClosed);
                            window.dispatch_action(Box::new(commands::OpenFile { path }), cx);
                        }
                        Err(error) => this.report(Err(error), cx),
                    },
                ))),
            )
    }

    fn editor(&self, colors: Colors, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let current = cx.global::<Settings>().editor_font().to_owned();
        let mut fonts: Vec<_> = cx.text_system().all_font_names();
        fonts.retain(|name| {
            const HINTS: [&str; 8] = [
                "Mono", "Code", "Courier", "Consol", "Menlo", "Monaco", "Fixed", "Terminal",
            ];
            *name == current || HINTS.iter().any(|hint| name.contains(hint))
        });
        fonts.sort();
        fonts.dedup();
        let fonts = fonts.into_iter().enumerate().map(|(index, name)| {
            let selected = name == current;
            let chosen = name.clone();
            div()
                .id(("font", index))
                .px_2()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .font_family(name.clone())
                .when(selected, |row| row.bg(colors.selection))
                .hover(move |row| row.bg(colors.hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let chosen = chosen.clone();
                    this.change(cx, |preferences| preferences.editor_font = Some(chosen))
                }))
                .child(name)
        });
        let fonts: Vec<_> = fonts.collect();
        div()
            .id("editor-options")
            .size_full()
            .overflow_y_scroll()
            .child(self.options(Section::Editor, colors, cx))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .child("Font")
                    .child(div().mt_1().children(fonts)),
            )
    }

    fn plugins(&self, colors: Colors, cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(candidate) = &self.candidate {
            return self.consent(candidate, colors, cx);
        }
        let settings = cx.global::<Settings>();
        let mut rows = Vec::new();
        for (index, (id, name)) in settings.plugins.clone().into_iter().enumerate() {
            let enabled = !cx
                .global::<Settings>()
                .preferences()
                .disabled_plugins
                .contains(&id);
            rows.push(option_row(name, "Vale dal prossimo avvio", colors).child(
                toggle(("plugin", index), enabled, colors).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.change(cx, |preferences| {
                            if enabled {
                                preferences.disabled_plugins.insert(id.clone());
                            } else {
                                preferences.disabled_plugins.remove(&id);
                            }
                        })
                    },
                )),
            ));
        }
        div()
            .id("plugins")
            .size_full()
            .overflow_y_scroll()
            .children(rows)
            .child(self.external_plugins(colors, cx))
            .into_any_element()
    }

    pub fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Preferences)) {
        self.message = None;
        if let Err(error) = cx.global_mut::<Settings>().change(change) {
            self.message = Some((error.into(), true));
        }
        cx.refresh_windows();
        cx.notify();
    }

    fn section_button(
        &self,
        section: Section,
        title: &'static str,
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .id(title)
            .debug_selector(|| format!("section-{title}"))
            .px_3()
            .py_1()
            .rounded_sm()
            .cursor_pointer()
            .when(self.section == section, |button| {
                button.bg(colors.selection)
            })
            .hover(move |button| button.bg(colors.hover))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.section = section;
                this.recording = None;
                this.message = None;
                // Un controllo che non si vede più non riceverebbe i tasti.
                match section {
                    Section::Sdks => this.show_sdks(window, cx),
                    _ => window.focus(&this.focus, cx),
                }
                cx.notify();
            }))
            .child(title)
    }

    fn themes(&self, colors: Colors, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let settings = cx.global::<Settings>();
        let active = settings.theme().name.clone();
        let themes: Vec<_> = settings.themes().cloned().collect();
        let rows = themes.into_iter().enumerate().map(|(index, theme)| {
            let selected = theme.name == active;
            let swatches = [
                theme.colors.background,
                theme.colors.panel,
                theme.colors.text,
                theme.colors.accent,
            ];
            let name = theme.name.clone();
            div()
                .id(("theme", index))
                .flex()
                .items_center()
                .justify_between()
                .px_3()
                .py_2()
                .rounded_sm()
                .cursor_pointer()
                .when(selected, |row| row.bg(colors.selection))
                .hover(move |row| row.bg(colors.hover))
                .on_click(cx.listener(move |this, _, _, cx| this.select_theme(&name, cx)))
                .child(theme.name)
                .child(div().flex().gap_1().children(swatches.map(|swatch| {
                    div()
                        .size(px(16.))
                        .rounded_sm()
                        .border_1()
                        .border_color(colors.border)
                        .bg(swatch)
                })))
        });
        let rows: Vec<_> = rows.collect();
        div()
            .id("themes")
            .size_full()
            .overflow_y_scroll()
            .children(rows)
            .child(
                div().flex().mt_3().child(
                    button("load-theme", "Carica tema da file…", colors)
                        .on_click(cx.listener(|this, _, window, cx| this.load_theme(window, cx))),
                ),
            )
    }

    fn keybindings(&self, colors: Colors, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let settings = cx.global::<Settings>();
        let commands: Vec<_> = commands::all(cx)
            .iter()
            .map(|command| {
                let keys = commands::shortcut(command, cx);
                let changed = settings.keybinding(&command.id).is_some();
                (
                    command.id.clone(),
                    command.title.clone(),
                    command.group.clone(),
                    keys,
                    changed,
                )
            })
            .collect();
        let rows =
            commands.into_iter().enumerate().map(|(index, command)| {
                let (id, title, group, keys, changed) = command;
                let recording = self
                    .recording
                    .as_ref()
                    .is_some_and(|(current, _)| *current == id);
                let assigned = keys.is_some();
                let label = match keys {
                    _ if recording => "Premi i tasti…".into(),
                    Some(keys) => keys,
                    None => "Nessuna".into(),
                };
                let (record_id, unbind_id, reset_id) = (id.clone(), id.clone(), id);
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(
                        div()
                            .w(px(100.))
                            .truncate()
                            .text_color(colors.muted)
                            .child(group),
                    )
                    .child(
                        button(("record", index), label, colors)
                            .w(px(150.))
                            .when(recording, |button| button.border_color(colors.accent))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.record(record_id.clone(), cx)
                            })),
                    )
                    .child(div().w(px(86.)).when(assigned, |cell| {
                        cell.child(button(("unbind", index), "Rimuovi", colors).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.recording = None;
                                let result = commands::unbind(&unbind_id, cx);
                                this.report(result.map(|()| "Scorciatoia rimossa".into()), cx);
                            }),
                        ))
                    }))
                    .child(div().w(px(98.)).when(changed, |cell| {
                        cell.child(button(("reset", index), "Ripristina", colors).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.recording = None;
                                let result = commands::reset(&reset_id, cx);
                                this.report(result.map(|()| "Scorciatoia ripristinata".into()), cx);
                            }),
                        ))
                    }))
            });
        let rows: Vec<_> = rows.collect();
        div()
            .id("keybindings")
            .size_full()
            .overflow_y_scroll()
            .children(rows)
    }
}

fn option_row(title: impl Into<SharedString>, detail: &'static str, colors: Colors) -> gpui::Div {
    div().flex().items_center().gap_4().px_3().py_2().child(
        div()
            .flex_1()
            .min_w_0()
            .child(title.into())
            .when(!detail.is_empty(), |text| {
                text.child(div().text_color(colors.muted).child(detail))
            }),
    )
}

fn toggle(
    id: impl Into<gpui::ElementId>,
    value: bool,
    colors: Colors,
) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    let selector = id.to_string();
    checkbox(id, value, colors).debug_selector(|| selector)
}

/// Un valore con i pulsanti per diminuirlo e aumentarlo.
fn stepper<C: FnOnce(&mut Preferences) + 'static>(
    id: &'static str,
    value: String,
    step: f32,
    colors: Colors,
    change: impl Fn(f32) -> C + Copy + 'static,
    cx: &mut Context<SettingsView>,
) -> gpui::AnyElement {
    let part = |suffix: &str, label: &'static str, step: f32| {
        let selector = format!("{id}-{suffix}");
        button(
            gpui::ElementId::Name(selector.clone().into()),
            label,
            colors,
        )
        .debug_selector(|| selector)
        .px_0()
        .w(px(26.))
        .on_click(cx.listener(move |this, _, _, cx| this.change(cx, change(step))))
    };
    let (less, more) = (part("less", "−", -step), part("more", "+", step));
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(less)
        .child(div().w(px(56.)).flex().justify_center().child(value))
        .child(more)
        .into_any_element()
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        if let Some(page) = self.page {
            return self.page(page, colors, cx);
        }
        let sections = [
            (Section::General, "Generale"),
            (Section::Editor, "Editor"),
            (Section::Themes, "Temi"),
            (Section::Keybindings, "Scorciatoie"),
            (Section::Plugins, "Plugin"),
            (Section::Sdks, "SDK"),
        ]
        .map(|(section, title)| self.section_button(section, title, colors, cx));
        let content = match self.section {
            Section::General => self.general(colors, cx).into_any_element(),
            Section::Editor => self.editor(colors, cx).into_any_element(),
            Section::Plugins => self.plugins(colors, cx),
            Section::Themes => self.themes(colors, cx).into_any_element(),
            Section::Keybindings => self.keybindings(colors, cx).into_any_element(),
            Section::Sdks => div()
                .size_full()
                .children(self.sdks.clone())
                .into_any_element(),
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(SettingsClosed)),
            )
            .child(
                popup(colors)
                    .key_context("Settings")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key_down))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .w(px(900.))
                    .max_w(relative(0.94))
                    .h(px(600.))
                    .max_h(relative(0.9))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_between()
                            .px_4()
                            .py_2()
                            .border_b_1()
                            .border_color(colors.border)
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child("Impostazioni"),
                            )
                            .child(
                                icon_button(
                                    "close-settings",
                                    icons::CLOSE,
                                    colors.muted,
                                    24.,
                                    colors,
                                )
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsClosed))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_none()
                                    .gap_1()
                                    .w(px(180.))
                                    .p_2()
                                    .border_r_1()
                                    .border_color(colors.border)
                                    .children(sections),
                            )
                            .child(div().flex_1().min_w_0().min_h_0().p_2().child(content)),
                    )
                    .children(self.message_bar(colors)),
            )
            .into_any_element()
    }
}
