//! Menu del clic destro su editor, albero dei file, schede e icone dei pannelli.

use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use gpui::{
    Action, App, ClipboardItem, Context, Entity, MouseButton, Pixels, Point, PromptButton,
    PromptLevel, SharedString, Window, anchored, div, prelude::*, px,
};

use crate::{
    commands::{
        self, CopyText, EditorMenu, FileAction, FileCommand, FilePluginCommand, NewTerminal,
        OpenFile, RecoverDeleted, RunFile, ShowLocalHistory, TabAction, TabCommand,
    },
    detect,
    editor::Editor,
    theme,
    widgets::popup,
    workspace::{Workspace, same_file},
};

pub struct MenuItem {
    id: SharedString,
    title: SharedString,
    keys: Option<String>,
    enabled: bool,
    action: Box<dyn Action>,
}

impl MenuItem {
    pub fn new(id: &str, title: impl Into<SharedString>, action: impl Action) -> Option<Self> {
        Some(Self {
            id: id.to_owned().into(),
            title: title.into(),
            keys: None,
            enabled: true,
            action: Box::new(action),
        })
    }

    pub fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }

    pub fn command(command: &commands::Command, cx: &App) -> Option<Self> {
        Some(Self {
            id: command.id.clone().into(),
            title: command.title.clone().into(),
            keys: commands::shortcut(command, cx),
            enabled: true,
            action: command.action.boxed_clone(),
        })
    }

    /// Un comando del registro, spento se ora non avrebbe effetto.
    pub fn known(id: &str, enabled: bool, cx: &App) -> Option<Self> {
        let command = commands::all(cx).iter().find(|command| command.id == id)?;
        Self::command(command, cx).map(|item| Self { enabled, ..item })
    }
}

pub struct ContextMenu {
    position: Point<Pixels>,
    /// `None` è una linea di separazione.
    items: Vec<Option<MenuItem>>,
}

/// Il nome è un percorso relativo che resta dentro la cartella.
fn is_inside(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    !name.is_empty() && parts.all(|part| matches!(part, Component::Normal(_)))
}

