//! Cronologia locale, confronti e conflitti: ciò che lega le viste ai file.

use std::path::{Path, PathBuf};

use gpui::{Context, Entity, Focusable, Window, prelude::*};

use developme_core::{Document, EditKind, write_file};
use developme_plugin_api::Response;

use crate::{
    commands::{RecoverDeleted, ShowLocalHistory},
    compare::{CompareEvent, CompareView},
    file_tree::project_files,
    local_history::age,
    merge_view::{MergeEvent, MergeView},
    palette::PaletteItem,
    settings::Settings,
    workspace::Workspace,
};

/// Eliminando una cartella enorme, le copie si fermano qui.
const MAX_RECORDED: usize = 2_000;

impl Workspace {
    fn history_enabled(cx: &gpui::App) -> bool {
        cx.global::<Settings>().preferences().local_history
    }

    fn report_history(&mut self, result: std::io::Result<()>, cx: &mut Context<Self>) {
        if let Err(error) = result {
            self.show(format!("Cronologia locale: {error}"), true, cx);
        }
    }

    pub fn record_saved(&mut self, path: &Path, text: &str, cx: &mut Context<Self>) {
        if Self::history_enabled(cx) {
            let result = self.history.saved(path, text);
            self.report_history(result, cx);
        }
    }

    pub fn record_text(&mut self, path: &Path, text: &str, label: &str, cx: &mut Context<Self>) {
        if Self::history_enabled(cx) {
            let result = self.history.record(path, text, label);
            self.report_history(result, cx);
        }
    }

    /// Conserva i file prima che qualcosa li cambi. Di una cartella, tutto il contenuto
    /// tranne ciò che git ignora.
    pub fn record_files(&mut self, paths: &[PathBuf], label: &str, cx: &mut Context<Self>) {
        if !Self::history_enabled(cx) {
            return;
        }
        let mut files = Vec::new();
        for path in paths {
            // Un collegamento non perde ciò a cui porta.
            if path.is_dir() && !path.is_symlink() {
                files.extend(project_files(path).into_iter().map(|file| path.join(file)));
            } else {
                files.push(path.clone());
            }
        }
        let result = files
            .iter()
            .take(MAX_RECORDED)
            .try_for_each(|file| self.history.record_file(file, label).map(drop));
        self.report_history(result, cx);
    }

    pub fn local_history(
        &mut self,
        action: &ShowLocalHistory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.autosave(window, cx);
        let current = self.editor().read(cx).document.path().map(Path::to_owned);
        let Some(path) = action.path.clone().or(current) else {
            self.show("Il file non è ancora stato salvato", true, cx);
            return;
        };
        if self.history.versions(&path).is_empty() {
            self.show("Nessuna versione nella cronologia locale", false, cx);
            return;
        }
        let current = self.current_text(&path, cx);
        let history = self.history.clone();
        let view = cx.new(|cx| CompareView::of_history(&path, history, current, cx));
        self.show_compare(view, window, cx);
    }

    /// Confronta il file con una versione che viene da un plugin.
    pub fn compare_file(
        &mut self,
        path: &Path,
        old_title: &str,
        old: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.current_text(path, cx);
        if current == old {
            self.show("Nessuna differenza", false, cx);
            return;
        }
        let view = cx.new(|cx| CompareView::new(path, old_title, old, current, cx));
        self.show_compare(view, window, cx);
    }

    fn show_compare(
        &mut self,
        view: Entity<CompareView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlays(window, cx);
        window.focus(&view.focus_handle(cx), cx);
        let subscription = cx.subscribe_in(
            &view,
            window,
            |this, view, event: &CompareEvent, window, cx| match event {
                CompareEvent::Closed => this.close_overlays(window, cx),
                CompareEvent::OpenOld => {
                    let compared = view.read(cx);
                    let name = compared.path().file_name().unwrap_or_default();
                    // Il nome in fondo conserva l'estensione, e quindi i colori.
                    let title = format!("{}, {}", compared.old_title, name.to_string_lossy());
                    let text = compared.old.clone();
                    this.close_overlays(window, cx);
                    this.open_text(&title, &text, window, cx);
                }
                CompareEvent::Replace(text) => {
                    let path = view.read(cx).path().to_owned();
                    let expected = view.read(cx).new.clone();
                    let message = match this.current_text(&path, cx) == expected {
                        true => this
                            .put_text(&path, text, "Prima del ripristino", window, cx)
                            .err(),
                        false => Some("Il file è cambiato nel frattempo: riprova".into()),
                    };
                    let current = this.current_text(&path, cx);
                    window.focus(&view.focus_handle(cx), cx);
                    view.update(cx, |view, cx| {
                        view.message = message.map(Into::into);
                        view.set_new(current, cx);
                    });
                }
            },
        );
        self.compare = Some((view, subscription));
        cx.notify();
    }

