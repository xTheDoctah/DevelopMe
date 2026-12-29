//! La pagina delle impostazioni con le versioni di Java, Node e npm.

use std::path::PathBuf;

use gpui::{
    App, Context, Div, FocusHandle, Focusable, FontWeight, KeyDownEvent, PromptButton, PromptLevel,
    ScrollHandle, Stateful, Window, div, prelude::*, px, transparent_black,
};

use crate::{
    commands::{AddSdk, DownloadSdk, UseSdk},
    project::ProjectFile,
    sdk::{Installed, KINDS, Kind, SYSTEM, Sdks, Used},
    sdk_store::{self, Removal},
    theme::{self, Colors},
    widgets::button,
};

/// Una riga dell'elenco.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub kind: Kind,
    /// `None` è quella del sistema, o npm incluso in Node.
    pub sdk: Option<Installed>,
    pub title: String,
    pub detail: String,
    pub is_default: bool,
    pub in_project: bool,
    /// Se si può togliere, e come.
    pub removable: Option<bool>,
}

/// Le azioni sull'elenco, nell'ordine di Tab.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Download(Kind),
    Add(Kind),
    Default,
    Project,
    Remove,
}

const ACTIONS: [Action; 8] = [
    Action::Download(Kind::Java),
    Action::Add(Kind::Java),
    Action::Download(Kind::Node),
    Action::Add(Kind::Node),
    Action::Download(Kind::Npm),
    Action::Default,
    Action::Project,
    Action::Remove,
];

pub struct SdkPage {
    sdks: Sdks,
    project: Option<PathBuf>,
    pub entries: Vec<Entry>,
    pub selected: usize,
    list: FocusHandle,
    buttons: [FocusHandle; ACTIONS.len()],
    scroll: ScrollHandle,
    /// Cresce a ogni lettura: conta solo l'ultima.
    reading: usize,
    prompting: bool,
    pub message: Option<(String, bool)>,
}

/// Va chiamata in background: legge le cartelle e può eseguire `node`.
fn entries(sdks: &Sdks, project: Option<&PathBuf>) -> Vec<Entry> {
    let registry = sdks.registry();
    let file = project.map(|root| ProjectFile::load(root).unwrap_or_default());
    let used = |kind| -> Option<Used> {
        let root = project?;
        sdks.used(kind, file.as_ref()?, root, root).ok()
    };
    let mut entries = Vec::new();
    for kind in KINDS {
        let installed = sdks.installed(kind);
        let default = registry.chosen(kind);
        let used_here = used(kind);
        // La scelta può essere meno precisa di una versione, come `21`.
        let default_home = default.and_then(|_| {
            let nothing = ProjectFile::default();
            let nowhere = std::path::Path::new("");
            match sdks.used(kind, &nothing, nowhere, nowhere) {
                Ok(Used::Version(sdk)) => Some(sdk.home),
                _ => None,
            }
        });
        let (title, detail) = match (kind, sdks.system_version(kind)) {
            (Kind::Npm, _) => {
                let node = match used(Kind::Node) {
                    Some(Used::Version(node)) => Some(node),
                    _ => None,
                };
                let version = sdks.bundled_npm(node.as_ref());
                let title = version.unwrap_or_else(|| "Incluso in Node".into());
                (title, "incluso in Node".to_owned())
            }
            (_, Some(sdk)) => (
                sdk.version,
                format!("{} · {}", sdk.source, sdk.home.display()),
            ),
            (_, None) => ("Quella del sistema".into(), "non trovata nel PATH".into()),
        };
        entries.push(Entry {
            kind,
            sdk: None,
            title,
            detail,
            is_default: default.is_none(),
            in_project: matches!(used_here, Some(Used::Unspecified | Used::System)),
            removable: None,
        });
        for sdk in installed {
            let in_project =
                matches!(&used_here, Some(Used::Version(used)) if used.home == sdk.home);
            entries.push(Entry {
                kind,
                title: sdk.version.clone(),
                detail: format!("{} · {}", sdk.source, sdk.home.display()),
                is_default: default_home.as_ref() == Some(&sdk.home),
                in_project,
                removable: sdk_store::removal(sdks, kind, &sdk)
                    .map(|removal| matches!(removal, Removal::Delete(_))),
                sdk: Some(sdk),
            });
        }
    }
    entries
}

