//! La prima schermata, quando non c'è un progetto. La struttura è quella di IntelliJ: le
//! sezioni a sinistra; a destra la ricerca, i pulsanti e i progetti recenti.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use developme_core::Movement;
use developme_plugin_api::Event;
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, FontWeight, Image, ImageFormat, MouseButton,
    MouseDownEvent, Pixels, Point, Subscription, Window, div, img, prelude::*, px,
};

use crate::{
    clone_project::{CloneEvent, CloneView, Source},
    commands::{
        self, CloneProject, CloseFolder, CloseTab, CopyText, FileAction, FileCommand, Find,
        FindNext, FindPrevious, ForgetProject, Indent, Move, New, NewProject, Newline, NextTab,
        OpenFolder, OpenRecent, Outdent, PreviousTab, Replace, Save, SaveAll, SaveAs,
    },
    context_menu::MenuItem,
    docks::hint,
    editor::Editor,
    frame,
    icons::{self, icon},
    settings::Settings,
    settings_view::{Page, SettingsView},
    theme::{self, Colors},
    widgets::{button, field, icon_button},
    workspace::{Workspace, folder_name, project_badge},
};

/// Sotto questa larghezza la colonna delle sezioni si stringe.
const NARROW: f32 = 560.;
const TITLE: &str = "Benvenuto in Fucina";

static LOGO: LazyLock<Arc<Image>> = LazyLock::new(|| {
    let bytes = include_bytes!("../../../packaging/linux/fucina.svg");
    Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()))
});

pub struct StartScreen {
    focus: FocusHandle,
    search: Entity<Editor>,
    _search: Subscription,
    recent: Vec<PathBuf>,
    /// Il progetto evidenziato, tra quelli che corrispondono alla ricerca.
    selected: usize,
    /// Personalizza o Plugin. Assente per i progetti.
    page: Option<(Page, Entity<SettingsView>, Subscription)>,
}

impl StartScreen {
    /// Con dei progetti si può subito scrivere per cercarne uno.
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.page {
            None if !self.recent.is_empty() => self.search.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }

    fn matching(&self, cx: &App) -> Vec<PathBuf> {
        let text = self.search.read(cx).document.text().trim().to_lowercase();
        let mut found = self.recent.clone();
        found.retain(|path| path.display().to_string().to_lowercase().contains(&text));
        found
    }
}

/// I progetti che ci sono ancora: un disco può essere solo scollegato, quindi gli altri
/// si nascondono senza dimenticarli.
pub fn existing_projects(cx: &App) -> Vec<PathBuf> {
    let mut recent = cx.global::<Settings>().recent_projects();
    recent.retain(|path| path.is_dir());
    recent
}

