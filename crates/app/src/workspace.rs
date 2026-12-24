//! Contenuto della finestra: file, plugin, palette e barra di stato.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use developme_core::{Document, TextEdit};
use developme_plugin_api::{Action as PluginAction, DocumentSnapshot, Event, PluginHost};
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, PathPromptOptions, PromptButton, PromptLevel,
    SharedString, Subscription, Task, Window, div, prelude::*, px,
};

use crate::{
    commands::*,
    editor::Editor,
    frame,
    palette::{Palette, PaletteCommand, PaletteEvent, PaletteItem},
    theme,
};

struct Message {
    text: SharedString,
    is_error: bool,
    /// Fa sparire il messaggio. Gli errori restano fino al messaggio successivo.
    _expiry: Option<Task<()>>,
}

pub struct Workspace {
    pub editor: Entity<Editor>,
    pub palette: Option<(Entity<Palette>, Subscription)>,
    plugins: PluginHost,
    message: Option<Message>,
    /// Una finestra di dialogo è aperta: non aprirne altre.
    prompting: bool,
    title: String,
    _editor_changed: Subscription,
}

impl Workspace {
    pub fn new(
        path: Option<PathBuf>,
        plugins: PluginHost,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| Editor::new(Document::default(), cx));
        window.focus(&editor.focus_handle(cx), cx);
        let editor_changed = cx.observe_in(&editor, window, |this, _, window, cx| {
            this.update_title(window, cx);
            cx.notify();
        });