impl SdkPage {
    pub fn new(sdks: Sdks, project: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            sdks,
            project,
            entries: Vec::new(),
            selected: 0,
            list: cx.focus_handle(),
            buttons: std::array::from_fn(|_| cx.focus_handle()),
            scroll: ScrollHandle::new(),
            reading: 0,
            prompting: false,
            message: None,
        };
        this.refresh(None, cx);
        this
    }

    /// Rilegge l'elenco e sceglie la versione in questa cartella, o quella di prima.
    pub fn refresh(&mut self, home: Option<PathBuf>, cx: &mut Context<Self>) {
        self.reading += 1;
        let reading = self.reading;
        let (sdks, project) = (self.sdks.clone(), self.project.clone());
        let found = cx.background_spawn(async move { entries(&sdks, project.as_ref()) });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                if this.reading != reading {
                    return;
                }
                let old = this.entries.get(this.selected).cloned();
                let wanted = home.or_else(|| Some(old?.sdk?.home));
                let position = found.iter().position(|entry| {
                    wanted.is_some() && entry.sdk.as_ref().map(|sdk| &sdk.home) == wanted.as_ref()
                });
                let last = found.len().saturating_sub(1);
                this.selected = position.unwrap_or(this.selected.min(last));
                this.entries = found;
                this.scroll.scroll_to_item(this.selected);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = index.min(self.entries.len().saturating_sub(1));
        self.message = None;
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
    }

    /// Se `action` ha senso con la riga scelta.
    pub fn can(&self, action: Action) -> bool {
        let entry = self.entries.get(self.selected);
        match action {
            Action::Download(_) | Action::Add(_) => true,
            Action::Default => entry.is_some_and(|entry| !entry.is_default),
            Action::Project => entry.is_some() && self.project.is_some(),
            Action::Remove => entry.is_some_and(|entry| entry.removable.is_some()),
        }
    }

    pub fn run(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can(action) || self.prompting {
            return;
        }
        self.message = None;
        match action {
            Action::Download(kind) => {
                let version = None;
                window.dispatch_action(Box::new(DownloadSdk { kind, version }), cx);
            }
            Action::Add(kind) => window.dispatch_action(Box::new(AddSdk { kind }), cx),
            Action::Default => {
                let entry = &self.entries[self.selected];
                let kind = entry.kind;
                let version = (entry.sdk.as_ref()).map(|sdk| self.sdks.choice(kind, sdk));
                let saved = (self.sdks).change(|registry| registry.set_default(kind, version));
                self.message = saved.err().map(|error| (error, true));
                self.refresh(None, cx);
            }
            Action::Project => {
                let entry = &self.entries[self.selected];
                let kind = entry.kind;
                let version = match &entry.sdk {
                    Some(sdk) => self.sdks.choice(kind, sdk),
                    None => SYSTEM.into(),
                };
                let version = Some(version);
                window.dispatch_action(Box::new(UseSdk { kind, version }), cx);
            }
            Action::Remove => self.ask_removal(window, cx),
        }
        cx.notify();
    }

    fn ask_removal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Entry { kind, sdk, .. } = self.entries[self.selected].clone();
        let Some(sdk) = sdk else { return };
        let title = format!("{} {}", kind.package(), sdk.version);
        let (question, detail, confirm) = match sdk_store::removal(&self.sdks, kind, &sdk) {
            Some(Removal::Delete(folder)) => (
                format!("Eliminare {title}?"),
                format!("Si cancella la cartella {}", folder.display()),
                "Elimina",
            ),
            Some(Removal::Forget) => (
                format!("Togliere {title} dall'elenco?"),
                format!("I file in {} restano", sdk.home.display()),
                "Togli",
            ),
            None => return,
        };
        self.prompting = true;
        let answer = window.prompt(
            PromptLevel::Warning,
            &question,
            Some(&detail),
            &[
                PromptButton::new(confirm),
                PromptButton::Cancel("Annulla".into()),
            ],
            cx,
        );
        let sdks = self.sdks.clone();
        cx.spawn(async move |this, cx| {
            let confirmed = answer.await == Ok(0);
            let removed = match confirmed {
                true => {
                    this.update(cx, |this, cx| {
                        this.message = Some(("Tolgo la versione…".into(), false));
                        cx.notify();
                    })
                    .ok();
                    cx.background_spawn(async move { sdk_store::remove(&sdks, kind, &sdk) })
                        .await
                }
                false => Ok(()),
            };
            this.update(cx, |this, cx| {
                this.prompting = false;
                if confirmed {
                    this.message = Some(match removed {
                        Ok(()) => (format!("{title}: tolta"), false),
                        Err(error) => (format!("{title} non tolta: {error}"), true),
                    });
                    this.refresh(None, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    // --- Tastiera ---

    fn move_focus(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        // I pulsanti spenti si saltano.
        let usable = (ACTIONS.iter().zip(&self.buttons)).filter(|(action, _)| self.can(**action));
        let mut stops = vec![self.list.clone()];
        stops.extend(usable.map(|(_, focus)| focus.clone()));
        let at = stops.iter().position(|focus| focus.is_focused(window));
        let step = if back { stops.len() - 1 } else { 1 };
        let next = at.map_or(0, |at| (at + step) % stops.len());
        window.focus(&stops[next], cx);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let on_list = self.list.is_focused(window);
        let mut buttons = ACTIONS.iter().zip(&self.buttons);
        let pressed = buttons.find(|(_, focus)| focus.is_focused(window));
        let pressed = pressed.map(|(action, _)| *action);
        match (event.keystroke.key.as_str(), pressed) {
            ("tab", _) => self.move_focus(event.keystroke.modifiers.shift, window, cx),
            ("up", _) if on_list => self.select(self.selected.saturating_sub(1), cx),
            ("down", _) if on_list => self.select(self.selected + 1, cx),
            ("home", _) if on_list => self.select(0, cx),
            ("end", _) if on_list => self.select(usize::MAX, cx),
            ("enter", None) if on_list => self.run(Action::Default, window, cx),
            ("delete", None) if on_list => self.run(Action::Remove, window, cx),
            ("enter" | "space", Some(action)) => self.run(action, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    // --- Disegno ---

    fn row(
        &self,
        index: usize,
        entry: &Entry,
        header: bool,
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> Div {
        let badge = |text: &'static str| {
            div()
                .flex_none()
                .px_1()
                .rounded(px(4.))
                .border_1()
                .border_color(colors.outline())
                .text_size(px(11.))
                .child(text)
        };
        div()
            .flex_none()
            .when(header, |row| {
                row.child(
                    div()
                        .px_3()
                        .pt_2()
                        .pb_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(entry.kind.package()),
                )
            })
            .child(
                div()
                    .id(("sdk", index))
                    .debug_selector(|| format!("sdk-{index}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(28.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .map(|row| match index == self.selected {
                        true => row.bg(colors.selection),
                        false => row.hover(move |row| row.bg(colors.hover)),
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.list, cx);
                        this.select(index, cx);
                    }))
                    .child(div().flex_none().child(entry.title.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(colors.muted)
                            .child(entry.detail.clone()),
                    )
                    .children(entry.is_default.then(|| badge("predefinita")))
                    .children(entry.in_project.then(|| badge("nel progetto"))),
            )
    }

    fn button(
        &self,
        index: usize,
        window: &Window,
        colors: Colors,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let action = ACTIONS[index];
        let entry = self.entries.get(self.selected);
        let title = match action {
            Action::Download(kind) => format!("Scarica {}…", kind.package()),
            Action::Add(kind) => format!("Aggiungi {} dal disco…", kind.package()),
            Action::Default => "Imposta come predefinita".into(),
            Action::Project => "Usa nel progetto".into(),
            Action::Remove => match entry.and_then(|entry| entry.removable) {
                Some(true) => "Elimina…".into(),
                _ => "Togli…".into(),
            },
        };
        let focus = &self.buttons[index];
        button(("sdk-action", index), title, colors)
            .debug_selector(|| format!("sdk-action-{action:?}"))
            .track_focus(focus)
            .flex_none()
            .when(focus.is_focused(window), |button| {
                button.border_color(colors.accent)
            })
            .when(!self.can(action), |button| button.opacity(0.5))
            .on_click(cx.listener(move |this, _, window, cx| this.run(action, window, cx)))
    }
}

impl Focusable for SdkPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.list.clone()
    }
}

impl Render for SdkPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let mut last = None;
        let mut rows = Vec::new();
        for (index, entry) in self.entries.iter().enumerate() {
            let header = last != Some(entry.kind);
            last = Some(entry.kind);
            rows.push(self.row(index, entry, header, colors, cx));
        }
        let buttons: Vec<_> = (0..ACTIONS.len())
            .map(|index| self.button(index, window, colors, cx))
            .collect();
        let focused = self.list.is_focused(window);
        div()
            .debug_selector(|| "sdk-page".into())
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .on_key_down(cx.listener(Self::key_down))
            .child(
                div()
                    .id("sdk-list")
                    .track_focus(&self.list)
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(match focused {
                        true => colors.accent,
                        false => transparent_black().into(),
                    })
                    .overflow_y_scroll()
                    .children(rows),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .gap_2()
                    .px_2()
                    .children(buttons),
            )
            .children(self.message.clone().map(|(text, is_error)| {
                div()
                    .flex_none()
                    .px_2()
                    .text_color(if is_error { colors.error } else { colors.muted })
                    .child(text)
            }))
    }
}
