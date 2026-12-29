//! I comandi del debug, e ciò che la sessione cambia nell'editor.

use std::path::Path;

use gpui::{Context, Div, Entity, Window, prelude::*};

use crate::{
    commands::{
        DebugConfigurationNamed, DebugSelected, EditRunConfigurations, Pause, Resume, StepInto,
        StepOut, StepOver,
    },
    debug_adapter::{self, Absent},
    debug_session::{DebugEvent, Debugger, State},
    dev_server::Address,
    docks::{DEBUG, TERMINAL},
    js_debug, run,
    workspace::{CURRENT_FILE, Workspace},
};

const HOW: &str = "in Esegui, Modifica configurazioni, scegli Python, Programma nativo, Java, \
                   Node o Browser alla voce Debug";

impl Workspace {
    /// Falso se il comando ora non avrebbe effetto.
    pub fn is_available(&self, command: &str, cx: &gpui::App) -> bool {
        let state = self.debugger.read(cx).state();
        match command {
            "run.debug" | "run.attach" => state == State::Idle,
            "run.pause" => state == State::Running,
            "run.stop" => state != State::Idle || self.console.read(cx).is_running(),
            "run.resume" | "run.step-over" | "run.step-into" | "run.step-out" => {
                // Nei confronti F7 va alla modifica successiva.
                state == State::Stopped && self.compare.is_none() && self.merge.is_none()
            }
            _ => true,
        }
    }

    /// Solo i comandi attivi: i tasti degli altri restano a chi ha il cursore.
    pub fn debug_actions(&self, root: Div, cx: &mut Context<Self>) -> Div {
        let can = |command: &str| self.is_available(command, cx);
        let (start, pause, step) = (can("run.debug"), can("run.pause"), can("run.resume"));
        let root = self.debug_menu_actions(root, cx);
        root.when(start, |root| {
            root.on_action(cx.listener(Self::debug_selected))
                .on_action(
                    cx.listener(|this, action: &DebugConfigurationNamed, window, cx| {
                        this.selected_run = Some(action.name.clone());
                        this.debug_selected(&DebugSelected, window, cx)
                    }),
                )
                .on_action(cx.listener(Self::choose_process))
                .on_action(cx.listener(Self::attach_process))
        })
        .when(pause, |root| {
            root.on_action(cx.listener(|this, _: &Pause, _, cx| {
                this.debugger.update(cx, |debugger, cx| debugger.pause(cx))
            }))
        })
        .when(step, |root| {
            root.on_action(cx.listener(|this, _: &Resume, _, cx| this.step("continue", cx)))
                .on_action(cx.listener(|this, _: &StepOver, _, cx| this.step("next", cx)))
                .on_action(cx.listener(|this, _: &StepInto, _, cx| this.step("stepIn", cx)))
                .on_action(cx.listener(|this, _: &StepOut, _, cx| this.step("stepOut", cx)))
        })
    }

    fn step(&mut self, command: &'static str, cx: &mut Context<Self>) {
        (self.debugger).update(cx, |debugger, cx| debugger.resume(command, cx));
    }

    pub fn debug_selected(
        &mut self,
        _: &DebugSelected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_available("run.debug", cx) {
            return;
        }
        let Some(root) = self.project(cx) else {
            self.show("Apri prima un progetto", true, cx);
            return;
        };
        // Le righe dei breakpoint devono essere quelle dei file che si eseguono.
        self.save_quietly(window, cx);
        let mut selected = self.selected_configuration().cloned();
        if self.runs_current_file() {
            let file = self.current_file(cx);
            let named = self.selected_run.as_deref() == Some(CURRENT_FILE);
            if named && file.as_ref().is_none_or(|file| file.debug.is_none()) {
                let text = "Il debug di questo file ha bisogno di una configurazione";
                self.show(format!("{text}: {HOW}"), true, cx);
                return;
            }
            selected = file.filter(|file| file.debug.is_some());
        }
        let Some(configuration) = selected else {
            self.edit_configurations(&EditRunConfigurations, window, cx);
            let text = format!("Il debug parte da una configurazione: {HOW}");
            self.show(text, true, cx);
            return;
        };
        if !self.runs_current_file() {
            self.selected_run = Some(configuration.name.clone());
        }
        let debug = configuration.debug.as_ref();
        if debug.is_some_and(|debug| run::needs_js_debug(&debug.adapter))
            && js_debug::server(&self.sdks.js_debug).is_none()
        {
            self.offer_js_debug(window, cx);
            return;
        }
        if configuration.debug.is_some() {
            self.open_tool(DEBUG, window, cx);
        }
        let page = debug.filter(|debug| debug.adapter == run::BROWSER);
        let page = page.map(|debug| {
            let address = Address::parse(&debug.program);
            (address, configuration.clone(), root.clone())
        });
        let (sdks, folders) = (self.sdks.clone(), self.formatters.clone());
        let find = move || {
            let found = debug_adapter::find(&root, &configuration, &sdks, &folders);
            found.map_err(|absent| match absent {
                Absent::NotConfigured => {
                    let name = &configuration.name;
                    format!("«{name}» non è configurata per il debug: {HOW}")
                }
                Absent::Failed(error) => format!("Debug non avviato: {error}"),
            })
        };
        if let Some((address, configuration, root)) = page {
            self.debug_page(address, find, configuration, root, window, cx);
            return;
        }
        (self.debugger).update(cx, |debugger, cx| debugger.start(find, cx));
    }

