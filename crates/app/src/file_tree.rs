//! Albero dei file del progetto. Legge solo le cartelle aperte.

use std::{
    cmp::Reverse,
    collections::{BTreeSet, HashMap},
    fs, io,
    path::{Path, PathBuf},
};

use developme_plugin_api::{FileMark, MarkKind};
use gpui::{
    Context, EventEmitter, FontWeight, MouseButton, MouseDownEvent, Pixels, Point, SharedString,
    Window, div, prelude::*, px, uniform_list,
};

use crate::{
    icons::{self, icon},
    theme,
};

struct Entry {
    path: PathBuf,
    name: SharedString,
    depth: usize,
    is_directory: bool,
}

pub enum FileTreeEvent {
    Open(PathBuf),
    Failed(String),
    /// Clic destro su un file, una cartella o, nel vuoto, sulla radice.
    Menu {
        path: PathBuf,
        is_directory: bool,
        position: Point<Pixels>,
    },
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

    /// Apre le cartelle che contengono `path`.
    pub fn reveal(&mut self, path: &Path, cx: &mut Context<Self>) {
        let parents = path.ancestors().skip(1);
        let parents =
            parents.take_while(|parent| *parent != self.root && parent.starts_with(&self.root));
        self.expanded.extend(parents.map(Path::to_owned));
        self.refresh(cx);
    }

    /// Una cartella rinominata resta aperta.
    pub fn renamed(&mut self, from: &Path, to: &Path) {
        self.expanded = std::mem::take(&mut self.expanded)
            .into_iter()
            .map(|path| match path.strip_prefix(from) {
                Ok(rest) => to.join(rest).components().collect(),
                Err(_) => path,
            })
            .collect();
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
    let files = walk(root).take(LIMIT);
    files
        .filter_map(|path| Some(path.strip_prefix(root).ok()?.to_owned()))
        .collect()
}

/// I file di una cartella, uno alla volta, esclusi quelli ignorati da git.
pub fn walk(root: &Path) -> impl Iterator<Item = PathBuf> {
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .sort_by_file_name(Ord::cmp)
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .map(ignore::DirEntry::into_path)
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
            .size_full()
            .debug_selector(|| "tree".into())
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.emit(FileTreeEvent::Menu {
                        path: this.root.clone(),
                        is_directory: true,
                        position: event.position,
                    })
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(24.))
                    .px_3()
                    .child(icon(icons::CHEVRON_DOWN, 12., colors.muted))
                    .child(icon(icons::PROJECT, 16., colors.accent))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(colors.muted)
                            .child(self.root.display().to_string()),
                    ),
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
                                let chevron = entry.is_directory.then(|| {
                                    let open = this.expanded.contains(&entry.path);
                                    let source = match open {
                                        true => icons::CHEVRON_DOWN,
                                        false => icons::CHEVRON_RIGHT,
                                    };
                                    icon(source, 12., colors.muted)
                                });
                                let (source, tint) = match entry.is_directory {
                                    true => (icons::PROJECT.to_owned(), colors.muted),
                                    false => icons::file_icon(&entry.path, cx),
                                };
                                let color = colors.mark(this.marks.get(&entry.path).copied());
                                let selector = format!("tree-{}", entry.name);
                                div()
                                    .id(index)
                                    .debug_selector(|| selector)
                                    .h(px(24.))
                                    .w_full()
                                    .px(px(6.))
                                    .cursor_pointer()
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.click(index, cx)),
                                    )
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                            let Some(entry) = this.entries.get(index) else {
                                                return;
                                            };
                                            cx.stop_propagation();
                                            cx.emit(FileTreeEvent::Menu {
                                                path: entry.path.clone(),
                                                is_directory: entry.is_directory,
                                                position: event.position,
                                            });
                                        }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .size_full()
                                            .pl(px(22. + entry.depth as f32 * 16.))
                                            .pr_2()
                                            .rounded(px(4.))
                                            .hover(move |row| row.bg(colors.hover))
                                            .when(active, |row| row.bg(colors.selection))
                                            .child(div().flex_none().w(px(12.)).children(chevron))
                                            .child(icon(&source, 16., tint))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_color(color)
                                                    .child(entry.name.clone()),
                                            ),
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
