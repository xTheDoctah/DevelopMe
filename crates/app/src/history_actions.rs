//! Le finestre della cronologia locale: scegliere una versione, confrontarla, ripristinarla.

use std::path::{Path, PathBuf};

use gpui::{Context, Window};
use similar::TextDiff;

use developme_core::{EditKind, write_file};

use crate::{
    commands::{HistoryAction, HistoryCommand, RecoverDeleted, ShowLocalHistory},
    file_tree::project_files,
    local_history::age,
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
            .try_for_each(|file| self.history.record_file(file, label));
        self.report_history(result, cx);
    }

    pub fn local_history(
        &mut self,
        action: &ShowLocalHistory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.editor().read(cx).document.path().map(Path::to_owned);
        let Some(path) = action.path.clone().or(current) else {
            self.show("Il file non è ancora stato salvato", true, cx);
            return;
        };
        let items: Vec<_> = self
            .history
            .versions(&path)
            .into_iter()
            .map(|version| PaletteItem {
                title: age(version.id).into(),
                source: version.label.into(),
                action: Box::new(HistoryCommand {
                    action: HistoryAction::Choose,
                    path: path.clone(),
                    version: version.id,
                }),
            })
            .collect();
        if items.is_empty() {
            self.show("Nessuna versione nella cronologia locale", false, cx);
            return;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.close_overlays(window, cx);
        self.show_palette(items, format!("Cronologia locale di {name}"), window, cx);
    }

    pub fn recover_deleted(
        &mut self,
        action: &RecoverDeleted,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = action.folder.clone().or_else(|| self.project(cx)) else {
            self.show("Nessuna cartella aperta", true, cx);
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

    pub fn history_command(
        &mut self,
        command: &HistoryCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = &command.path;
        let text = match self.history.read(path, command.version) {
            Ok(text) => text,
            Err(error) => {
                self.show(format!("Versione illeggibile: {error}"), true, cx);
                return;
            }
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match command.action {
            HistoryAction::Choose => self.choose_history_action(command, window, cx),
            HistoryAction::Open => {
                let title = format!("{}, {name}", age(command.version));
                self.open_text(&title, &text, window, cx);
            }
            HistoryAction::Compare => {
                let current = self.current_text(path, cx);
                if current == text {
                    self.show("Nessuna differenza con il file attuale", false, cx);
                    return;
                }
                let old = format!("{name} ({})", age(command.version));
                let diff = TextDiff::from_lines(&text, &current)
                    .unified_diff()
                    .header(&old, &format!("{name} (attuale)"))
                    .to_string();
                self.open_text(&format!("{name}, cronologia.diff"), &diff, window, cx);
            }
            HistoryAction::Restore => self.restore_version(path, &text, window, cx),
        }
    }

    fn choose_history_action(
        &mut self,
        command: &HistoryCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let choices = [
            ("Confronta con il file attuale", HistoryAction::Compare),
            ("Ripristina questa versione", HistoryAction::Restore),
            ("Apri questa versione", HistoryAction::Open),
        ];
        let items = choices.map(|(title, action)| PaletteItem {
            title: title.into(),
            source: "".into(),
            action: Box::new(HistoryCommand {
                action,
                ..command.clone()
            }),
        });
        let title = format!("Versione di {}", age(command.version));
        self.close_overlays(window, cx);
        self.show_palette(items.into(), title, window, cx);
    }

    /// Ciò che si vede nell'editor, o il file su disco se non è aperto.
    fn current_text(&self, path: &Path, cx: &gpui::App) -> String {
        match self.tab_with_path(path, cx) {
            Some(index) => self.all_editors()[index].read(cx).document.text(),
            None => developme_core::Document::open(path)
                .map(|document| document.text())
                .unwrap_or_default(),
        }
    }

    fn restore_version(
        &mut self,
        path: &Path,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !path.exists() {
            let written = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| write_file(path, text));
            if let Err(error) = written {
                self.show(format!("Impossibile ripristinare: {error}"), true, cx);
                return;
            }
        }
        self.open_path(path, false, window, cx);
        let editor = self.editor().clone();
        if editor.read(cx).document.path() != Some(path) && self.tab_with_path(path, cx).is_none() {
            // Non si è aperto: il motivo è già nella barra di stato.
            return;
        }
        let current = editor.read(cx).document.text();
        if current != text {
            self.record_text(path, &current, "Prima del ripristino", cx);
            // Una modifica normale, quindi si può anche annullare con ctrl+Z.
            editor.update(cx, |editor, cx| {
                let end = editor.document.len();
                editor.document.replace(0..end, text, EditKind::Other);
                editor.changed(window, cx);
            });
            self.save(editor, false, window, cx).detach();
        }
        if let Some((tree, _)) = &self.tree {
            tree.update(cx, |tree, cx| tree.reveal(path, cx));
        }
        self.refresh_all(window, cx);
        self.show("Versione ripristinata", false, cx);
    }
}