    /// Fa risolvere un conflitto e avvisa il plugin quando il risultato è salvato.
    pub fn merge_file(
        &mut self,
        plugin: &str,
        callback: String,
        view: Entity<MergeView>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let plugin = plugin.to_owned();
        let subscription = cx.subscribe_in(
            &view,
            window,
            move |this, view, event: &MergeEvent, window, cx| {
                if let MergeEvent::Apply(text) = event {
                    let label = "Prima di risolvere i conflitti";
                    if let Err(error) = this.put_text(&path, text, label, window, cx) {
                        window.focus(&view.focus_handle(cx), cx);
                        view.update(cx, |view, cx| {
                            view.message = Some(error.into());
                            cx.notify();
                        });
                        return;
                    }
                }
                this.merge = None;
                this.close_overlays(window, cx);
                if let MergeEvent::Apply(_) = event {
                    let response = Response::Text(String::new());
                    this.respond(&plugin, &callback, response, window, cx);
                }
            },
        );
        self.merge = Some((view, subscription));
        self.close_overlays(window, cx);
    }

    pub fn recover_deleted(
        &mut self,
        action: &RecoverDeleted,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = action.folder.clone().or_else(|| self.project(cx)) else {
            self.show("Nessun progetto aperto", true, cx);
            return;
        };
        let items: Vec<_> = self
            .history
            .deleted(&folder)
            .into_iter()
            .map(|(path, version)| PaletteItem {
                title: path
                    .strip_prefix(&folder)
                    .unwrap_or(&path)
                    .display()
                    .to_string()
                    .into(),
                source: age(version.id).into(),
                action: Box::new(ShowLocalHistory { path: Some(path) }),
            })
            .collect();
        if items.is_empty() {
            self.show("Nessun file eliminato da recuperare", false, cx);
            return;
        }
        self.close_overlays(window, cx);
        self.show_palette(items, "Quale file vuoi recuperare?", window, cx);
    }

    /// Ciò che si vede nell'editor, o il file su disco se non è aperto.
    fn current_text(&self, path: &Path, cx: &gpui::App) -> String {
        match self.tab_with_path(path, cx) {
            Some(index) => self.all_editors()[index].read(cx).document.text(),
            None => Document::open(path)
                .map(|document| document.text())
                .unwrap_or_default(),
        }
    }

    /// Sostituisce il contenuto di un file e lo salva. È una modifica dell'editor,
    /// quindi si può annullare; quella di prima resta anche nella cronologia.
    fn put_text(
        &mut self,
        path: &Path,
        text: &str,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !path.exists() {
            path.parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| write_file(path, text))
                .map_err(|error| format!("Impossibile scrivere il file: {error}"))?;
        }
        self.open_path(path, false, window, cx);
        let Some(index) = self.tab_with_path(path, cx) else {
            return Err("Il file non si può aprire".into());
        };
        let editor = self.all_editors()[index].clone();
        let current = editor.read(cx).document.text();
        if current != text {
            self.record_text(path, &current, label, cx);
            editor.update(cx, |editor, cx| {
                let end = editor.document.len();
                editor.document.replace(0..end, text, EditKind::Other);
                editor.changed(window, cx);
            });
        }
        // Se intanto un altro programma l'ha cambiato, anche quella versione resta.
        if path.exists() && editor.read(cx).document.changed_on_disk() {
            self.record_files(&[path.to_owned()], label, cx);
        }
        self.store(&editor, path, window, cx)?;
        if let Some((tree, _)) = &self.tree {
            tree.update(cx, |tree, cx| tree.reveal(path, cx));
        }
        Ok(())
    }
}
