//! Creare, aprire e riconoscere i progetti.

use std::path::Path;

use gpui::{Context, Focusable, Pixels, Point, Window, prelude::*};

use crate::{
    commands::{DetectProject, NewProject},
    context_menu::MenuItem,
    detect,
    docks::PROJECT,
    new_project::{NewProject as NewProjectView, NewProjectEvent, Tools},
    project::{self, ProjectFile},
    workspace::Workspace,
};

impl Workspace {
    pub fn new_project(&mut self, _: &NewProject, window: &mut Window, cx: &mut Context<Self>) {
        // Riaprirla fermerebbe la creazione in corso.
        if (self.new_project.as_ref()).is_some_and(|(view, _)| view.read(cx).is_creating()) {
            return;
        }
        let near = self.neighbour_project(cx);
        let tools = Tools::new(self.sdks.clone(), self.formatters.clone(), cx);
        self.close_overlays(window, cx);
        let view = cx.new(|cx| NewProjectView::new(near.as_deref(), tools, window, cx));
        window.focus(&view.focus_handle(cx), cx);
        let subscription = cx.subscribe_in(
            &view,
            window,
            |this, _, event: &NewProjectEvent, window, cx| {
                this.new_project = None;
                this.close_overlays(window, cx);
                let NewProjectEvent::Created {
                    root,
                    main,
                    warning,
                    install,
                } = event
                else {
                    return;
                };
                this.open_project(root, window, cx);
                if let Some(main) = main {
                    this.open_path(main, false, window, cx);
                }
                match warning {
                    Some(warning) => this.show(warning.clone(), true, cx),
                    None => this.show("Progetto creato", false, cx),
                }
                if *install {
                    this.install_dependencies(root, window, cx);
                }
            },
        );
        self.new_project = Some((view, subscription));
        cx.notify();
    }

    /// Avvia nel pannello Esecuzione il comando che installa le dipendenze di un progetto nuovo.
    fn install_dependencies(&mut self, root: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let modules = ProjectFile::load(root).unwrap_or_default().modules;
        if let Some(install) = detect::install(root, &modules) {
            self.launch(&install, root, window, cx);
        }
    }

    /// Apre una cartella come progetto. Se non ha il file `.devme`, riconosce gli
    /// strumenti e lo crea.
    pub fn open_project(&mut self, root: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_run = None;
        self.show_folder(root, window, cx);
        self.open_tool(PROJECT, window, cx);
        // Se la cartella non si è aperta, resta il progetto di prima.
        let opened = self.project(cx).filter(|opened| opened.as_path() == root);
        if let Some(root) = opened
            && !project::exists(&root)
        {
            self.write_modules(&root, cx);
        }
        self.document_changed(window, cx);
    }

    pub fn detect_project(&mut self, _: &DetectProject, _: &mut Window, cx: &mut Context<Self>) {
        match self.project(cx) {
            Some(root) => self.write_modules(&root, cx),
            None => self.show("Nessun progetto aperto", true, cx),
        }
    }

    fn write_modules(&mut self, root: &Path, cx: &mut Context<Self>) {
        let written = ProjectFile::load(root).and_then(|mut file| {
            file.detect(root);
            file.save(root).map(|()| detect::describe(&file.modules))
        });
        self.reload_configurations(cx);
        self.refresh_tree(cx);
        match written {
            Ok(found) if found.is_empty() => {
                self.show("Nessuno strumento riconosciuto nel progetto", false, cx)
            }
            Ok(found) => self.show(format!("Progetto riconosciuto: {found}"), false, cx),
            Err(error) => self.show(error, true, cx),
        }
    }

    pub fn project_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let open = self.tree.is_some();
        let items = vec![
            MenuItem::known("file.new-project", true, cx),
            MenuItem::known("file.open-folder", true, cx),
            MenuItem::known("file.clone", true, cx),
            None,
            MenuItem::known("file.detect-project", open, cx),
            MenuItem::known("file.close-folder", open, cx),
        ];
        self.show_context_menu(position, items, cx);
    }
}
