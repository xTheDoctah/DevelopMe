//! Albero dei file del progetto. Legge solo le cartelle aperte.

use std::{
    cmp::Reverse,
    collections::{BTreeSet, HashMap},
    fs, io,
    path::{Path, PathBuf},
};

use developme_plugin_api::{FileMark, MarkKind};
use gpui::{Context, EventEmitter, SharedString, Window, div, prelude::*, px, uniform_list};

use crate::theme;

struct Entry {
    path: PathBuf,
    name: SharedString,
    depth: usize,
    is_directory: bool,
}

pub enum FileTreeEvent {
    Open(PathBuf),
    Failed(String),
}

pub struct FileTree {
    root: PathBuf,
    expanded: BTreeSet<PathBuf>,
    entries: Vec<Entry>,
    /// Il file aperto nell'editor, evidenziato.
    active: Option<PathBuf>,
    /// Contrassegni dei plugin. Una cartella ha il più importante dei suoi file.
    marks: HashMap<PathBuf, MarkKind>,
}

impl EventEmitter<FileTreeEvent> for FileTree {}

impl FileTree {
    pub fn new(root: PathBuf) -> io::Result<Self> {
        let mut entries = Vec::new();
        read_directory(&root, 0, &BTreeSet::new(), &mut entries)?;
        Ok(Self {
            root,
            expanded: BTreeSet::new(),
            entries,
            active: None,
            marks: HashMap::new(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn set_active(&mut self, path: Option<&Path>, cx: &mut Context<Self>) {
        if self.active.as_deref() != path {
            self.active = path.map(Path::to_owned);
            cx.notify();
        }
    }

    pub fn set_marks<'a>(
        &mut self,
        marks: impl Iterator<Item = &'a FileMark>,
        cx: &mut Context<Self>,
    ) {
        self.marks.clear();
        for mark in marks {
            for path in mark.path.ancestors().take_while(|path| *path != self.root) {
                let kind = self.marks.entry(path.to_owned()).or_insert(mark.kind);
                *kind = mark.kind.max(*kind);
            }
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn mark(&self, path: &Path) -> Option<MarkKind> {
        self.marks.get(path).copied()
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let mut entries = Vec::new();
        match read_directory(&self.root, 0, &self.expanded, &mut entries) {
            Ok(()) => self.entries = entries,
            Err(error) => cx.emit(FileTreeEvent::Failed(format!(
                "Impossibile leggere {}: {error}",
                self.root.display()
            ))),
        }
        cx.notify();
    }

    fn click(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        let path = entry.path.clone();
        if !entry.is_directory {
            cx.emit(FileTreeEvent::Open(path));
            return;
        }
        if !self.expanded.remove(&path) {
            if let Err(error) = fs::read_dir(&path) {
                cx.emit(FileTreeEvent::Failed(format!(
                    "Impossibile leggere {}: {error}",
                    path.display()
                )));
                return;
            }
            self.expanded.insert(path);
        }
        self.refresh(cx);
    }

    #[cfg(test)]
    pub fn names(&self) -> Vec<&str> {
        self.entries
            .iter()
            .map(|entry| entry.name.as_ref())
            .collect()
    }
}

/// Cartelle prima dei file, in ordine alfabetico. Una sottocartella illeggibile o
/// sparita resta vuota, senza far fallire il resto.
fn read_directory(
    directory: &Path,
    depth: usize,
    expanded: &BTreeSet<PathBuf>,
    entries: &mut Vec<Entry>,
) -> io::Result<()> {
    let mut children: Vec<_> = fs::read_dir(directory)?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name() != ".git")
        .map(|entry| {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            // Segue i collegamenti simbolici.
            (path.is_dir(), name, path)
        })
        .collect();
    children.sort_by_cached_key(|(is_directory, name, _)| {
        (Reverse(*is_directory), name.to_lowercase(), name.clone())
    });
    for (is_directory, name, path) in children {
        let open = is_directory && expanded.contains(&path);
        entries.push(Entry {
            path: path.clone(),
            name: name.into(),
            depth,
            is_directory,
        });
        if open {
            read_directory(&path, depth + 1, expanded, entries).ok();
        }
    }
    Ok(())
}

/// Tutti i file del progetto, relativi alla radice, esclusi quelli ignorati da git.
pub fn project_files(root: &Path) -> Vec<PathBuf> {
    /// Oltre questo numero la ricerca diventerebbe lenta.
    const LIMIT: usize = 50_000;
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .sort_by_file_name(Ord::cmp)
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .filter_map(|entry| Some(entry.path().strip_prefix(root).ok()?.to_owned()))
        .take(LIMIT)
        .collect()
}

impl Render for FileTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let name = self.root.file_name().map_or_else(
            || self.root.display().to_string(),
            |name| name.to_string_lossy().into(),
        );
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(240.))
            .h_full()
            .bg(colors.panel)
            .border_r_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .truncate()
                    .text_color(colors.muted)
                    .child(name),
            )
            .child(
                uniform_list(
                    "file-tree",
                    self.entries.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| {
                                let entry = &this.entries[index];
                                let active = this.active.as_ref() == Some(&entry.path);
                                let marker = match entry.is_directory {
                                    false => "",
                                    true if this.expanded.contains(&entry.path) => "▾",
                                    true => "▸",
                                };
                                let color = match this.marks.get(&entry.path) {
                                    None => colors.text,
                                    Some(MarkKind::Added) => colors.added,
                                    Some(MarkKind::Modified) => colors.modified,
                                    Some(MarkKind::Conflict) => colors.conflict,
                                };
                                let selector = format!("tree-{}", entry.name);
                                div()
                                    .id(index)
                                    .debug_selector(|| selector)
                                    .flex()
                                    .items_center()
                                    .h(px(24.))
                                    .w_full()
                                    .pl(px(8. + entry.depth as f32 * 14.))
                                    .pr_2()
                                    .cursor_pointer()
                                    .when(active, |row| row.bg(colors.selection))
                                    .hover(move |row| row.bg(colors.hover))
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.click(index, cx)),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .w(px(16.))
                                            .text_color(colors.muted)
                                            .child(marker),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(color)
                                            .child(entry.name.clone()),
                                    )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0(),
            )
    }
}