impl Workspace {
    pub fn show_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = cx.new(|cx| Editor::field("", cx));
        let changed = cx.observe(&search, |this, _, cx| {
            if let Some(start) = &mut this.start {
                start.selected = 0;
            }
            cx.notify();
        });
        self.start = Some(StartScreen {
            focus: cx.focus_handle(),
            search,
            _search: changed,
            recent: existing_projects(cx),
            selected: 0,
            page: None,
        });
        self.close_overlays(window, cx);
        self.update_title(window, cx);
    }

    /// Il progetto accanto a cui metterne uno nuovo.
    pub fn neighbour_project(&self, cx: &App) -> Option<PathBuf> {
        let recent = || self.start.as_ref()?.recent.first().cloned();
        self.project(cx).or_else(recent)
    }

    /// Come in IntelliJ, chiude anche i file e torna alla prima schermata.
    pub fn close_project(&mut self, _: &CloseFolder, window: &mut Window, cx: &mut Context<Self>) {
        if self.tree.is_none() {
            return;
        }
        self.with_changes_handled(self.all_editors(), window, cx, |this, window, cx| {
            this.stop_debugging(cx);
            this.tree = None;
            this.selected_run = None;
            this.reload_configurations(cx);
            this.load_breakpoints(cx);
            this.load_watches(cx);
            this.remove_tabs(&this.all_editors(), window, cx);
            this.document_changed(window, cx);
            this.emit(Event::ProjectChanged, &this.editor().clone(), window, cx);
            this.show_start(window, cx);
        });
    }

    pub fn clone_project(
        &mut self,
        action: &CloneProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Riaprirla fermerebbe lo scaricamento in corso.
        if (self.clone.as_ref()).is_some_and(|(view, _)| view.read(cx).is_cloning()) {
            return;
        }
        let near = self.neighbour_project(cx);
        let folders = self.formatters.clone();
        self.close_overlays(window, cx);
        let source = action.source;
        let view = cx.new(|cx| CloneView::new(source, near.as_deref(), folders, cx));
        window.focus(&view.focus_handle(cx), cx);
        let subscription =
            cx.subscribe_in(&view, window, |this, _, event: &CloneEvent, window, cx| {
                this.clone = None;
                this.close_overlays(window, cx);
                if let CloneEvent::Cloned(root) = event {
                    this.open_project(root, window, cx);
                    if !this.shows_error() {
                        this.show("Progetto scaricato", false, cx);
                    }
                }
            });
        self.clone = Some((view, subscription));
        cx.notify();
    }

    pub fn forget_recent(
        &mut self,
        action: &ForgetProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = cx.global::<Settings>().forget_project(&action.path) {
            self.show(error, true, cx);
        }
        commands::set_system_menus(cx);
        let recent = existing_projects(cx);
        if let Some(start) = &mut self.start {
            start.recent = recent;
            start.selected = 0;
        }
        self.close_overlays(window, cx);
    }

    fn show_page(&mut self, page: Option<Page>, window: &mut Window, cx: &mut Context<Self>) {
        let page = page.map(|page| {
            let view = cx.new(|cx| SettingsView::embedded(page, cx));
            // I plugin aggiunti o tolti da qui valgono subito.
            let external = cx.subscribe_in(&view, window, |this, _, changed, window, cx| {
                this.external_changed(changed, window, cx);
            });
            (page, view, external)
        });
        if let Some(start) = &mut self.start {
            start.page = page;
        }
        self.close_overlays(window, cx);
    }

    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.start.as_ref();
        let chosen = start.and_then(|start| start.matching(cx).get(start.selected).cloned());
        if let Some(path) = chosen {
            self.open_project(&path, window, cx);
        }
    }

    fn select_recent(&mut self, rows: isize, cx: &mut Context<Self>) {
        if let Some(start) = &mut self.start {
            let last = start.matching(cx).len().saturating_sub(1);
            start.selected = start.selected.saturating_add_signed(rows).min(last);
            cx.notify();
        }
    }

    fn recent_menu(&mut self, path: &Path, position: Point<Pixels>, cx: &mut Context<Self>) {
        let path = path.to_owned();
        let items = vec![
            MenuItem::new("open-recent", "Apri", OpenRecent { path: path.clone() }),
            MenuItem::new(
                "reveal-recent",
                "Mostra nel gestore dei file",
                FileCommand {
                    action: FileAction::Reveal,
                    path: path.clone(),
                },
            ),
            MenuItem::new(
                "copy-recent",
                "Copia percorso",
                CopyText {
                    text: path.display().to_string(),
                },
            ),
            None,
            MenuItem::new(
                "forget-recent",
                "Togli dai progetti recenti",
                ForgetProject { path },
            ),
        ];
        self.show_context_menu(position, items, cx);
    }

    fn start_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let items = vec![
            MenuItem::known("app.settings", true, cx),
            None,
            MenuItem::known("file.new", true, cx),
            MenuItem::known("file.open", true, cx),
            None,
            MenuItem::known("app.quit", true, cx),
        ];
        self.show_context_menu(position, items, cx);
    }

    fn recent_rows(&self, start: &StartScreen, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        let found = start.matching(cx);
        let nothing = found.is_empty();
        let rows = found.into_iter().enumerate().map(|(index, path)| {
            let name = folder_name(&path);
            let selector = format!("recent-{name}");
            let more = format!("more-{name}");
            let selected = index == start.selected;
            let group = format!("recent-{index}");
            let detail = path.display().to_string();
            let (open, menu, options) = (path.clone(), path.clone(), path);
            div()
                .id(("recent", index))
                .debug_selector(|| selector)
                .group(group.clone())
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .rounded(px(6.))
                .cursor_pointer()
                .map(|row| match selected {
                    true => row.bg(colors.selection),
                    false => row.hover(move |row| row.bg(colors.hover)),
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| this.open_project(&open, window, cx)),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.recent_menu(&menu, event.position, cx)
                    }),
                )
                .child(project_badge(&name, 28.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(name))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(colors.muted)
                                .child(detail),
                        ),
                )
                .child(
                    // Sugli altri progetti compare passandoci sopra.
                    div()
                        .when(!selected, |more| {
                            more.opacity(0.).group_hover(group, |more| more.opacity(1.))
                        })
                        .child(
                            icon_button(("more", index), icons::MORE, colors.muted, 24., colors)
                                .debug_selector(|| more)
                                .on_click(cx.listener(
                                    move |this, event: &gpui::ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.recent_menu(&options, event.position(), cx)
                                    },
                                )),
                        ),
                )
        });
        let rows: Vec<_> = rows.collect();
        div()
            .id("recent-projects")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_3()
            .pb_3()
            .children(rows)
            .when(nothing, |list| {
                list.child(
                    div()
                        .p_3()
                        .text_color(colors.muted)
                        .child("Nessun progetto trovato"),
                )
            })
    }

    /// La ricerca e i pulsanti, con i progetti sotto.
    fn projects_page(
        &self,
        start: &StartScreen,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        let line_height = cx.global::<Settings>().preferences().editor_line_height();
        let empty = start.search.read(cx).document.is_empty();
        let search = field(&start.search, colors, window, cx)
            .debug_selector(|| "start-search".into())
            .relative()
            .flex_1()
            .min_w(px(120.))
            .h(line_height + px(6.))
            .when(empty, |field| {
                field.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pl_4()
                        .pr_2()
                        .text_color(colors.muted)
                        .child("Cerca progetti")
                        .child(icon(icons::SEARCH, 14., colors.muted)),
                )
            });
        div()
            .size_full()
            .flex()
            .flex_col()
            .capture_action(cx.listener(|this, action: &Move, _, cx| {
                if let (Movement::Lines(rows), false) = (action.movement, action.extend) {
                    cx.stop_propagation();
                    this.select_recent(rows, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Newline, window, cx| {
                cx.stop_propagation();
                this.open_selected(window, cx);
            }))
            .capture_action(|_: &Indent, _, cx| cx.stop_propagation())
            .capture_action(|_: &Outdent, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .p_4()
                    .child(search)
                    .children(ACTIONS.map(|(id, _, title, act)| {
                        button(id, title, colors)
                            .flex_none()
                            .debug_selector(|| id.into())
                            .on_click(move |_, window, cx| act(window, cx))
                    })),
            )
            .child(self.recent_rows(start, cx))
    }

    pub fn start_screen(
        &self,
        start: &StartScreen,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        let narrow = window.viewport_size().width < px(NARROW);
        let current = start.page.as_ref().map(|(page, ..)| *page);
        let pages = [
            ("start-projects", "Progetti", None),
            ("start-customize", "Personalizza", Some(Page::Customize)),
            ("start-plugins", "Plugin", Some(Page::Plugins)),
        ]
        .map(|(id, title, page)| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .px_3()
                .py(px(6.))
                .rounded(px(6.))
                .cursor_pointer()
                .map(|row| match page == current {
                    true => row.bg(colors.selection),
                    false => row.hover(move |row| row.bg(colors.hover)),
                })
                .on_click(cx.listener(move |this, _, window, cx| this.show_page(page, window, cx)))
                .child(title)
        });
        let sidebar = div()
            .flex()
            .flex_none()
            .flex_col()
            .w(px(if narrow { 120. } else { 220. }))
            .h_full()
            .p_3()
            .bg(colors.panel)
            .border_r_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_2()
                    .pt_2()
                    .pb_4()
                    .when(!narrow, |head| {
                        head.child(img(LOGO.clone()).flex_none().size(px(40.)))
                    })
                    .child(
                        div()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Fucina"))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(colors.muted)
                                    .child(env!("CARGO_PKG_VERSION")),
                            ),
                    ),
            )
            .child(div().flex().flex_col().gap_1().children(pages))
            .child(div().flex_1())
            .child(
                icon_button("start-menu", icons::SETTINGS, colors.muted, 30., colors)
                    .debug_selector(|| "start-menu".into())
                    .tooltip(hint("Impostazioni e altro".into()))
                    .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                        this.start_menu(event.position(), cx)
                    })),
            );
        let content = match &start.page {
            Some((_, view, _)) => view.clone().into_any_element(),
            None if start.recent.is_empty() => welcome(colors).into_any_element(),
            None => self.projects_page(start, window, cx).into_any_element(),
        };
        div()
            .id("start")
            .debug_selector(|| "start".into())
            .track_focus(&start.focus)
            // Riguardano l'editor, che qui non si vede.
            .on_action(|_: &Save, _, _| {})
            .on_action(|_: &SaveAs, _, _| {})
            .on_action(|_: &SaveAll, _, _| {})
            .on_action(|_: &CloseTab, _, _| {})
            .on_action(|_: &NextTab, _, _| {})
            .on_action(|_: &PreviousTab, _, _| {})
            .on_action(|_: &Find, _, _| {})
            .on_action(|_: &FindNext, _, _| {})
            .on_action(|_: &FindPrevious, _, _| {})
            .on_action(|_: &Replace, _, _| {})
            .on_action(cx.listener(|this, _: &New, window, cx| this.leave_start(window, cx)))
            .flex()
            .flex_1()
            .min_h_0()
            .child(sidebar)
            .child(div().flex_1().min_w_0().h_full().child(content))
    }

    /// Al posto della barra con i menu, se la cornice non la disegna il sistema.
    pub fn start_title(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        let workspace = cx.weak_entity();
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(40.))
            .pl_4()
            .pr_2()
            .bg(colors.panel)
            .border_b_1()
            .border_color(colors.border)
            .child(TITLE)
            .child(frame::drag_area())
            .child(frame::controls(window, colors, move |window, cx| {
                workspace
                    .update(cx, |this, cx| this.close_window(window, cx))
                    .ok();
            }))
    }
}

