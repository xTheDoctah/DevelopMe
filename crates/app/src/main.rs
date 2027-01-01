// Senza questo, su Windows si aprirebbe anche una console.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod archive;
mod attach;
#[cfg(test)]
mod breakpoint_tests;
mod breakpoints;
mod browser;
mod chat_view;
mod clone_project;
mod commands;
mod compare;
mod completion;
mod confirm;
mod console;
mod context_menu;
mod creation;
mod dap;
mod debug_actions;
mod debug_adapter;
mod debug_menus;
mod debug_panel;
mod debug_server;
mod debug_session;
#[cfg(test)]
mod debug_start_tests;
mod debug_terminal;
#[cfg(test)]
mod debug_tests;
mod debuggable;
mod detect;
mod dev_server;
#[cfg(test)]
mod diagnostic_tests;
mod diff;
mod docks;
mod dropdown;
mod editor;
mod editor_element;
mod external_plugins;
#[cfg(test)]
mod external_tests;
mod file_tree;
mod find_bar;
mod format_actions;
#[cfg(all(test, unix))]
mod format_tests;
mod formatter;
mod frame;
mod framed;
mod generators;
mod history_actions;
mod icons;
mod initializr;
mod java_debug;
mod java_eval;
mod java_launch;
mod java_template;
#[cfg(all(test, unix))]
mod java_tests;
mod java_values;
mod java_vm;
mod jdwp;
mod js_debug;
mod language_server;
#[cfg(test)]
mod language_tests;
mod languages;
mod local_history;
mod lsp;
mod menu_bar;
mod merge_view;
mod new_project;
mod new_project_form;
#[cfg(test)]
mod new_project_tests;
mod palette;
mod panel_view;
mod plugin_actions;
mod process;
mod project;
mod project_actions;
mod project_search;
mod run;
mod run_settings;
mod sdk;
mod sdk_actions;
mod sdk_catalog;
mod sdk_dialog;
mod sdk_page;
mod sdk_store;
#[cfg(test)]
mod sdk_tests;
mod search_input;
mod search_panel;
#[cfg(test)]
mod search_tests;
mod settings;
mod settings_view;
mod shell;
mod start_screen;
#[cfg(test)]
mod start_tests;
mod templates;
mod terminal;
mod terminal_element;
mod terminal_keys;
mod terminal_panel;
#[cfg(test)]
mod tests;
mod text_prompt;
mod theme;
mod updater;
mod user_templates;
mod watches;
mod widgets;
mod workspace;

use std::{borrow::Cow, path::PathBuf};

use developme_plugin_api::{Plugin, PluginHost};
use developme_plugin_claude::Claude;
use developme_plugin_docker::Docker;
use developme_plugin_git::Git;
use developme_plugin_local_model::LocalModel;
use developme_plugin_never_lost_again::NeverLostAgain;
use developme_plugin_text_tools::TextTools;
use gpui::{App, Bounds, WindowBounds, WindowDecorations, WindowOptions, prelude::*, px, size};

use settings::Settings;
use workspace::Workspace;

fn main() {
    let path = std::env::args_os().nth(1).map(PathBuf::from);
    // Serve anche all'aggiornamento, per provare che la nuova versione si avvii.
    if path
        .as_ref()
        .is_some_and(|path| path.as_os_str() == "--version")
    {
        println!("Fucina {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    gpui_platform::application().run(move |cx: &mut App| {
        confirm::init(cx);
        let font = include_bytes!("../assets/JetBrainsMono-Regular.otf");
        if let Err(error) = cx.text_system().add_fonts(vec![Cow::Borrowed(font)]) {
            eprintln!("Font incluso non caricato: {error:#}");
        }
        let mut settings = Settings::load(settings::default_directory(), cx);
        let mut plugins = plugins(&mut settings);
        cx.set_global(settings);
        external_plugins::start(&mut plugins, cx);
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
                size(px(1200.), px(800.)),
                cx,
            ))),
            window_min_size: Some(size(px(360.), px(240.))),
            window_decorations: Some(WindowDecorations::Server),
            app_id: Some("fucina".into()),
            ..Default::default()
        };
        let opening = cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                let mut workspace = Workspace::new(path, plugins, window, cx);
                workspace.watch_updates(window, cx);
                workspace.sdks.detect_system_node();
                workspace
            })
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

/// I plugin inclusi. Quelli installati dall'utente li aggiunge [`external_plugins::start`].
fn plugins(settings: &mut Settings) -> PluginHost {
    let mut host = PluginHost::default();
    let included: [Box<dyn Plugin>; 6] = [
        Box::new(Git::default()),
        Box::new(Docker::default()),
        Box::new(Claude::default()),
        Box::new(LocalModel::default()),
        Box::new(NeverLostAgain::default()),
        Box::new(TextTools),
    ];
    for mut plugin in included {
        let manifest = plugin.manifest();
        let disabled = settings
            .preferences()
            .disabled_plugins
            .contains(&manifest.id);
        if let Some(memory) = settings.preferences().plugin_settings.get(&manifest.id) {
            plugin.restore(memory);
        }
        settings.plugins.push((manifest.id, manifest.name));
        if disabled {
            continue;
        }
        if let Err(error) = host.register(plugin) {
            eprintln!("{error}");
        }
    }
    host
}
