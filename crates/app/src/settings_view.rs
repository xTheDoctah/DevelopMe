//! Finestra delle impostazioni: temi e scorciatoie.

use std::{fs, path::Path};

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Keystroke, MouseButton,
    PathPromptOptions, PromptButton, PromptLevel, SharedString, Subscription, Window, div,
    prelude::*, px, relative,
};

use crate::{
    commands,
    settings::{ImportTarget, Settings},
    theme::{self, Colors, Theme},
};

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Themes,
    Keybindings,
}

pub struct SettingsClosed;

pub struct SettingsView {
    focus: FocusHandle,
    section: Section,
    /// Comando in attesa dei nuovi tasti. Finché la sottoscrizione vive, i tasti
    /// arrivano qui invece di eseguire comandi.
    recording: Option<(String, Subscription)>,
    /// Esito dell'ultima operazione; `true` se è un errore.
    message: Option<(SharedString, bool)>,
}

impl EventEmitter<SettingsClosed> for SettingsView {}

impl SettingsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let problems = &cx.global::<Settings>().problems;
        let message = (!problems.is_empty()).then(|| (problems.join(" · ").into(), true));
        Self {
            focus: cx.focus_handle(),
            section: Section::Themes,
            recording: None,
            message,
        }
    }

    fn report(&mut self, result: Result<String, String>, cx: &mut Context<Self>) {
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
            .on_click(cx.listener(move |this, _, _, cx| {
                this.section = section;
                this.recording = None;
                this.message = None;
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
                    .child(div().w(px(74.)).when(assigned, |cell| {
                        cell.child(button(("unbind", index), "Rimuovi", colors).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.recording = None;
                                let result = commands::unbind(&unbind_id, cx);
                                this.report(result.map(|()| "Scorciatoia rimossa".into()), cx);
                            }),
                        ))
                    }))
                    .child(div().w(px(84.)).when(changed, |cell| {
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

fn button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    colors: Colors,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .justify_center()
        .px_2()
        .py_0p5()
        .rounded_sm()
        .border_1()
        .border_color(colors.border)
        .cursor_pointer()
        .hover(move |button| button.bg(colors.hover))
        .child(label.into())
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let content = match self.section {
            Section::Themes => self.themes(colors, cx).into_any_element(),
            Section::Keybindings => self.keybindings(colors, cx).into_any_element(),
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
                div()
                    .key_context("Settings")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::key_down))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .w(px(820.))
                    .max_w(relative(0.94))
                    .h(px(540.))
                    .max_h(relative(0.9))
                    .rounded_md()
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.panel)
                    .shadow_lg()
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
                            .child("Impostazioni")
                            .child(
                                button("close-settings", "Chiudi", colors)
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
                                    .w(px(140.))
                                    .p_2()
                                    .border_r_1()
                                    .border_color(colors.border)
                                    .child(self.section_button(Section::Themes, "Temi", colors, cx))
                                    .child(self.section_button(
                                        Section::Keybindings,
                                        "Scorciatoie",
                                        colors,
                                        cx,
                                    )),
                            )
                            .child(div().flex_1().min_w_0().min_h_0().p_2().child(content)),
                    )
                    .children(self.message.clone().map(|(text, is_error)| {
                        div()
                            .flex_none()
                            .px_4()
                            .py_2()
                            .border_t_1()
                            .border_color(colors.border)
                            .text_color(if is_error { colors.error } else { colors.muted })
                            .child(text)
                    })),
            )
    }
}
