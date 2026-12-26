//! Installare, attivare e togliere i plugin esterni: la parte delle impostazioni che lo
//! chiede e quella della finestra che lo fa subito, senza riavviare.

use std::path::Path;

use developme_plugin_api::{Event, Manifest, Panel, external::Permission};
use gpui::{
    AnyElement, Context, EventEmitter, FontWeight, PathPromptOptions, PromptButton, PromptLevel,
    Window, div, prelude::*, px,
};

use crate::{
    commands,
    docks::Tool,
    external_plugins::{self, Candidate, ExternalPlugins, Listed},
    icons,
    panel_view::{PanelView, PanelViewEvent},
    settings::Settings,
    settings_view::SettingsView,
    theme::Colors,
    widgets::{button, checkbox, primary_button},
    workspace::Workspace,
};

/// Un plugin esterno è stato installato, tolto, attivato o disattivato.
pub struct ExternalChanged(String);

impl EventEmitter<ExternalChanged> for SettingsView {}

impl Workspace {
    /// Il pannello di un plugin, da aggiungere a quelli della finestra.
    pub fn plugin_tool(
        manifest: &Manifest,
        panel: &Panel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Tool {
        let view = cx.new(PanelView::new);
        let (plugin, id) = (manifest.id.clone(), panel.id.clone());
        let subscription = cx.subscribe_in(&view, window, {
            move |this: &mut Self, _, event: &PanelViewEvent, window, cx| match event {
                PanelViewEvent::Plugin(event) => {
                    this.panel_event(&plugin, &id, event.clone(), window, cx)
                }
                PanelViewEvent::Leave => this.close_overlays(window, cx),
                PanelViewEvent::Menu(path, position) => {
                    this.tree_menu(path, path.is_dir(), *position, cx)
                }
            }
        });
        Tool {
            id: format!("{}.{}", manifest.id, panel.id),
            title: panel.title.clone(),
            icon: match panel.icon.as_str() {
                "" => icons::PLUGIN.into(),
                icon => icon.into(),
            },
            side: panel.side,
            panel: Some((view, subscription)),
        }
    }

    /// Toglie dalla finestra un plugin esterno e, se è installato e attivo, lo ricarica.
    pub fn external_changed(
        &mut self,
        changed: &ExternalChanged,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = &changed.0;
        self.plugins.unregister(id);
        // Chiudendo le conversazioni si fermano anche i loro programmi.
        self.conversations.retain(|(plugin, _), _| plugin != id);
        self.plugin_status.remove(id);
        self.file_marks.remove(id);
        self.update_marks(cx);
        let prefix = format!("{id}.");
        self.tools.retain(|tool| !tool.id.starts_with(&prefix));

        let started = external_plugins::activate(id, &mut self.plugins, cx);
        if started {
            let panels = self.plugins.panels();
            let tools: Vec<_> = panels
                .filter(|(manifest, _)| manifest.id == *id)
                .map(|(manifest, panel)| Self::plugin_tool(manifest, panel, window, cx))
                .collect();
            self.tools.extend(tools);
        }
        self.arrange_tools();
        commands::init(&self.plugins, cx);
        if started {
            self.welcome(id, window, cx);
        }
        cx.refresh_windows();
        cx.notify();
    }

    /// Gli eventi che il plugin avrebbe ricevuto all'avvio.
    fn welcome(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editor().clone();
        for event in [Event::ProjectChanged, Event::DocumentOpened] {
            let snapshot = self.snapshot(&editor, cx);
            let wanted = match event {
                Event::ProjectChanged => snapshot.project.is_some(),
                _ => snapshot.path.is_some(),
            };
            if wanted {
                let response = self.plugins.emit_to(id, event, &snapshot);
                self.apply(id, response, &editor, window, cx);
            }
        }
        let prefix = format!("{id}.");
        for tool in &self.tools {
            if let Some((panel, _)) = &tool.panel
                && tool.id.starts_with(&prefix)
                && self.is_tool_open(&tool.id)
            {
                panel.update(cx, |panel, cx| panel.announce(cx));
            }
        }
    }
}

impl SettingsView {
    pub fn choose_plugin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = paths.await;
            this.update(cx, |this, cx| match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.first() {
                        this.review_plugin(path, cx);
                    }
                }
                Ok(Err(error)) => this.report(Err(format!("{error:#}")), cx),
                Ok(Ok(None)) | Err(_) => {}
            })
            .ok();
        })
        .detach();
    }

    /// Esamina un file e mostra all'utente cosa chiede.
    fn review_plugin(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.message = None;
        self.candidate = None;
        match cx.global::<ExternalPlugins>().inspect(path) {
            Ok(candidate) => self.candidate = Some(candidate),
            Err(error) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.report(Err(format!("{name} non si può installare: {error}")), cx);
            }
        }
        cx.notify();
    }

    fn install_plugin(&mut self, cx: &mut Context<Self>) {
        let Some(candidate) = self.candidate.take() else {
            return;
        };
        let (id, name) = (
            candidate.manifest.id.clone(),
            candidate.manifest.name.clone(),
        );
        let updated = candidate.installed.is_some();
        let result = cx.global_mut::<ExternalPlugins>().install(candidate);
        // Chi installa qualcosa vuole usarlo. Un aggiornamento lascia invece com'era.
        let result = result.and_then(|()| match updated {
            true => Ok(format!("Plugin aggiornato: {name}")),
            false => cx
                .global_mut::<Settings>()
                .change(|preferences| {
                    preferences.disabled_plugins.remove(&id);
                })
                .map(|()| format!("Plugin installato: {name}")),
        });
        self.report(result, cx);
        cx.emit(ExternalChanged(id));
    }

    fn toggle_plugin(&mut self, id: &str, running: bool, cx: &mut Context<Self>) {
        self.change(cx, |preferences| {
            if running {
                preferences.disabled_plugins.insert(id.to_owned());
            } else {
                preferences.disabled_plugins.remove(id);
            }
        });
        cx.emit(ExternalChanged(id.to_owned()));
    }

    fn remove_plugin(
        &mut self,
        id: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Rimuovere il plugin «{name}»?"),
            Some("Si cancellano il suo file e ciò che aveva memorizzato."),
            &[
                PromptButton::Ok("Rimuovi".into()),
                PromptButton::Cancel("Annulla".into()),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(0) = answer.await {
                this.update(cx, |this, cx| {
                    let result = cx.global_mut::<ExternalPlugins>().remove(&id);
                    // Un altro plugin con lo stesso identificatore non deve ereditare nulla.
                    let forgotten = cx.global_mut::<Settings>().change(|preferences| {
                        preferences.plugin_settings.remove(&id);
                        preferences.disabled_plugins.remove(&id);
                    });
                    let result = result.and(forgotten);
                    this.report(result.map(|()| format!("Plugin rimosso: {name}")), cx);
                    cx.emit(ExternalChanged(id));
                })
                .ok();
            }
        })
        .detach();
    }

    /// I plugin esterni e il pulsante per installarne altri.
    pub fn external_plugins(&self, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let Some(external) = cx.try_global::<ExternalPlugins>() else {
            return div().into_any_element();
        };
        let (listed, unknown) = (external.list(), external.unknown());
        let mut rows = Vec::new();
        for plugin in listed {
            rows.push(self.external_row(plugin, colors, cx));
        }
        for (index, path) in unknown.into_iter().enumerate() {
            let name = path.file_name().unwrap_or_default();
            let name = name.to_string_lossy().into_owned();
            let review = review_button(("unknown", index), colors)
                .debug_selector(move || format!("unknown-{index}"))
                .on_click(cx.listener(move |this, _, _, cx| this.review_plugin(&path, cx)));
            let row = row(
                name,
                "È nella cartella dei plugin, ma non lo hai mai accettato: non è attivo".into(),
                colors,
            );
            rows.push(row.child(review).into_any_element());
        }
        div()
            .child(heading("Installati da file", colors))
            .children(rows)
            .child(
                div().flex().px_3().py_2().child(
                    button("install-plugin", "Installa da file…", colors)
                        .debug_selector(|| "install-plugin".into())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.choose_plugin(window, cx)),
                        ),
                ),
            )
            .into_any_element()
    }

    fn external_row(&self, plugin: Listed, colors: Colors, cx: &mut Context<Self>) -> AnyElement {
        let Listed {
            id,
            accepted,
            running,
            problem,
            changed,
        } = plugin;
        let permissions: Vec<_> = accepted.permissions.iter().map(|p| p.title()).collect();
        let detail = match (problem, permissions.is_empty()) {
            (Some(problem), _) => format!("Non attivo, {problem}"),
            (None, true) => "Nessun permesso".into(),
            (None, false) => format!("Permessi: {}", permissions.join(", ").to_lowercase()),
        };
        let title = format!("{} {} (esterno)", accepted.name, accepted.version);
        let selector = |action: &str| format!("{action}-{id}");
        let (toggle, remove, review) = (selector("toggle"), selector("remove"), selector("review"));
        let element = |selector: &String| gpui::ElementId::Name(selector.clone().into());
        let mut row = row(title, detail, colors);
        if changed {
            let path = cx.global::<ExternalPlugins>().file(&id);
            row = row.child(
                review_button(element(&review), colors)
                    .debug_selector(|| review)
                    .on_click(cx.listener(move |this, _, _, cx| this.review_plugin(&path, cx))),
            );
        }
        let (removed, name) = (id.clone(), accepted.name);
        row.child(
            button(element(&remove), "Rimuovi", colors)
                .debug_selector(|| remove)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.remove_plugin(removed.clone(), name.clone(), window, cx)
                })),
        )
        .child(
            checkbox(element(&toggle), running, colors)
                .debug_selector(|| toggle)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_plugin(&id, running, cx))),
        )
        .into_any_element()
    }

    /// Chiede il consenso, dicendo chiaramente cosa potrà fare il plugin.
    pub fn consent(
        &self,
        candidate: &Candidate,
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Candidate {
            manifest,
            permissions,
            installed,
            ..
        } = candidate;
        let title = match installed {
            None => format!("Installare «{}» {}?", manifest.name, manifest.version),
            Some(old) => format!(
                "Sostituire «{}» {} con la versione {}?",
                old.name, old.version, manifest.version
            ),
        };
        let renamed = installed.as_ref().filter(|old| old.name != manifest.name);
        let renamed = renamed.map(|_| {
            div()
                .px_3()
                .text_color(colors.error)
                .child(format!("Ora si chiama «{}».", manifest.name))
        });
        let known = |permission| {
            (installed.as_ref()).is_none_or(|old| old.permissions.contains(permission))
        };
        let rows = permissions.iter().map(|permission| {
            let title = match known(permission) {
                true => permission.title().to_owned(),
                false => format!("NUOVO: {}", permission.title()),
            };
            let serious = *permission == Permission::RunPrograms;
            div()
                .px_3()
                .py_1()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(serious, |title| title.text_color(colors.error))
                        .child(title),
                )
                .child(
                    div()
                        .text_color(colors.muted)
                        .child(permission.explanation()),
                )
        });
        let rows: Vec<_> = rows.collect();
        let intro = match rows.is_empty() {
            true => "Non chiede permessi.",
            false => "Chiede il permesso di:",
        };
        let accept = if installed.is_some() {
            "Accetta e aggiorna"
        } else {
            "Accetta e installa"
        };
        div()
            .id("consent")
            .debug_selector(|| "consent".into())
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .child(heading(title, colors))
            .children(renamed)
            .child(div().px_3().child(format!(
                "Identificatore: {}. È scritto da terzi e Fucina non lo ha controllato. {intro}",
                manifest.id
            )))
            .children(rows)
            .child(div().px_3().text_color(colors.muted).child(
                "In ogni caso riceve il testo del documento aperto e può mostrare messaggi e \
                 pannelli. Non può fare altro: Fucina rifiuta ciò che non è in questo elenco.",
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .child(
                        primary_button("accept-plugin", accept, colors)
                            .debug_selector(|| "accept-plugin".into())
                            .on_click(cx.listener(|this, _, _, cx| this.install_plugin(cx))),
                    )
                    .child(
                        button("refuse-plugin", "Annulla", colors)
                            .debug_selector(|| "refuse-plugin".into())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.candidate = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}

fn heading(text: impl Into<gpui::SharedString>, colors: Colors) -> gpui::Div {
    div()
        .px_3()
        .pt_3()
        .pb_1()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(colors.text)
        .child(text.into())
}

fn row(title: String, detail: String, colors: Colors) -> gpui::Div {
    div().flex().items_center().gap_2().px_3().py_2().child(
        div()
            .flex_1()
            .min_w(px(0.))
            .child(title)
            .child(div().text_color(colors.muted).child(detail)),
    )
}

fn review_button(id: impl Into<gpui::ElementId>, colors: Colors) -> gpui::Stateful<gpui::Div> {
    button(id, "Controlla…", colors)
}