/// Identificatore, icona, titolo e comando dei pulsanti dei progetti.
type StartAction = (
    &'static str,
    &'static str,
    &'static str,
    fn(&mut Window, &mut App),
);

const ACTIONS: [StartAction; 3] = [
    ("start-new", icons::PLUS, "Nuovo progetto", |window, cx| {
        window.dispatch_action(Box::new(NewProject), cx)
    }),
    ("start-open", icons::PROJECT, "Apri", |window, cx| {
        window.dispatch_action(Box::new(OpenFolder), cx)
    }),
    (
        "start-clone",
        icons::BRANCH,
        "Clona repository",
        |window, cx| {
            let source = Source::Git;
            window.dispatch_action(Box::new(CloneProject { source }), cx)
        },
    ),
];

/// Senza progetti recenti: il benvenuto e tre pulsanti grandi.
fn welcome(colors: Colors) -> impl IntoElement {
    let actions = ACTIONS.map(|(id, source, title, act)| {
        div()
            .id(id)
            .debug_selector(|| id.into())
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .w(px(110.))
            .cursor_pointer()
            .on_click(move |_, window, cx| act(window, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(60.))
                    .rounded(px(10.))
                    .bg(colors.hover)
                    .hover(move |tile| tile.bg(colors.pressed()))
                    .child(icon(source, 24., colors.accent)),
            )
            .child(div().text_center().child(title))
    });
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .p_4()
        .text_center()
        .child(
            div()
                .text_size(px(24.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(TITLE),
        )
        .child(
            div()
                .pt_3()
                .pb_6()
                .text_color(colors.muted)
                .child("Crea un progetto per cominciare da zero.")
                .child(div().child("Oppure aprine uno dal computer o da un repository.")),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap_4()
                .children(actions),
        )
}