    /// Prima il debug, poi i programmi del pannello Esecuzione.
    pub fn stop_run(&mut self, cx: &mut Context<Self>) {
        if self.debugger.read(cx).state() != State::Idle {
            self.stop_debugging(cx);
            return;
        }
        (self.console).update(cx, |console, cx| console.stop_current(cx));
    }

    pub fn stop_debugging(&mut self, cx: &mut Context<Self>) {
        (self.debugger).update(cx, |debugger, cx| debugger.stop(cx));
    }

    pub fn debug_event(
        &mut self,
        _: &Entity<Debugger>,
        event: &DebugEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DebugEvent::Moved => {
                let place = self.debugger.read(cx).location().cloned();
                if let Some((path, line)) = place {
                    self.reveal(&path, line, window, cx);
                }
                self.update_execution_line(cx);
            }
            DebugEvent::Refused(error) => self.show(error.clone(), true, cx),
            DebugEvent::Terminal(wanted) => self.open_debug_terminal(wanted, window, cx),
            DebugEvent::Ended(error) => {
                self.end_dev_server(cx);
                (self.terminals).update(cx, |terminals, cx| terminals.end_programs(cx));
                // Il programma può aver cambiato dei file.
                self.refresh_tree(cx);
                self.reload_files(window, cx);
                if let Some(error) = error {
                    self.show(error.clone(), true, cx);
                }
            }
            DebugEvent::Started | DebugEvent::Output(_) => {}
        }
    }

    /// Porta in vista una riga, anche di un file non aperto.
    pub fn reveal(
        &mut self,
        path: &Path,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let covered = self.palette.is_some()
            || self.settings.is_some()
            || self.prompt.is_some()
            || self.run_settings.is_some()
            || self.new_project.is_some()
            || self.downloading.is_some()
            || self.compare.is_some()
            || self.merge.is_some()
            || self.clone.is_some();
        // Il terminale del programma può aver preso il posto dello stack e delle variabili.
        if !covered && self.is_tool_open(TERMINAL) && !self.is_tool_open(DEBUG) {
            self.open_tool(DEBUG, window, cx);
        }
        // Chi sta scrivendo in una finestra sopra l'editor non deve finire nel codice.
        let focused = window.focused(cx).filter(|_| covered);
        self.open_path(path, false, window, cx);
        if let Some(focused) = focused {
            window.focus(&focused, cx);
        }
        let opened = self.tab_with_path(path, cx);
        let editor = self.editor().clone();
        // Se il file non si apre, resta la scheda di prima.
        if opened.is_none_or(|index| self.all_editors()[index] != editor) {
            return;
        }
        editor.update(cx, |editor, cx| {
            let line = line.min(editor.document.line_count() - 1);
            let start = editor.document.line_start(line);
            editor.select(start..start, window, cx);
        });
    }

    /// Evidenzia la riga su cui è fermo il programma, e solo quella.
    pub fn update_execution_line(&mut self, cx: &mut Context<Self>) {
        let place = self.debugger.read(cx).location().cloned();
        let tab = (place.as_ref()).and_then(|(path, _)| self.tab_with_path(path, cx));
        let line = place.map(|(_, line)| line);
        for (index, editor) in self.all_editors().into_iter().enumerate() {
            let line = line.filter(|_| tab == Some(index));
            if editor.read(cx).execution_line != line {
                editor.update(cx, |editor, cx| editor.set_execution_line(line, cx));
            }
        }
    }
}