fn create(path: &Path, directory: bool) -> io::Result<()> {
    if directory {
        if path.exists() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        return fs::create_dir_all(path);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::File::create_new(path).map(drop)
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    // `rename` sovrascrive in silenzio. Cambiare solo le maiuscole è lecito anche
    // dove il disco non le distingue.
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    let only_case = lower(from) == lower(to) && same_file(from, to);
    if to.symlink_metadata().is_ok() && !only_case {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

/// Un collegamento si elimina senza toccare ciò a cui porta.
fn delete(path: &Path) -> io::Result<()> {
    if path.symlink_metadata()?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn explain(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::AlreadyExists => "esiste già".into(),
        _ => error.to_string(),
    }
}

impl Workspace {
    pub fn show_context_menu(
        &mut self,
        position: Point<Pixels>,
        items: Vec<Option<MenuItem>>,
        cx: &mut Context<Self>,
    ) {
        self.open_menu = None;
        self.context_menu = Some(ContextMenu { position, items });
        cx.notify();
    }

    pub fn close_menus(&mut self, cx: &mut Context<Self>) -> bool {
        let context = self.context_menu.take().is_some();
        let closed = self.open_menu.take().is_some() || context;
        if closed {
            cx.notify();
        }
        closed
    }

    /// Le righe di un menu, a tendina o contestuale.
    pub fn menu_rows(
        items: Vec<Option<MenuItem>>,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let colors = theme::colors(cx);
        let row = |item: Option<MenuItem>| {
            let Some(item) = item else {
                return div()
                    .my_1()
                    .h(px(1.))
                    .bg(colors.outline())
                    .into_any_element();
            };
            let selector = format!("item-{}", item.id);
            let action = item.action;
            div()
                .id(item.id)
                .debug_selector(|| selector)
                .flex()
                .justify_between()
                .gap_8()
                .px_3()
                .py_1()
                .rounded(px(4.))
                .map(|row| match item.enabled {
                    false => row.text_color(colors.muted).opacity(0.6),
                    true => row
                        .cursor_pointer()
                        .hover(move |row| row.bg(colors.selection))
                        .on_click(cx.listener(move |this, _, window: &mut Window, cx| {
                            this.close_menus(cx);
                            window.dispatch_action(action.boxed_clone(), cx);
                        })),
                })
                .child(item.title)
                .child(
                    div()
                        .text_color(colors.muted)
                        .child(item.keys.unwrap_or_default()),
                )
                .into_any_element()
        };
        items.into_iter().map(row).collect()
    }

    pub fn context_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let menu = self.context_menu.as_ref()?;
        let colors = theme::colors(cx);
        let items = menu.items.iter().map(|item| {
            item.as_ref().map(|item| MenuItem {
                id: item.id.clone(),
                title: item.title.clone(),
                keys: item.keys.clone(),
                enabled: item.enabled,
                action: item.action.boxed_clone(),
            })
        });
        let rows = Self::menu_rows(items.collect(), cx);
        let close =
            |this: &mut Self, _: &gpui::MouseDownEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.close_menus(cx);
            };
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(close))
                .on_mouse_down(MouseButton::Right, cx.listener(close))
                .child(
                    // Vicino ai bordi si sposta per restare nella finestra.
                    anchored()
                        .position(menu.position)
                        .snap_to_window_with_margin(px(8.))
                        .child(
                            popup(colors)
                                .min_w(px(220.))
                                .p(px(6.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                                .children(rows),
                        ),
                ),
        )
    }

    // --- Contenuto dei menu ---

    pub fn editor_menu(&mut self, menu: &EditorMenu, cx: &mut Context<Self>) {
        let (writable, selected) = (!menu.read_only, menu.has_selection);
        let can_paste = writable
            && cx
                .read_from_clipboard()
                .is_some_and(|item| item.text().is_some());
        let mut items = Vec::new();
        if writable {
            items.push(MenuItem::known("edit.cut", selected, cx));
        }
        items.push(MenuItem::known("edit.copy", selected, cx));
        if writable {
            items.push(MenuItem::known("edit.paste", can_paste, cx));
        }
        items.push(None);
        items.push(MenuItem::known("edit.select-all", true, cx));
        if menu.is_file {
            for id in ["edit.duplicate", "edit.delete-line"] {
                items.push(MenuItem::known(id, true, cx));
            }
            items.push(MenuItem::known("edit.format", writable, cx));
            let path = self.editor().read(cx).document.path().map(Path::to_owned);
            if let Some(path) = path {
                items.push(None);
                items.extend(self.run_item(&path, cx));
                items.extend(self.path_items(&path, cx));
            }
        }
        self.show_context_menu(menu.position, items, cx);
    }

    pub fn tree_menu(
        &mut self,
        path: &Path,
        is_directory: bool,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let exists = path.exists();
        let is_root = self.project(cx).as_deref() == Some(path);
        let command = |action| FileCommand {
            action,
            path: path.to_owned(),
        };
        let mut items = Vec::new();
        if !is_directory && exists {
            let path = path.to_owned();
            items.push(MenuItem::new(
                "open",
                "Apri",
                OpenFile { path: path.clone() },
            ));
            items.extend(self.run_item(&path, cx));
            items.push(None);
        }
        if exists {
            items.extend([
                MenuItem::new("new-file", "Nuovo file…", command(FileAction::NewFile)),
                MenuItem::new(
                    "new-folder",
                    "Nuova cartella…",
                    command(FileAction::NewFolder),
                ),
                None,
            ]);
        }
        items.extend(self.path_items(path, cx));
        if !is_root && exists {
            items.extend([
                None,
                MenuItem::new("rename", "Rinomina…", command(FileAction::Rename)),
                MenuItem::new("delete", "Elimina…", command(FileAction::Delete)),
            ]);
        }
        self.show_context_menu(position, items, cx);
    }

    pub fn tab_menu(
        &mut self,
        editor: &Entity<Editor>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let command = |action| TabCommand {
            action,
            editor: editor.entity_id(),
        };
        let others = self.all_editors().len() > 1;
        let mut items = vec![
            MenuItem::new("close", "Chiudi", command(TabAction::Close)),
            MenuItem::new(
                "close-others",
                "Chiudi le altre",
                command(TabAction::CloseOthers),
            )
            .map(|item| MenuItem {
                enabled: others,
                ..item
            }),
            MenuItem::new("close-all", "Chiudi tutte", command(TabAction::CloseAll)),
        ];
        if let Some(path) = editor.read(cx).document.path().map(Path::to_owned) {
            items.push(None);
            items.extend(self.run_item(&path, cx));
            items.extend(self.path_items(&path, cx));
            if path.exists() {
                items.push(None);
                let rename = FileCommand {
                    action: FileAction::Rename,
                    path,
                };
                items.push(MenuItem::new("rename", "Rinomina file…", rename));
            }
        }
        self.show_context_menu(position, items, cx);
    }

    /// Presente solo se il file si può eseguire.
    fn run_item(&self, path: &Path, cx: &App) -> Option<Option<MenuItem>> {
        let project = self.project(cx).filter(|root| path.starts_with(root))?;
        let name = detect::file(&project, path)?.name;
        let path = path.to_owned();
        Some(MenuItem::new(
            "run",
            format!("Esegui «{name}»"),
            RunFile { path },
        ))
    }

    fn path_items(&self, path: &Path, cx: &App) -> Vec<Option<MenuItem>> {
        let copy = |path: &Path| CopyText {
            text: path.display().to_string(),
        };
        let mut items = vec![MenuItem::new("copy-path", "Copia percorso", copy(path))];
        let project = self.project(cx);
        if let Some(relative) =
            project.and_then(|root| Some(path.strip_prefix(root).ok()?.to_owned()))
            && !relative.as_os_str().is_empty()
        {
            let title = "Copia percorso relativo";
            items.push(MenuItem::new("copy-relative-path", title, copy(&relative)));
        }
        let reveal = FileCommand {
            action: FileAction::Reveal,
            path: path.to_owned(),
        };
        if path.exists() {
            items.push(MenuItem::new("reveal", "Mostra nel gestore file", reveal));
            let folder = if path.is_dir() {
                Some(path)
            } else {
                path.parent()
            };
            let terminal = NewTerminal {
                shell: None,
                directory: folder.map(Path::to_owned),
            };
            items.push(MenuItem::new("terminal", "Apri nel terminale", terminal));
        }
        items.push(None);
        items.push(match path.is_dir() {
            true => {
                let folder = Some(path.to_owned());
                let title = "Recupera file eliminati…";
                MenuItem::new("recover-deleted", title, RecoverDeleted { folder })
            }
            false => {
                let path = Some(path.to_owned());
                MenuItem::new(
                    "local-history",
                    "Cronologia locale…",
                    ShowLocalHistory { path },
                )
            }
        });
        for (manifest, command) in self.plugins.commands() {
            // Un plugin senza stato non ha nulla da fare in questo progetto.
            if command.for_files && self.plugin_status.contains_key(&manifest.id) {
                items.push(MenuItem::new(
                    &format!("{}.{}", manifest.id, command.id),
                    command.title.clone(),
                    FilePluginCommand {
                        plugin: manifest.id.clone(),
                        command: command.id.clone(),
                        path: path.to_owned(),
                    },
                ));
            }
        }
        items
    }

    // --- Azioni ---

    pub fn copy_text(&mut self, action: &CopyText, _: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(action.text.clone()));
    }

    pub fn run_file(&mut self, action: &RunFile, window: &mut Window, cx: &mut Context<Self>) {
        self.save_quietly(window, cx);
        let Some(project) = self.project(cx) else {
            return;
        };
        if let Some(file) = detect::file(&project, &action.path) {
            self.launch(&file, &project, window, cx);
        }
    }

    pub fn tab_command(
        &mut self,
        action: &TabCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut editors = self.all_editors();
        editors.retain(|editor| match action.action {
            TabAction::Close => editor.entity_id() == action.editor,
            TabAction::CloseOthers => editor.entity_id() != action.editor,
            TabAction::CloseAll => true,
        });
        self.close_tabs(editors, window, cx);
    }

    pub fn file_command(
        &mut self,
        command: &FileCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = command.path.clone();
        match command.action {
            FileAction::Reveal => cx.reveal_path(&path),
            FileAction::NewFile => self.ask_new(path, false, window, cx),
            FileAction::NewFolder => self.ask_new(path, true, window, cx),
            FileAction::Rename => self.ask_rename(path, window, cx),
            FileAction::Delete => self.ask_delete(path, window, cx),
        }
    }

    fn ask_new(
        &mut self,
        near: PathBuf,
        directory: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Su un file, si crea accanto.
        let folder = match near.is_dir() {
            true => near,
            false => near.parent().unwrap_or(&near).to_owned(),
        };
        let place = folder.file_name().unwrap_or_default().to_string_lossy();
        let title = match directory {
            true => format!("Nuova cartella in {place}"),
            false => format!("Nuovo file in {place}"),
        };
        self.ask(
            title,
            false,
            "",
            window,
            cx,
            move |this, name, window, cx| {
                let name = name.trim();
                if !is_inside(name) {
                    this.show(format!("Nome non valido: «{name}»"), true, cx);
                    return;
                }
                let path = folder.join(name);
                if let Err(error) = create(&path, directory) {
                    this.show(
                        format!("Impossibile creare {name}: {}", explain(&error)),
                        true,
                        cx,
                    );
                    return;
                }
                if let Some((tree, _)) = &this.tree {
                    tree.update(cx, |tree, cx| tree.reveal(&path, cx));
                }
                this.refresh_all(window, cx);
                if !directory {
                    this.open_path(&path, false, window, cx);
                }
            },
        );
    }

    fn ask_rename(&mut self, from: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let old = from
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let title = format!("Nuovo nome per {old}");
        self.ask(
            title,
            false,
            &old.clone(),
            window,
            cx,
            move |this, name, window, cx| {
                let name = name.trim();
                if name == old {
                    return;
                }
                if !is_inside(name) || Path::new(name).components().count() != 1 {
                    this.show(format!("Nome non valido: «{name}»"), true, cx);
                    return;
                }
                let to = from.with_file_name(name);
                if let Err(error) = rename(&from, &to) {
                    this.show(
                        format!("Impossibile rinominare {old}: {}", explain(&error)),
                        true,
                        cx,
                    );
                    return;
                }
                if let Err(error) = this.history.renamed(&from, &to) {
                    this.show(format!("Cronologia locale: {error}"), true, cx);
                }
                // Le schede aperte seguono il file: altrimenti ricreerebbero quello vecchio.
                for editor in this.all_editors() {
                    editor.update(cx, |editor, cx| {
                        let path = editor.document.path();
                        let Some(rest) = path.and_then(|path| path.strip_prefix(&from).ok()) else {
                            return;
                        };
                        let path = match rest.as_os_str().is_empty() {
                            true => to.clone(),
                            false => to.join(rest),
                        };
                        editor.document.moved_to(&path);
                        cx.notify();
                    });
                }
                (this.breakpoints).update(cx, |found, cx| found.renamed(&from, &to, cx));
                this.save_breakpoints(cx);
                if let Some((tree, _)) = &this.tree {
                    tree.update(cx, |tree, _| tree.renamed(&from, &to));
                }
                this.document_changed(window, cx);
                this.refresh_all(window, cx);
            },
        );
    }

    fn ask_delete(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompting {
            return;
        }
        self.prompting = true;
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let is_directory = path.symlink_metadata().is_ok_and(|found| found.is_dir());
        let detail = match is_directory {
            true => {
                "Verrà eliminata con tutto il suo contenuto, senza passare dal cestino. I file di testo restano nella cronologia locale, se attiva."
            }
            false => {
                "Verrà eliminato senza passare dal cestino. I file di testo restano nella cronologia locale, se attiva."
            }
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Eliminare «{name}»?"),
            Some(&format!("{detail}\n{}", path.display())),
            &[
                PromptButton::new("Elimina"),
                PromptButton::Cancel("Annulla".into()),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                if !matches!(answer, Ok(0)) {
                    return;
                }
                this.record_files(std::slice::from_ref(&path), "Prima dell'eliminazione", cx);
                if let Err(error) = delete(&path) {
                    this.show(format!("Impossibile eliminare {name}: {error}"), true, cx);
                }
                // Anche dopo un errore, una parte può essere sparita.
                let mut gone = this.all_editors();
                gone.retain(|editor| {
                    let open = editor.read(cx).document.path();
                    open.is_some_and(|open| open.starts_with(&path) && !open.exists())
                });
                this.remove_tabs(&gone, window, cx);
                (this.breakpoints).update(cx, |found, cx| found.deleted(&path, cx));
                this.save_breakpoints(cx);
                this.refresh_all(window, cx);
            })
            .ok();
        })
        .detach();
    }
}
