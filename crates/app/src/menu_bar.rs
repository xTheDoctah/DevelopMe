//! Barra dei menu dentro la finestra. Su macOS c'è già quella di sistema.

use gpui::{Context, MouseButton, Pixels, Window, div, prelude::*, px};

use crate::{commands, theme, widgets::popup, workspace::Workspace};

pub const HEIGHT: Pixels = px(40.);
const LEFT: Pixels = px(6.);

/// Stima per caratteri: serve a mettere ogni menu sotto il suo titolo.
fn title_width(title: &str) -> Pixels {
    px(26. + 7.5 * title.chars().count() as f32)
}

impl Workspace {
    pub fn menu_titles(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let titles: Vec<_> = commands::menus(cx)
            .into_iter()
            .map(|(title, _)| title)
            .collect();
        div().flex().min_w_0().overflow_hidden().pl(LEFT).children(
            titles.into_iter().enumerate().map(|(index, title)| {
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
                            cx.notify();
                        }),
                    )
                    // Con un menu aperto basta passare sopra gli altri titoli.
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.open_menu.is_some_and(|current| current != index) {
                            this.open_menu = Some(index);
                            cx.notify();
                        }
                    }))
                    .child(title)
            }),
        )
    }

    /// Il menu aperto, da disegnare sopra al resto.
    pub fn menu_dropdown(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let index = self.open_menu?;
        let colors = theme::colors(cx);
        let mut menus = commands::menus(cx);
        let left = menus
            .iter()
            .take(index)
            .fold(LEFT, |left, (title, _)| left + title_width(title));
        let (_, commands) = (index < menus.len()).then(|| menus.swap_remove(index))?;
        let items: Vec<_> = commands
            .into_iter()
            .map(|command| {
                command.map(|command| {
                    let keys = commands::shortcut(command, cx);
                    (
                        command.id.clone(),
                        command.title.clone(),
                        keys,
                        command.action.boxed_clone(),
                    )
                })
            })
            .collect();
        let rows = items.into_iter().map(|item| {
            let Some((id, title, keys, action)) = item else {
                return div()
                    .my_1()
                    .h(px(1.))
                    .bg(colors.outline())
                    .into_any_element();
            };
            let selector = format!("item-{id}");
            div()
                .id(id)
                .debug_selector(|| selector)
                .flex()
                .justify_between()
                .gap_8()
                .px_3()
                .py_1()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(move |row| row.bg(colors.selection))
                .on_click(cx.listener(move |this, _, window: &mut Window, cx| {
                    this.open_menu = None;
                    cx.notify();
                    window.dispatch_action(action.boxed_clone(), cx);
                }))
                .child(title)
                .child(
                    div()
                        .text_color(colors.muted)
                        .child(keys.unwrap_or_default()),
                )
                .into_any_element()
        });
        let rows: Vec<_> = rows.collect();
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
                        cx.notify();
                    }),
                )
                .child(
                    popup(colors)
                        .absolute()
                        .top_0()
                        .left(left)
                        .min_w(px(250.))
                        .p(px(6.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .children(rows),
                ),
        )
    }
}
