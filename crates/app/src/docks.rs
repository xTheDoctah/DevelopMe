//! Pannelli agganciati ai bordi della finestra, uno alla volta per lato.

use developme_plugin_api::DockSide;
use gpui::{
    AnyElement, AnyView, App, Context, CursorStyle, Div, Entity, FontWeight, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Stateful, Subscription, Window, div, prelude::*,
    px, relative,
};
use serde::{Deserialize, Serialize};

use crate::{
    commands::{self, MoveTool, NewProject, OpenFolder},
    context_menu::MenuItem,
    icons::{self, icon},
    panel_view::PanelView,
    theme,
    widgets::{button, icon_button},
    workspace::Workspace,
};

pub const PROJECT: &str = "project";
pub const RUN: &str = "run";
pub const DEBUG: &str = "debug";
pub const TERMINAL: &str = "terminal";
const STRIPE_WIDTH: Pixels = px(40.);
pub const STATUS_HEIGHT: Pixels = px(28.);
const MIN_SIZE: f32 = 120.;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dock {
    /// Il pannello aperto.
    pub open: Option<String>,
    size: f32,
}

impl Default for Dock {
    fn default() -> Self {
        Self {
            open: None,
            size: 260.,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    left: Dock,
    right: Dock,
    bottom: Dock,
    /// Pannelli in ordine, con il lato scelto dall'utente.
    places: Vec<(String, DockSide)>,
}

impl Default for Layout {
    fn default() -> Self {
        let left = Dock {
            open: Some(PROJECT.into()),
            ..Dock::default()
        };
        Self {
            left,
            right: Dock::default(),
            bottom: Dock::default(),
            places: Vec::new(),
        }
    }
}

impl Layout {
    pub fn dock(&self, side: DockSide) -> &Dock {
        match side {
            DockSide::Left => &self.left,
            DockSide::Right => &self.right,
            DockSide::Bottom => &self.bottom,
        }
    }

    pub fn dock_mut(&mut self, side: DockSide) -> &mut Dock {
        match side {
            DockSide::Left => &mut self.left,
            DockSide::Right => &mut self.right,
            DockSide::Bottom => &mut self.bottom,
        }
    }
}

/// Un pannello trascinato con il mouse. Disegna anche l'icona che segue il puntatore.
#[derive(Clone)]
struct DraggedTool {
    id: String,
    title: String,
    icon: String,
}

impl Render for DraggedTool {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(colors.accent)
            .bg(colors.panel)
            .text_color(colors.text)
            .child(icon(&self.icon, 16., colors.text))
            .child(self.title.clone())
    }
}

struct Hint(String);

impl Render for Hint {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(colors.outline())
            .bg(colors.panel)
            .text_color(colors.text)
            .text_size(px(12.))
            .child(self.0.clone())
    }
}

/// Un suggerimento che compare fermandosi con il mouse.
pub fn hint(text: String) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |_, cx| cx.new(|_| Hint(text.clone())).into()
}

pub struct Tool {
    /// `project`, oppure `plugin.pannello`.
    pub id: String,
    pub title: String,
    pub icon: String,
    pub side: DockSide,
    /// Assente per il pannello del progetto, che ha una vista propria.
    pub panel: Option<(Entity<PanelView>, Subscription)>,
}

impl Workspace {
    /// Mette i pannelli dove li aveva lasciati l'utente. I nuovi vanno in coda.
    pub fn arrange_tools(&mut self) {
        for (id, side) in &self.layout.places {
            if let Some(tool) = self.tools.iter_mut().find(|tool| tool.id == *id) {
                tool.side = *side;
            }
        }
        let places = &self.layout.places;
        self.tools.sort_by_key(|tool| {
            places
                .iter()
                .position(|(id, _)| *id == tool.id)
                .unwrap_or(places.len())
        });
    }

