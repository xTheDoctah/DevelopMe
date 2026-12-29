//! Barra dei menu dentro la finestra. Su macOS c'è già quella di sistema.

use gpui::{
    App, Context, MouseButton, NoAction, Pixels, Window, anchored, div, point, prelude::*, px,
};

use crate::{commands, context_menu::MenuItem, frame, theme, widgets::popup, workspace::Workspace};

pub const HEIGHT: Pixels = px(40.);
const LEFT: Pixels = px(6.);
/// Il menu che raccoglie quelli che non ci stanno.
const MORE: &str = "»";

/// Qui i pulsanti della finestra non ci starebbero: si tolgono quelli che hanno anche una
/// voce nei menu, cioè la ricerca e la matita delle configurazioni.
pub fn is_narrow(window: &Window) -> bool {
    window.viewport_size().width < px(440.)
}

/// Stima per caratteri: serve a mettere ogni menu sotto il suo titolo.
fn title_width(title: &str) -> Pixels {
    px(26. + 7.5 * title.chars().count() as f32)
}

/// Quanti menu mostrare per intero: tutti, o quelli che lasciano posto a [`MORE`].
fn visible(titles: &[&str], available: Pixels) -> usize {
    let fitting = |available: Pixels| {
        let mut right = LEFT;
        let widths = titles.iter().map(|title| title_width(title));
        widths
            .take_while(|width| {
                right += *width;
                right <= available
            })
            .count()
    };
    match fitting(available) {
        all if all == titles.len() => all,
        _ => fitting(available - title_width(MORE)),
    }
}

impl Workspace {
    /// I menu della barra, con le voci. Quelli che non ci stanno finiscono in [`MORE`],
    /// ciascuno sotto il suo nome.
    fn bar_menus(&self, window: &Window, cx: &App) -> Vec<(String, Vec<Option<MenuItem>>)> {
        // Il resto della barra: progetto, ricerca e impostazioni, poi esecuzione e cornice.
        let mut reserved = px(120. + 76.);
        if self.tree.is_some() {
            reserved += px(190.);
        }
        if frame::needs_frame(window) {
            reserved += px(150.);
        }
        let menus = commands::menus(cx);
        let titles: Vec<_> = menus.iter().map(|(title, _)| title.as_str()).collect();
        let visible = visible(&titles, window.viewport_size().width - reserved);
        let mut menus: Vec<_> = menus
            .into_iter()
            .map(|(title, commands)| {
                let items = commands.into_iter();
                let items = items.map(|command| {
                    let command = command?;
                    let enabled = self.is_available(&command.id, cx);
                    MenuItem::command(command, cx).map(|item| item.enabled(enabled))
                });
                (title, items.collect::<Vec<_>>())
            })
            .collect();
        let mut more = Vec::new();
        for (title, items) in menus.split_off(visible) {
            if !more.is_empty() {
                more.push(None);
            }
            let id = format!("title-{title}");
            more.push(MenuItem::new(&id, title, NoAction {}).map(|item| item.enabled(false)));
            more.extend(items);
        }
        if !more.is_empty() {
            menus.push((MORE.into(), more));
        }
        menus
    }

    pub fn menu_titles(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        let titles: Vec<_> = self
            .bar_menus(window, cx)
            .into_iter()
            .map(|(title, _)| title)
            .collect();
        div()
            .flex()
            .flex_none()
            .pl(LEFT)
            .children(titles.into_iter().enumerate().map(|(index, title)| {
                let open = self.open_menu == Some(index);
                let selector = format!("menu-{title}");
                div()
                    .id(("menu", index))
                    .debug_selector(|| selector)
                    .w(title_width(&title))
                    .h(px(26.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .when(open, |button| button.bg(colors.pressed()))
                    .hover(move |button| button.bg(colors.pressed()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.open_menu = (!open).then_some(index);
                            this.submenu = None;
                            cx.notify();
                        }),
                    )
                    // Con un menu aperto basta passare sopra gli altri titoli.
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.open_menu.is_some_and(|current| current != index) {
                            this.open_menu = Some(index);
                            this.submenu = None;
                            cx.notify();
                        }
                    }))
                    .child(title)
            }))
    }

    /// Il menu aperto, da disegnare sopra al resto.
    pub fn menu_dropdown(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let index = self.open_menu?;
        let colors = theme::colors(cx);
        let mut menus = self.bar_menus(window, cx);
        let left = menus
            .iter()
            .take(index)
            .fold(LEFT, |left, (title, _)| left + title_width(title));
        let (_, items) = (index < menus.len()).then(|| menus.swap_remove(index))?;
        let rows = self.menu_rows(items, window, cx);
        let viewport = window.viewport_size();
        Some(
            div()
                .absolute()
                .top(HEIGHT)
                .left_0()
                .right_0()
                .bottom_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.open_menu = None;
                        this.submenu = None;
                        cx.notify();
                    }),
                )
                .child(
                    // Vicino al bordo destro si sposta per restare nella finestra.
                    anchored()
                        .position(point(left, HEIGHT))
                        .snap_to_window()
                        .child(
                            popup(colors)
                                .id("menu-dropdown")
                                .debug_selector(|| "menu-dropdown".into())
                                .max_w(viewport.width)
                                .max_h(viewport.height - HEIGHT)
                                .overflow_y_scroll()
                                .min_w(px(250.))
                                .p(px(6.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .children(rows),
                        ),
                ),
        )
    }
}
