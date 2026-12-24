// Senza questo, su Windows si aprirebbe anche una console.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod docks;
mod editor;
mod editor_element;
mod file_tree;
mod frame;
mod menu_bar;
mod palette;
mod panel_view;
mod process;
mod settings;
mod settings_view;
#[cfg(test)]
mod tests;
mod text_prompt;
mod theme;
mod workspace;

use std::path::PathBuf;

use developme_plugin_api::{Plugin, PluginHost};
use developme_plugin_git::Git;
use developme_plugin_text_tools::TextTools;
use gpui::{App, Bounds, WindowBounds, WindowDecorations, WindowOptions, prelude::*, px, size};

use settings::Settings;
use workspace::Workspace;

fn main() {
    let path = std::env::args_os().nth(1).map(PathBuf::from);
    gpui_platform::application().run(move |cx: &mut App| {
        let settings = Settings::load(settings::default_directory(), cx);
        cx.set_global(settings);
        let plugins = plugins();
        commands::init(&plugins, cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1000.), px(700.)),
                cx,
            ))),
            window_min_size: Some(size(px(360.), px(240.))),
            window_decorations: Some(WindowDecorations::Server),
            app_id: Some("developme".into()),
            ..Default::default()
        };
        let opening = cx.open_window(options, move |window, cx| {
            cx.new(|cx| Workspace::new(path, plugins, window, cx))
        });
        cx.spawn(async move |_| {
            if let Err(error) = opening.await {
                // Senza finestra il processo resterebbe vivo e invisibile.
                eprintln!("Impossibile aprire la finestra: {error:#}");
                std::process::exit(1);
            }
        })
        .detach();
        cx.activate(true);
    });
}

/// I plugin inclusi. Un caricatore esterno (per esempio WASM) si aggancia qui.
fn plugins() -> PluginHost {
    let mut host = PluginHost::default();
    let included: [Box<dyn Plugin>; 2] = [Box::new(Git::default()), Box::new(TextTools)];
    for plugin in included {
        if let Err(error) = host.register(plugin) {
            eprintln!("{error}");
        }
    }
    host
}