    /// Sposta un pannello su un lato, prima di `before` oppure in coda.
    pub fn move_tool(
        &mut self,
        id: &str,
        side: DockSide,
        before: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.tools.iter().position(|tool| tool.id == id) else {
            return;
        };
        if before == Some(id) {
            return;
        }
        let was_open = self.is_tool_open(id);
        let mut tool = self.tools.remove(from);
        let old_side = std::mem::replace(&mut tool.side, side);
        let to = before
            .and_then(|before| self.tools.iter().position(|tool| tool.id == before))
            .unwrap_or(self.tools.len());
        self.tools.insert(to, tool);
        self.layout.places = self
            .tools
            .iter()
            .map(|tool| (tool.id.clone(), tool.side))
            .collect();
        if was_open && old_side != side {
            self.layout.dock_mut(old_side).open = None;
            self.open_tool(id, window, cx);
        }
        self.save_session(cx);
        cx.notify();
    }

    /// Le posizioni possibili, per chi non vuole trascinare.
    fn tool_menu(&mut self, id: &str, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(tool) = self.tools.iter().find(|tool| tool.id == id) else {
            return;
        };
        let items = [DockSide::Left, DockSide::Right, DockSide::Bottom]
            .into_iter()
            .filter(|side| *side != tool.side)
            .map(|side| {
                let id = id.to_owned();
                let title = format!("Sposta {}", side_name(side));
                MenuItem::new(side_name(side), title, MoveTool { id, side })
            })
            .collect();
        self.show_context_menu(position, items, cx);
    }

    fn has_right_stripe(&self) -> bool {
        self.tools.iter().any(|tool| tool.side == DockSide::Right)
    }

    pub fn is_tool_open(&self, id: &str) -> bool {
        self.tools
            .iter()
            .any(|tool| tool.id == id && self.layout.dock(tool.side).open.as_deref() == Some(id))
    }

    pub fn toggle_tool(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Dalla prima schermata i pannelli non si vedono: resta solo da aprirli.
        if !self.is_tool_open(id) || self.start.is_some() {
            self.open_tool(id, window, cx);
            return;
        }
        if let Some(side) = self
            .tools
            .iter()
            .find(|tool| tool.id == id)
            .map(|tool| tool.side)
        {
            self.layout.dock_mut(side).open = None;
        }
        self.close_overlays(window, cx);
        self.save_session(cx);
    }

