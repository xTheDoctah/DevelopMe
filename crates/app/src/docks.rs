//! Pannelli agganciati ai bordi della finestra, uno alla volta per lato.

use developme_plugin_api::DockSide;
use gpui::{
    AnyElement, Context, CursorStyle, Entity, MouseButton, MouseMoveEvent, Pixels, Subscription,
    Window, div, prelude::*, px,
};
use serde::{Deserialize, Serialize};

use crate::{commands::OpenFolder, panel_view::PanelView, theme, workspace::Workspace};

pub const PROJECT: &str = "project";
const STRIPE_WIDTH: Pixels = px(72.);
const STATUS_HEIGHT: Pixels = px(26.);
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

pub struct Tool {
    /// `project`, oppure `plugin.pannello`.
    pub id: String,
    pub title: String,
    pub side: DockSide,
    /// Assente per il pannello del progetto, che ha una vista propria.
    pub panel: Option<(Entity<PanelView>, Subscription)>,
}

impl Workspace {
    pub fn is_tool_open(&self, id: &str) -> bool {
        self.tools
            .iter()
            .any(|tool| tool.id == id && self.layout.dock(tool.side).open.as_deref() == Some(id))
    }

    pub fn toggle_tool(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_tool_open(id) {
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
        self.close_overlays(window, cx);
        self.layout.dock_mut(side).open = Some(id.to_owned());
        if let Some(panel) = panel {
            panel.update(cx, |panel, cx| panel.focus_input(window, cx));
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
            DockSide::Right => viewport.width - event.position.x,
            DockSide::Bottom => viewport.height - STATUS_HEIGHT - event.position.y,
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

    /// Pulsanti dei pannelli, sul bordo sinistro.
    pub fn tool_stripe(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        let buttons = self.tools.iter().enumerate().map(|(index, tool)| {
            let id = tool.id.clone();
            let selector = format!("tool-{id}");
            let open = self.is_tool_open(&id);
            div()
                .id(("tool", index))
                .debug_selector(|| selector)
                .py_2()
                .rounded_md()
                .flex()
                .justify_center()
                .text_size(px(11.5))
                .cursor_pointer()
                .text_color(if open { colors.text } else { colors.muted })
                .when(open, |button| button.bg(colors.selection))
                .hover(move |button| button.bg(colors.hover))
                .on_click(cx.listener(move |this, _, window, cx| this.toggle_tool(&id, window, cx)))
                .child(tool.title.clone())
        });
        let buttons: Vec<_> = buttons.collect();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .p_1()
            .w(STRIPE_WIDTH)
            .h_full()
            .bg(colors.panel)
            .border_r_1()
            .border_color(colors.border)
            .children(buttons)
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
        let content: AnyElement = match (&tool.panel, &self.tree) {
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
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .h(px(32.))
                        .pl_3()
                        .pr_1()
                        .text_color(colors.muted)
                        .child(tool.title.clone())
                        .child(
                            div()
                                .id("hide-tool")
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(22.))
                                .rounded_sm()
                                .cursor_pointer()
                                .hover(move |button| button.bg(colors.hover))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.toggle_tool(&close_id, window, cx)
                                }))
                                .child("–"),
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
                .child("Nessuna cartella aperta"),
        )
        .child(
            div()
                .id("open-folder")
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(colors.border)
                .cursor_pointer()
                .hover(move |button| button.bg(colors.hover))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFolder), cx))
                .child("Apri cartella…"),
        )
}

fn resize_cursor(side: DockSide) -> CursorStyle {
    match side {
        DockSide::Left | DockSide::Right => CursorStyle::ResizeLeftRight,
        DockSide::Bottom => CursorStyle::ResizeUpDown,
    }
}