        let workspace = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            workspace
                .update(cx, |this, cx| {
                    if !this.is_modified(cx) {
                        return true;
                    }
                    this.with_changes_handled(window, cx, |_, window, _| window.remove_window());
                    false
                })
                .unwrap_or(true)
        });

        let mut this = Self {
            editor,
            palette: None,
            plugins,
            message: None,
            prompting: false,
            title: String::new(),
            _editor_changed: editor_changed,
        };
        if let Some(path) = path {
            this.load(&path, window, cx);
        }
        this.update_title(window, cx);
        this
    }

    fn is_modified(&self, cx: &App) -> bool {
        self.editor.read(cx).document.is_modified()
    }

    fn update_title(&mut self, window: &mut Window, cx: &App) {
        let document = &self.editor.read(cx).document;
        let name = document
            .path()
            .and_then(Path::file_name)
            .map_or("Senza titolo".into(), |name| name.to_string_lossy());
        let marker = if document.is_modified() { "• " } else { "" };
        let title = format!("{marker}{name} — DevelopMe");
        if title != self.title {
            window.set_window_title(&title);
            window.set_window_edited(document.is_modified());
            self.title = title;
        }
    }

    fn show(&mut self, text: impl Into<SharedString>, is_error: bool, cx: &mut Context<Self>) {
        let expiry = (!is_error).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                this.update(cx, |this, cx| {
                    this.message = None;
                    cx.notify();
                })
                .ok();
            })
        });
        self.message = Some(Message {
            text: text.into(),
            is_error,
            _expiry: expiry,
        });
        cx.notify();
    }

    // --- File ---

    fn load(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let document = match Document::open(path) {
            Ok(document) => document,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Document::new_at(path),
            Err(error) => {
                self.show(
                    format!("Impossibile aprire {}: {error}", path.display()),
                    true,
                    cx,
                );
                return;
            }
        };
        self.message = None;
        self.editor
            .update(cx, |editor, cx| editor.set_document(document, window, cx));
        self.emit(Event::DocumentOpened, window, cx);
    }

    fn new_file(&mut self, _: &New, window: &mut Window, cx: &mut Context<Self>) {
        self.with_changes_handled(window, cx, |this, window, cx| {
            this.editor.update(cx, |editor, cx| {
                editor.set_document(Document::default(), window, cx)
            });
        });
    }

    fn open(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        self.with_changes_handled(window, cx, |this, window, cx| {
            let paths = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            });
            this.prompting = true;
            cx.spawn_in(window, async move |this, cx| {
                let result = paths.await;
                this.update_in(cx, |this, window, cx| {
                    this.prompting = false;
                    match result {
                        Ok(Ok(Some(paths))) => {
                            if let Some(path) = paths.first() {
                                this.load(path, window, cx);
                            }
                        }
                        Ok(Err(error)) => this.show(format!("{error:#}"), true, cx),
                        Ok(Ok(None)) | Err(_) => {}
                    }
                })
                .ok();
            })
            .detach();
        });
    }

    /// Restituisce `true` se il documento è stato scritto.
    fn save(&mut self, ask_path: bool, window: &mut Window, cx: &mut Context<Self>) -> Task<bool> {
        let current = self.editor.read(cx).document.path().map(Path::to_owned);
        if let Some(path) = current.as_ref().filter(|_| !ask_path) {
            return Task::ready(self.write(path, window, cx));
        }
        if self.prompting {
            return Task::ready(false);
        }
        self.prompting = true;
        let directory = current
            .as_ref()
            .and_then(|path| path.parent())
            .filter(|path| !path.as_os_str().is_empty())
            .map(Path::to_owned)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let name = current
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy());
        let path = cx.prompt_for_new_path(&directory, name.as_deref());
        cx.spawn_in(window, async move |this, cx| {
            let result = path.await;
            this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                match result {
                    Ok(Ok(Some(path))) => this.write(&path, window, cx),
                    Ok(Err(error)) => {
                        this.show(format!("{error:#}"), true, cx);
                        false
                    }
                    Ok(Ok(None)) | Err(_) => false,
                }
            })
            .unwrap_or(false)
        })
    }

    fn write(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.emit(Event::DocumentWillSave, window, cx);
        let result = self.editor.update(cx, |editor, cx| {
            cx.notify();
            editor.document.save_to(path)
        });
        match result {
            Ok(()) => {
                self.show("Salvato", false, cx);
                self.emit(Event::DocumentSaved, window, cx);
                true
            }
            Err(error) => {
                self.show(
                    format!("Impossibile salvare {}: {error}", path.display()),
                    true,
                    cx,
                );
                false
            }
        }
    }

    /// Esegue `then` subito, oppure dopo che l'utente ha deciso cosa fare delle
    /// modifiche non salvate. Se annulla, o il salvataggio fallisce, non lo esegue.
    fn with_changes_handled(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.prompting {
            return;
        }
        if !self.is_modified(cx) {
            then(self, window, cx);
            return;
        }
        self.prompting = true;
        let answer = window.prompt(
            PromptLevel::Warning,
            "Salvare le modifiche?",
            Some("Se non le salvi andranno perse."),
            &[
                PromptButton::Ok("Salva".into()),
                PromptButton::new("Non salvare"),
                PromptButton::Cancel("Annulla".into()),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let saving = this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                match answer {
                    Ok(0) => this.save(false, window, cx),
                    Ok(1) => Task::ready(true),
                    _ => Task::ready(false),
                }
            });
            if let Ok(saving) = saving
                && saving.await
            {
                this.update_in(cx, |this, window, cx| then(this, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    // --- Plugin ---

    fn snapshot(&self, cx: &App) -> DocumentSnapshot {
        let document = &self.editor.read(cx).document;
        DocumentSnapshot {
            path: document.path().map(Path::to_owned),
            text: document.text(),
            selection: document.selection().range(),
        }
    }

    fn emit(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        if self.plugins.is_empty() {
            return;
        }
        let snapshot = self.snapshot(cx);
        // Fuori da `self` durante la chiamata, perché le risposte modificano `self`.
        let mut plugins = std::mem::take(&mut self.plugins);
        plugins.emit(event, snapshot, |manifest, response| {
            self.apply(&manifest.name, response, window, cx);
            self.snapshot(cx)
        });
        self.plugins = plugins;
    }

    fn run_plugin_command(
        &mut self,
        plugin: &str,
        command: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let snapshot = self.snapshot(cx);
        let response = self.plugins.run_command(plugin, command, &snapshot);
        self.apply(plugin, response, window, cx);
    }

    fn apply(
        &mut self,
        plugin: &str,
        response: Result<Vec<PluginAction>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let actions = match response {
            Ok(actions) => actions,
            Err(error) => {
                self.show(error, true, cx);
                return;
            }
        };
        let mut edits = Vec::new();
        for action in actions {
            match action {
                PluginAction::Edit { range, text } => edits.push(TextEdit { range, text }),
                PluginAction::ShowMessage(text) => self.show(text, false, cx),
            }
        }
        if edits.is_empty() {
            return;
        }
        let result = self.editor.update(cx, |editor, cx| {
            let result = editor.document.apply_edits(edits);
            editor.changed(window, cx);
            result
        });
        if let Err(error) = result {
            self.show(format!("{plugin}: {error}"), true, cx);
        }
    }

    // --- Palette ---

    fn toggle_palette(&mut self, _: &CommandPalette, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
            return;
        }
        let builtin = |title: &'static str, action: Box<dyn gpui::Action>| PaletteItem {
            title: title.into(),
            source: "Editor".into(),
            command: PaletteCommand::Action(action),
        };
        let mut items = vec![
            builtin("Nuovo file", Box::new(New)),
            builtin("Apri file…", Box::new(Open)),
            builtin("Salva", Box::new(Save)),
            builtin("Salva con nome…", Box::new(SaveAs)),
            builtin("Esci", Box::new(Quit)),
        ];
        items.extend(
            self.plugins
                .commands()
                .map(|(manifest, command)| PaletteItem {
                    title: command.title.clone().into(),
                    source: manifest.name.clone().into(),
                    command: PaletteCommand::Plugin {
                        plugin: manifest.id.clone(),
                        command: command.id.clone(),
                    },
                }),
        );

        let palette = cx.new(|cx| Palette::new(items, cx));
        window.focus(&palette.focus_handle(cx), cx);
        let subscription = cx.subscribe_in(
            &palette,
            window,
            |this, _, event: &PaletteEvent, window, cx| {
                this.close_palette(window, cx);
                match event {
                    PaletteEvent::Dismissed => {}
                    PaletteEvent::Confirmed(PaletteCommand::Action(action)) => {
                        window.dispatch_action(action.boxed_clone(), cx);
                    }
                    PaletteEvent::Confirmed(PaletteCommand::Plugin { plugin, command }) => {
                        this.run_plugin_command(plugin, command, window, cx);
                    }
                }
            },
        );
        self.palette = Some((palette, subscription));
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        window.focus(&self.editor.focus_handle(cx), cx);
        cx.notify();
    }

    fn status_bar(&self, cx: &App) -> impl IntoElement {
        let document = &self.editor.read(cx).document;
        let (line, column) = document.cursor_position();
        let path = document
            .path()
            .map_or("Senza titolo".into(), |path| path.display().to_string());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_4()
            .h(px(26.))
            .px_3()
            .bg(theme::panel())
            .border_t_1()
            .border_color(theme::border())
            .text_size(px(12.))
            .text_color(theme::muted())
            .child(match &self.message {
                Some(message) => div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if message.is_error {
                        theme::error()
                    } else {
                        theme::text()
                    })
                    .child(message.text.clone()),
                None => div().flex_1().min_w_0().truncate().child(path),
            })
            .child(
                div()
                    .flex_none()
                    .child(format!("Riga {line}, colonna {column}")),
            )
            .child(div().flex_none().child("UTF-8"))
            .child(div().flex_none().child(document.line_ending().label()))
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let framed = frame::needs_frame(window);
        let workspace = cx.weak_entity();
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::background())
            .text_color(theme::text())
            .text_size(px(13.))
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(|this, _: &Save, window, cx| {
                this.save(false, window, cx).detach();
            }))
            .on_action(cx.listener(|this, _: &SaveAs, window, cx| {
                this.save(true, window, cx).detach();
            }))
            .on_action(cx.listener(Self::toggle_palette))
            .on_action(cx.listener(|this, _: &Quit, window, cx| {
                this.with_changes_handled(window, cx, |_, _, cx| cx.quit());
            }))
            .when(framed, |root| {
                root.child(frame::title_bar(
                    self.title.clone().into(),
                    window,
                    move |window, cx| {
                        workspace
                            .update(cx, |this, cx| {
                                this.with_changes_handled(window, cx, |_, window, _| {
                                    window.remove_window()
                                })
                            })
                            .ok();
                    },
                ))
            })
            .child(div().flex_1().min_h_0().child(self.editor.clone()))
            .child(self.status_bar(cx))
            .children(self.palette.as_ref().map(|(palette, _)| palette.clone()))
            .when(framed, |root| root.children(frame::resize_handles(window)))
    }
}