    /// Apre un pannello e, se ha un campo di testo, ci porta il cursore.
    pub fn open_tool(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tool) = self.tools.iter().find(|tool| tool.id == id) else {
            return;
        };
        let side = tool.side;
        let panel = tool.panel.as_ref().map(|(panel, _)| panel.clone());
        self.leave_start(window, cx);
        self.close_overlays(window, cx);
        self.layout.dock_mut(side).open = Some(id.to_owned());
        if let Some(panel) = panel {
            panel.update(cx, |panel, cx| panel.shown(window, cx));
        }
        if id == TERMINAL {
            self.terminal_shown(window, cx);
            let terminals = self.terminals.clone();
            terminals.update(cx, |terminals, cx| terminals.focus(window, cx));
        }
        self.save_session(cx);
        cx.notify();
    }

    fn max_size(side: DockSide, window: &Window) -> f32 {
        let viewport = window.viewport_size();
        let available = match side {
            DockSide::Bottom => viewport.height,
            DockSide::Left | DockSide::Right => viewport.width,
        };
        (f32::from(available) * 0.6).max(MIN_SIZE)
    }

    fn resize_dock(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        let Some(side) = self.resizing else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.finish_resize(cx);
            return;
        }
        let viewport = window.viewport_size();
        let size = match side {
            DockSide::Left => event.position.x - STRIPE_WIDTH,
            DockSide::Right => {
                let stripe = if self.has_right_stripe() {
                    STRIPE_WIDTH
                } else {
                    px(0.)
                };
                viewport.width - stripe - event.position.x
            }
            DockSide::Bottom => {
                let status = if self.shows_status_bar(cx) {
                    STATUS_HEIGHT
                } else {
                    px(0.)
                };
                viewport.height - status - event.position.y
            }
        };
        let size = f32::from(size).clamp(MIN_SIZE, Self::max_size(side, window));
        self.layout.dock_mut(side).size = size;
        cx.notify();
    }

    fn finish_resize(&mut self, cx: &mut Context<Self>) {
        self.resizing = None;
        self.save_session(cx);
        cx.notify();
    }

    /// Copre la finestra durante il trascinamento, così il mouse non tocca altro.
    pub fn resize_overlay(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let side = self.resizing?;
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .cursor(resize_cursor(side))
                .on_mouse_move(
                    cx.listener(|this, event, window, cx| this.resize_dock(event, window, cx)),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.finish_resize(cx)),
                ),
        )
    }

    fn tool_button(&self, tool: &Tool, cx: &mut Context<Self>) -> Stateful<Div> {
        let colors = theme::colors(cx);
        let id = tool.id.clone();
        let (menu_id, before, side) = (id.clone(), id.clone(), tool.side);
        let selector = format!("tool-{id}");
        let open = self.is_tool_open(&id);
        let keys = commands::all(cx)
            .iter()
            .find(|command| {
                (command
                    .action
                    .as_any()
                    .downcast_ref::<commands::ToggleTool>())
                .is_some_and(|toggle| toggle.id == id)
            })
            .and_then(|command| commands::shortcut(command, cx));
        let name = match keys {
            Some(keys) => format!("{} ({keys})", tool.title),
            None => tool.title.clone(),
        };
        let dragged = DraggedTool {
            id: id.clone(),
            title: tool.title.clone(),
            icon: tool.icon.clone(),
        };
        div()
            .id(gpui::ElementId::Name(selector.clone().into()))
            .debug_selector(|| selector)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(30.))
            .rounded_md()
            .cursor_pointer()
            .when(open, |button| button.bg(colors.pressed()))
            .hover(move |button| button.bg(colors.hover))
            .tooltip(hint(name))
            .on_click(cx.listener(move |this, _, window, cx| this.toggle_tool(&id, window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.tool_menu(&menu_id, event.position, cx)
                }),
            )
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            .drag_over::<DraggedTool>(move |button, _, _, _| button.bg(colors.accent))
            .on_drop(cx.listener(move |this, dragged: &DraggedTool, window, cx| {
                cx.stop_propagation();
                this.move_tool(&dragged.id, side, Some(&before), window, cx)
            }))
            .child(icon(
                &tool.icon,
                18.,
                if open { colors.text } else { colors.muted },
            ))
    }

    /// Una fila di pulsanti. Lasciandoci sopra un pannello lo si sposta su quel lato.
    fn tool_group(&self, side: DockSide, cx: &mut Context<Self>) -> Div {
        let mut buttons = Vec::new();
        for tool in self.tools.iter().filter(|tool| tool.side == side) {
            buttons.push(self.tool_button(tool, cx));
        }
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .py_1()
            .on_drop(cx.listener(move |this, dragged: &DraggedTool, window, cx| {
                this.move_tool(&dragged.id, side, None, window, cx)
            }))
            .children(buttons)
    }

    /// Bordo sinistro: in alto i pannelli di sinistra, in fondo quelli in basso.
    pub fn left_stripe(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(STRIPE_WIDTH)
            .h_full()
            .bg(colors.panel)
            .border_r_1()
            .border_color(colors.border)
            .child(self.tool_group(DockSide::Left, cx).flex_1())
            .child(self.tool_group(DockSide::Bottom, cx))
    }

    pub fn right_stripe(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let colors = theme::colors(cx);
        self.has_right_stripe().then(|| {
            self.tool_group(DockSide::Right, cx)
                .flex_none()
                .w(STRIPE_WIDTH)
                .h_full()
                .bg(colors.panel)
                .border_l_1()
                .border_color(colors.border)
        })
    }

    /// Mentre si trascina un pannello, mostra dove si può lasciare.
    pub fn drop_zones(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !cx.has_active_drag() {
            return None;
        }
        let colors = theme::colors(cx);
        let zone = |side: DockSide| {
            let selector = match side {
                DockSide::Left => "drop-left",
                DockSide::Right => "drop-right",
                DockSide::Bottom => "drop-bottom",
            };
            div()
                .debug_selector(|| selector.into())
                .absolute()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .border_2()
                .border_color(colors.accent)
                .bg(gpui::Rgba {
                    a: 0.3,
                    ..colors.accent
                })
                .drag_over::<DraggedTool>(move |zone, _, _, _| zone.bg(colors.accent))
                .on_drop(cx.listener(move |this, dragged: &DraggedTool, window, cx| {
                    this.move_tool(&dragged.id, side, None, window, cx)
                }))
                .child(side_name(side))
        };
        let (left, right, bottom) = (
            zone(DockSide::Left),
            zone(DockSide::Right),
            zone(DockSide::Bottom),
        );
        Some(
            div()
                .absolute()
                .inset_0()
                .child(left.left_2().top_2().w(relative(0.24)).h(relative(0.6)))
                .child(right.right_2().top_2().w(relative(0.24)).h(relative(0.6)))
                .child(bottom.left_2().right_2().bottom_2().h(relative(0.3))),
        )
    }

    /// Il pannello aperto su un lato, con la maniglia per ridimensionarlo.
    pub fn dock(
        &self,
        side: DockSide,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let dock = self.layout.dock(side);
        let id = dock.open.as_ref()?;
        // Il plugin che offriva il pannello può non esserci più.
        let tool = self
            .tools
            .iter()
            .find(|tool| tool.id == *id && tool.side == side)?;
        let colors = theme::colors(cx);
        let size = px(dock.size.clamp(MIN_SIZE, Self::max_size(side, window)));
        let close_id = tool.id.clone();
        let dragged = DraggedTool {
            id: tool.id.clone(),
            title: tool.title.clone(),
            icon: tool.icon.clone(),
        };
        let content: AnyElement = match (&tool.panel, &self.tree) {
            _ if tool.id == RUN => self.console.clone().into_any_element(),
            _ if tool.id == DEBUG => {
                // Di lato c'è posto solo per una cosa sotto l'altra.
                let vertical = side != DockSide::Bottom;
                (self.debug_panel).update(cx, |panel, _| panel.vertical = vertical);
                self.debug_panel.clone().into_any_element()
            }
            _ if tool.id == TERMINAL => self.terminals.clone().into_any_element(),
            (Some((panel, _)), _) => panel.clone().into_any_element(),
            (None, Some((tree, _))) => tree.clone().into_any_element(),
            (None, None) => no_folder(cx).into_any_element(),
        };
        let handle = div()
            .absolute()
            .occlude()
            .cursor(resize_cursor(side))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.resizing = Some(side);
                    cx.notify();
                }),
            );
        let selector = match side {
            DockSide::Left => "resize-left",
            DockSide::Right => "resize-right",
            DockSide::Bottom => "resize-bottom",
        };
        let handle = handle.debug_selector(|| selector.into());
        Some(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_none()
                .bg(colors.panel)
                .border_color(colors.border)
                .map(|dock| match side {
                    DockSide::Left => dock.w(size).h_full().border_r_1(),
                    DockSide::Right => dock.w(size).h_full().border_l_1(),
                    DockSide::Bottom => dock.h(size).w_full().border_t_1(),
                })
                .child(
                    div()
                        .id("tool-header")
                        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .h(px(38.))
                        .pl_3()
                        .pr_2()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tool.title.clone())
                        .child(
                            icon_button("hide-tool", icons::MINIMIZE, colors.muted, 24., colors)
                                .tooltip(hint("Nascondi".into()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.toggle_tool(&close_id, window, cx)
                                })),
                        ),
                )
                .child(div().flex_1().min_h_0().child(content))
                .child(match side {
                    DockSide::Left => handle.top_0().bottom_0().right(px(-1.)).w(px(5.)),
                    DockSide::Right => handle.top_0().bottom_0().left(px(-1.)).w(px(5.)),
                    DockSide::Bottom => handle.left_0().right_0().top(px(-1.)).h(px(5.)),
                }),
        )
    }
}

fn side_name(side: DockSide) -> &'static str {
    match side {
        DockSide::Left => "a sinistra",
        DockSide::Right => "a destra",
        DockSide::Bottom => "in basso",
    }
}

fn no_folder(cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let colors = theme::colors(cx);
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap_2()
        .px_3()
        .py_2()
        .child(
            div()
                .text_color(colors.muted)
                .child("Nessun progetto aperto"),
        )
        .child(
            button("new-project", "Nuovo progetto…", colors)
                .debug_selector(|| "new-project".into())
                .on_click(|_, window, cx| window.dispatch_action(Box::new(NewProject), cx)),
        )
        .child(
            button("open-folder", "Apri progetto…", colors)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFolder), cx)),
        )
}

fn resize_cursor(side: DockSide) -> CursorStyle {
    match side {
        DockSide::Left | DockSide::Right => CursorStyle::ResizeLeftRight,
        DockSide::Bottom => CursorStyle::ResizeUpDown,
    }
}
