//! Contenuto della finestra: progetto, schede, file, plugin e barra di stato.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use developme_core::{Document, TextEdit, write_file};
use developme_plugin_api::{
    Action as PluginAction, Choice, DockSide, DocumentSnapshot, Event, FileMark, PanelEvent,
    PluginHost, Process, ProcessOutput, Response,
};
use gpui::{
    AnyWindowHandle, App, Context, Entity, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    MouseButton, MouseDownEvent, PathPromptOptions, PromptButton, PromptLevel, Rgba, SharedString,
    Subscription, Task, WeakEntity, Window, div, linear_color_stop, linear_gradient, prelude::*,
    px, rgba,
};

use crate::{
    breakpoints::{Breakpoints, BreakpointsEdited},
    clone_project::CloneView,
    commands::{self, *},
    compare::CompareView,
    completion,
    console::{ConsoleFinished, ConsoleSpec, ConsoleView},
    context_menu::ContextMenu,
    debug_panel::DebugPanel,
    debug_session::Debugger,
    detect,
    docks::{DEBUG, Layout, PROJECT, RUN, STATUS_HEIGHT, TERMINAL, Tool, hint},
    editor::Editor,
    file_tree::{FileTree, FileTreeEvent, project_files},
    find_bar::FindBar,
    formatter, frame,
    icons::{self, icon},
    js_debug,
    languages::Languages,
    local_history::{LocalHistory, MAX_FILE},
    menu_bar,
    merge_view::MergeView,
    new_project::NewProject as NewProjectView,
    palette::{Palette, PaletteEvent, PaletteItem},
    panel_view::PanelView,
    process::{self, Conversation, LineEvent},
    project::{self, ProjectFile},
    run::{self, RunConfiguration},
    run_settings::{RunSettings, RunSettingsEvent},
    sdk::Sdks,
    sdk_actions::Downloading,
    sdk_page::SdkPage,
    search_panel::SearchPanel,
    settings::{Session, Settings},
    settings_view::{SettingsClosed, SettingsView},
    start_screen::StartScreen,
    terminal_panel::TerminalPanel,
    text_prompt::{TextPrompt, TextPromptEvent},
    theme,
    updater::Updater,
    watches::WatchesEdited,
    widgets::icon_button,
};

/// La voce che esegue il file aperto, qualunque sia.
pub const CURRENT_FILE: &str = "File corrente";

struct Message {
    text: SharedString,
    is_error: bool,
    /// Fa sparire il messaggio. Gli errori restano fino al messaggio successivo.
    _expiry: Option<Task<()>>,
}

struct Tab {
    editor: Entity<Editor>,
    _changed: Subscription,
    /// Il salvataggio automatico è fallito: non riprova finché non si salva a mano.
    autosave_failed: bool,
}

pub struct Workspace {
    /// Mai vuoto: chiusa l'ultima scheda, se ne apre una nuova.
    tabs: Vec<Tab>,
    active: usize,
    pub tree: Option<(Entity<FileTree>, Subscription)>,
    pub tools: Vec<Tool>,
    pub layout: Layout,
    /// Il lato di cui si sta trascinando il bordo.
    pub resizing: Option<DockSide>,
    pub open_menu: Option<usize>,
    /// I progetti recenti, se il loro sottomenu è aperto.
    pub submenu: Option<Vec<PathBuf>>,
    pub context_menu: Option<ContextMenu>,
    pub palette: Option<(Entity<Palette>, Subscription)>,
    pub settings: Option<(Entity<SettingsView>, Subscription)>,
    pub prompt: Option<(Entity<TextPrompt>, Subscription)>,
    pub run_settings: Option<(Entity<RunSettings>, Subscription)>,
    /// Finché crea si chiude solo da sé.
    pub new_project: Option<(Entity<NewProjectView>, Subscription)>,
    /// Finché scarica si chiude solo da sé.
    pub clone: Option<(Entity<CloneView>, Subscription)>,
    /// Presente finché copre l'editor: senza progetto e senza file aperti.
    pub start: Option<StartScreen>,
    pub compare: Option<(Entity<CompareView>, Subscription)>,
    /// Si chiude solo da sé, per non perdere le scelte già fatte.
    pub merge: Option<(Entity<MergeView>, Subscription)>,
    pub console: Entity<ConsoleView>,
    _console_finished: Subscription,
    pub debugger: Entity<Debugger>,
    /// L'avvio nel pannello Esecuzione da fermare con il debug.
    pub dev_server: Option<u64>,
    pub debug_panel: Entity<DebugPanel>,
    _debugger_events: [Subscription; 2],
    _watches_edited: Subscription,
    /// La barra di ricerca sopra l'editor.
    pub find: FindBar,
    /// La ricerca in tutto il progetto.
    pub search: Entity<SearchPanel>,
    /// La finestra che la mostra. Può essere già stata chiusa.
    pub search_window: Option<AnyWindowHandle>,
    pub opening_search: Option<Task<()>>,
    _search_events: Subscription,
    pub terminals: Entity<TerminalPanel>,
    _terminal_events: Subscription,
    /// Le configurazioni salvate, poi quelle riconosciute dal progetto.
    configurations: Vec<RunConfiguration>,
    pub selected_run: Option<String>,
    /// Il nome scritto in `.devme`.
    project_name: Option<String>,
    pub sdks: Sdks,
    /// Le cartelle in cui cercare i formattatori.
    pub formatters: Vec<PathBuf>,
    pub downloading: Option<Downloading>,
    /// I server che analizzano il codice.
    pub languages: Languages,
    pub updater: Updater,
    pub breakpoints: Entity<Breakpoints>,
    _breakpoints_edited: Subscription,
    pub plugins: PluginHost,
    /// I programmi con cui dialogano i plugin, per plugin e `callback`.
    pub conversations: BTreeMap<(String, String), (Conversation, Task<()>)>,
    pub history: LocalHistory,
    /// Testi fissi nella barra di stato, per plugin.
    pub plugin_status: BTreeMap<String, String>,
    pub file_marks: BTreeMap<String, Vec<FileMark>>,
    message: Option<Message>,
    /// Riparte a ogni modifica.
    autosave_timer: Option<Task<()>>,
    /// Riparte a ogni carattere scritto.
    typing_timer: Option<Task<()>>,
    /// L'editor e la sua versione per cui si è chiesto un testo da proporre.
    suggesting: Option<(gpui::EntityId, u64)>,
    /// Una finestra di dialogo è aperta: non aprirne altre.
    pub prompting: bool,
    title: String,
    /// Falso se l'editor è stato avviato su un singolo file: non deve sostituire
    /// il progetto da riaprire.
    keeps_session: bool,
    _activation: Subscription,
}

impl Workspace {
    pub fn new(
        path: Option<PathBuf>,
        plugins: PluginHost,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let workspace = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            workspace
                .update(cx, |this, cx| {
                    if this.tabs.iter().all(|tab| !is_modified(&tab.editor, cx)) {
                        return true;
                    }
                    this.close_window(window, cx);
                    false
                })
                .unwrap_or(true)
        });
        // Altri programmi possono aver creato o tolto file nel frattempo.
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh_all(window, cx);
            } else {
                this.autosave(window, cx);
            }
        });

        cx.on_app_quit(|this, _| {
            this.conversations.clear();
            this.languages.stop();
            async {}
        })
        .detach();

        // Da sola la finestra di ricerca terrebbe vivo il programma.
        cx.on_release(|this, cx| this.remove_search_window(cx))
            .detach();

        let history = LocalHistory::new(cx.global::<Settings>().history_directory());
        cx.background_executor()
            .spawn({
                let history = history.clone();
                async move { history.prune() }
            })
            .detach();

        let mut tools = vec![Tool {
            id: PROJECT.into(),
            title: "Progetto".into(),
            icon: icons::PROJECT.into(),
            side: DockSide::Left,
            panel: None,
        }];
        for (manifest, panel) in plugins.panels() {
            tools.push(Self::plugin_tool(manifest, panel, window, cx));
        }

        tools.push(Tool {
            id: RUN.into(),
            title: "Esecuzione".into(),
            icon: icons::PLAY.into(),
            side: DockSide::Bottom,
            panel: None,
        });
        tools.push(Tool {
            id: DEBUG.into(),
            title: "Debug".into(),
            icon: icons::DEBUG.into(),
            side: DockSide::Bottom,
            panel: None,
        });
        tools.push(Tool {
            id: TERMINAL.into(),
            title: "Terminale".into(),
            icon: icons::TERMINAL.into(),
            side: DockSide::Bottom,
            panel: None,
        });
        let terminals = cx.new(TerminalPanel::new);
        let terminal_events = cx.subscribe_in(&terminals, window, Self::terminal_event);
        let search = cx.new(SearchPanel::new);
        let search_events = cx.subscribe_in(&search, window, Self::search_event);
        let console = cx.new(ConsoleView::new);
        let console_finished = cx.subscribe_in(&console, window, Self::console_finished);
        let breakpoints = cx.new(|_| Breakpoints::default());
        let breakpoints_edited = cx
            .subscribe(&breakpoints, |this, _, _: &BreakpointsEdited, cx| {
                this.save_breakpoints(cx)
            });
        let debugger = cx.new(|cx| Debugger::new(breakpoints.clone(), cx));
        let debug_panel = cx.new(|cx| DebugPanel::new(debugger.clone(), window, cx));
        let watches_edited = cx.subscribe(
            &debugger.read(cx).watches().clone(),
            |this, _, _: &WatchesEdited, cx| this.save_watches(cx),
        );
        let debugger_events = [
            cx.subscribe_in(&debugger, window, Self::debug_event),
            // Decide quali comandi sono attivi.
            cx.observe(&debugger, |_, _, cx| cx.notify()),
        ];
        let session = cx.global::<Settings>().session();

        let mut this = Self {
            tabs: Vec::new(),
            active: 0,
            tree: None,
            tools,
            layout: session.layout,
            resizing: None,
            open_menu: None,
            submenu: None,
            context_menu: None,
            palette: None,
            settings: None,
            prompt: None,
            run_settings: None,
            new_project: None,
            clone: None,
            start: None,
            compare: None,
            merge: None,
            console,
            _console_finished: console_finished,
            debugger,
            dev_server: None,
            debug_panel,
            _debugger_events: debugger_events,
            _watches_edited: watches_edited,
            find: FindBar::new(window, cx),
            search,
            search_window: None,
            opening_search: None,
            _search_events: search_events,
            terminals,
            _terminal_events: terminal_events,
            configurations: Vec::new(),
            selected_run: session.selected_run,
            project_name: None,
            sdks: Sdks::system(),
            formatters: formatter::system_folders(),
            downloading: None,
            languages: Languages::default(),
            updater: Updater::default(),
            breakpoints,
            _breakpoints_edited: breakpoints_edited,
            plugins,
            conversations: BTreeMap::new(),
            history,
            plugin_status: BTreeMap::new(),
            file_marks: BTreeMap::new(),
            message: None,
            autosave_timer: None,
            typing_timer: None,
            suggesting: None,
            prompting: false,
            title: String::new(),
            keeps_session: false,
            _activation: activation,
        };
        this.arrange_tools();
        this.add_tab(Document::default(), window, cx);
        match path {
            Some(path) if path.is_dir() => this.show_folder(&path, window, cx),
            Some(path) => {
                // Per un file solo il pannello del progetto occuperebbe spazio inutile.
                this.layout.dock_mut(DockSide::Left).open = None;
                this.open_path(&path, true, window, cx)
            }
            None if cx.global::<Settings>().preferences().reopen_project => {
                this.restore_session(window, cx)
            }
            None => this.keeps_session = true,
        }
        this.keeps_session = this.keeps_session || this.tree.is_some();
        if this.tree.is_none()
            && (this.tabs.iter()).all(|tab| tab.editor.read(cx).document.is_pristine())
        {
            this.show_start(window, cx);
        }
        let problems = cx.global::<Settings>().problems.join(" · ");
        if !problems.is_empty() {
            this.show(problems, true, cx);
        }
        this.save_session(cx);
        if this.is_tool_open(TERMINAL) {
            this.terminal_shown(window, cx);
        }
        for tool in &this.tools {
            if let Some((panel, _)) = &tool.panel
                && this.is_tool_open(&tool.id)
            {
                let panel = panel.clone();
                cx.defer(move |cx| panel.update(cx, |panel, cx| panel.announce(cx)));
            }
        }
        this
    }

    pub fn editor(&self) -> &Entity<Editor> {
        &self.tabs[self.active].editor
    }

    #[cfg(test)]
    pub fn status_of(&self, plugin: &str) -> Option<&str> {
        self.plugin_status.get(plugin).map(String::as_str)
    }

    #[cfg(test)]
    pub fn message_text(&self) -> Option<String> {
        Some(self.message.as_ref()?.text.to_string())
    }

    #[cfg(test)]
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn update_title(&mut self, window: &mut Window, cx: &App) {
        let document = &self.editor().read(cx).document;
        let marker = if document.is_modified() { "• " } else { "" };
        let title = match self.start {
            Some(_) => "Benvenuto in Fucina".into(),
            None => format!("{marker}{} — Fucina", name_of(document)),
        };
        if title != self.title {
            window.set_window_title(&title);
            window.set_window_edited(document.is_modified());
            self.title = title;
        }
    }

    pub fn show(&mut self, text: impl Into<SharedString>, is_error: bool, cx: &mut Context<Self>) {
        let expiry = (!is_error).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                this.update(cx, |this, cx| {
                    this.message = None;
                    cx.notify();
                })
                .ok();
            })
        });
        self.message = Some(Message {
            text: text.into(),
            is_error,
            _expiry: expiry,
        });
        cx.notify();
    }

    pub fn shows_error(&self) -> bool {
        (self.message.as_ref()).is_some_and(|message| message.is_error)
    }

    // --- Schede ---

    fn add_tab(&mut self, document: Document, window: &mut Window, cx: &mut Context<Self>) {
        let breakpoints = self.breakpoints.clone();
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(document, cx);
            editor.show_breakpoints(breakpoints, cx);
            editor
        });
        let changed = cx.observe_in(&editor, window, |this, editor, window, cx| {
            if editor.update(cx, |editor, _| std::mem::take(&mut editor.typed)) {
                this.schedule_suggestion(window, cx);
            }
            this.language_changed(&editor, window, cx);
            this.update_title(window, cx);
            this.update_find(window, cx);
            if is_modified(&editor, cx) {
                this.schedule_autosave(window, cx);
            }
            cx.notify();
        });
        self.tabs.push(Tab {
            editor,
            _changed: changed,
            autosave_failed: false,
        });
        self.activate(self.tabs.len() - 1, window, cx);
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = index;
        self.start = None;
        window.focus(&self.editor().focus_handle(cx), cx);
        self.document_changed(window, cx);
    }

    /// Passa dalla prima schermata all'editor.
    pub fn leave_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.start.is_some() {
            self.activate(self.active, window, cx);
        }
    }

    /// La scheda attiva mostra un altro documento, o lo stesso con un altro percorso.
    pub fn document_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_title(window, cx);
        self.update_find(window, cx);
        let path = self.editor().read(cx).document.path().map(Path::to_owned);
        completion::remember_words(&self.editor().clone(), cx);
        if let Some((tree, _)) = &self.tree {
            tree.update(cx, |tree, cx| tree.set_active(path.as_deref(), cx));
        }
        self.reconcile_languages(window, cx);
        self.update_execution_line(cx);
        self.save_session(cx);
        cx.notify();
    }

    fn cycle_tab(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.activate((self.active + step) % self.tabs.len(), window, cx);
    }

    /// Chiude le schede, dopo aver chiesto cosa fare delle modifiche.
    pub fn close_tabs(
        &mut self,
        editors: Vec<Entity<Editor>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.with_changes_handled(editors.clone(), window, cx, move |this, window, cx| {
            this.remove_tabs(&editors, window, cx)
        });
    }

    /// Toglie le schede senza salvare.
    pub fn remove_tabs(
        &mut self,
        editors: &[Entity<Editor>],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.tabs.len();
        let current = self.editor().clone();
        self.tabs.retain(|tab| !editors.contains(&tab.editor));
        if self.tabs.len() == count {
            return;
        }
        if self.tabs.is_empty() {
            self.add_tab(Document::default(), window, cx);
            return;
        }
        let active = self.tabs.iter().position(|tab| tab.editor == current);
        let active = active.unwrap_or(self.active.min(self.tabs.len() - 1));
        self.activate(active, window, cx);
    }

    pub fn tab_with_path(&self, path: &Path, cx: &App) -> Option<usize> {
        let with = |is_it: &dyn Fn(&Path) -> bool| {
            let mut tabs = self.tabs.iter();
            tabs.position(|tab| tab.editor.read(cx).document.path().is_some_and(is_it))
        };
        // Per lo stesso percorso il disco non serve.
        with(&|open| open == path).or_else(|| with(&|open| same_file(open, path)))
    }

    // --- File ---

    /// `create` permette un percorso inesistente, che nascerà al primo salvataggio.
    pub fn open_path(
        &mut self,
        path: &Path,
        create: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = &std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        if let Some(index) = self.tab_with_path(path, cx) {
            self.activate(index, window, cx);
            return;
        }
        let document = match Document::open(path) {
            Ok(document) => document,
            Err(error) if create && error.kind() == std::io::ErrorKind::NotFound => {
                Document::new_at(path)
            }
            Err(error) => {
                self.show(
                    format!("Impossibile aprire {}: {error}", path.display()),
                    true,
                    cx,
                );
                return;
            }
        };
        self.message = None;
        if path.exists() {
            self.record_text(path, &document.text(), "Aperto", cx);
        }
        if self.editor().read(cx).document.is_pristine() {
            self.editor()
                .clone()
                .update(cx, |editor, cx| editor.set_document(document, window, cx));
            self.activate(self.active, window, cx);
        } else {
            self.add_tab(document, window, cx);
        }
        self.emit(Event::DocumentOpened, &self.editor().clone(), window, cx);
    }

    /// Chiede un percorso esistente e lo passa a `then`.
    fn ask_path(
        &mut self,
        directories: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &Path, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.prompting {
            return;
        }
        self.prompting = true;
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: !directories,
            directories,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = paths.await;
            this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            then(this, path, window, cx);
                        }
                    }
                    Ok(Err(error)) => this.show(format!("{error:#}"), true, cx),
                    Ok(Ok(None)) | Err(_) => {}
                }
            })
            .ok();
        })
        .detach();
    }

    /// Restituisce `true` se il documento è stato scritto. Se intanto un altro programma ha
    /// cambiato il file, prima chiede se sovrascriverlo.
    pub fn save(
        &mut self,
        editor: Entity<Editor>,
        ask_path: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        // Con un nuovo nome, se il file c'è già lo chiede la finestra del sistema.
        if ask_path
            || self
                .changed_by_others(std::slice::from_ref(&editor), cx)
                .is_empty()
        {
            return self.save_unasked(editor, ask_path, window, cx);
        }
        let confirming = self.confirm_overwrite(vec![editor.clone()], window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if !confirming.await {
                return false;
            }
            let saving = this.update_in(cx, |this, window, cx| {
                // Intanto l'utente può aver chiuso la scheda.
                match this.all_editors().contains(&editor) {
                    true => this.save_unasked(editor, false, window, cx),
                    false => Task::ready(false),
                }
            });
            match saving {
                Ok(saving) => saving.await,
                Err(_) => false,
            }
        })
    }

    /// Tra questi, i documenti il cui file esiste ed è diverso da come l'editor l'ha letto o
    /// scritto l'ultima volta: salvarli cancella il lavoro di un altro programma.
    fn changed_by_others(&self, editors: &[Entity<Editor>], cx: &App) -> Vec<Entity<Editor>> {
        let changed = |editor: &&Entity<Editor>| {
            let document = &editor.read(cx).document;
            document.path().is_some_and(Path::exists) && document.changed_on_disk()
        };
        editors.iter().filter(changed).cloned().collect()
    }

    /// Chiede una volta sola se sovrascrivere i file di `editors` cambiati sul disco, e prima
    /// di rispondere di sì ne conserva la versione nella cronologia locale. Se una che aveva
    /// promesso di conservare non si conserva, lo dice e chiede di nuovo. Risponde `false` se
    /// l'utente annulla, o se c'è già un'altra domanda aperta: allora non si salva nulla.
    fn confirm_overwrite(
        &mut self,
        editors: Vec<Entity<Editor>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let changed = self.changed_by_others(&editors, cx);
        if changed.is_empty() {
            return Task::ready(true);
        }
        if self.prompting {
            return Task::ready(false);
        }
        self.prompting = true;
        let names: Vec<_> = changed
            .iter()
            .map(|editor| name_of(&editor.read(cx).document))
            .collect();
        let (message, what) = match names.len() {
            1 => ("Sovrascrivere il file cambiato sul disco?", "è cambiato"),
            _ => ("Sovrascrivere i file cambiati sul disco?", "sono cambiati"),
        };
        let paths = changed.iter().filter_map(|editor| {
            let document = &editor.read(cx).document;
            document.path().map(Path::to_owned)
        });
        let paths: Vec<_> = paths.collect();
        let has_history = cx.global::<Settings>().preferences().local_history;
        let (kept, lost): (Vec<_>, Vec<_>) =
            (paths.into_iter()).partition(|path| has_history && LocalHistory::can_record(path));
        let detail = format!(
            "{} {what} fuori dall'editor dopo l'ultima lettura: salvando, quelle modifiche si \
             perdono. {}",
            names.join(", "),
            fate(&kept, &lost, has_history)
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            message,
            Some(&detail),
            &[
                PromptButton::Ok("Sovrascrivi".into()),
                PromptButton::Cancel("Annulla".into()),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let confirmed = matches!(answer.await, Ok(0));
            let again = this.update_in(cx, |this, window, cx| {
                let problems = match confirmed {
                    true => this.record_overwritten(&kept),
                    false => Vec::new(),
                };
                if problems.is_empty() {
                    this.prompting = false;
                    return None;
                }
                let detail = format!(
                    "La cronologia locale non ha conservato {}. Se sovrascrivi, ciò che c'è ora \
                     sul disco andrà perso.",
                    problems.join(", ")
                );
                Some(window.prompt(
                    PromptLevel::Warning,
                    "Sovrascrivere senza conservare la versione sul disco?",
                    Some(&detail),
                    &[
                        PromptButton::Ok("Sovrascrivi comunque".into()),
                        PromptButton::Cancel("Annulla".into()),
                    ],
                    cx,
                ))
            });
            match again {
                Ok(None) => confirmed,
                Ok(Some(answer)) => {
                    let confirmed = matches!(answer.await, Ok(0));
                    this.update(cx, |this, _| this.prompting = false).ok();
                    confirmed
                }
                Err(_) => false,
            }
        })
    }

    /// Conserva i file che si stanno per sovrascrivere. Restituisce quelli che non ci stanno,
    /// con il motivo.
    fn record_overwritten(&self, paths: &[PathBuf]) -> Vec<String> {
        let problems = paths.iter().filter_map(|path| {
            let reason = match self.history.record_file(path, "Prima di sovrascrivere") {
                Ok(true) => return None,
                // È cambiato ancora mentre si decideva.
                Ok(false) => "ora non è testo o è troppo grande".to_owned(),
                Err(error) => error.to_string(),
            };
            Some(format!("{} ({reason})", file_name(path)))
        });
        problems.collect()
    }

    fn save_unasked(
        &mut self,
        editor: Entity<Editor>,
        ask_path: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let current = editor.read(cx).document.path().map(Path::to_owned);
        if let Some(path) = current.as_ref().filter(|_| !ask_path) {
            return Task::ready(self.write(&editor, path, window, cx));
        }
        if self.prompting {
            return Task::ready(false);
        }
        self.prompting = true;
        let directory = current
            .as_ref()
            .and_then(|path| path.parent())
            .filter(|path| !path.as_os_str().is_empty())
            .map(Path::to_owned)
            .or_else(|| {
                self.tree
                    .as_ref()
                    .map(|(tree, _)| tree.read(cx).root().to_owned())
            })
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let name = current
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy());
        let path = cx.prompt_for_new_path(&directory, name.as_deref());
        cx.spawn_in(window, async move |this, cx| {
            let result = path.await;
            this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                match result {
                    Ok(Ok(Some(path))) => this.write(&editor, &path, window, cx),
                    Ok(Err(error)) => {
                        this.show(format!("{error:#}"), true, cx);
                        false
                    }
                    Ok(Ok(None)) | Err(_) => false,
                }
            })
            .unwrap_or(false)
        })
    }

    fn write(
        &mut self,
        editor: &Entity<Editor>,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let result = self.store(editor, path, window, cx);
        match &result {
            Ok(()) => self.show("Salvato", false, cx),
            Err(error) => self.show(error.clone(), true, cx),
        }
        result.is_ok()
    }

    pub fn store(
        &mut self,
        editor: &Entity<Editor>,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        // Due schede sullo stesso file si sovrascriverebbero a vicenda.
        if let Some(index) = self.tab_with_path(path, cx)
            && self.tabs[index].editor != *editor
        {
            return Err(format!(
                "{} è già aperto in un'altra scheda",
                path.display()
            ));
        }
        self.emit(Event::DocumentWillSave, editor, window, cx);
        let created = !path.exists();
        let previous = editor.read(cx).document.path().map(Path::to_owned);
        let result = editor.update(cx, |editor, cx| {
            cx.notify();
            editor.document.save_to(path)
        });
        result.map_err(|error| format!("Impossibile salvare {}: {error}", path.display()))?;
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.editor == *editor) {
            tab.autosave_failed = false;
        }
        if previous.as_deref() != Some(path) {
            self.breakpoints.update(cx, |breakpoints, cx| {
                breakpoints.saved_as(previous.as_deref(), path, cx)
            });
            editor.update(cx, |editor, cx| editor.update_breakpoints(cx));
        }
        // Ora le righe corrispondono a quelle sul disco.
        self.save_breakpoints(cx);
        let text = editor.read(cx).document.text();
        self.record_saved(path, &text, cx);
        self.document_changed(window, cx);
        self.language_saved(path, created, cx);
        self.refresh_tree(cx);
        if same_file(path, &cx.global::<Settings>().path()) {
            self.reload_settings(cx);
        }
        self.reload_configurations(cx);
        self.emit(Event::DocumentSaved, editor, window, cx);
        Ok(())
    }

    fn schedule_autosave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let seconds = cx.global::<Settings>().preferences().autosave_seconds;
        let delay = Duration::from_secs_f32(seconds);
        self.autosave_timer = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update_in(cx, |this, window, cx| this.autosave(window, cx))
                .ok();
        }));
    }

    /// Salva i file modificati senza chiedere nulla. Salta i documenti senza percorso e
    /// i file cambiati da altri programmi, che solo l'utente può decidere di sovrascrivere.
    pub fn autosave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cx.global::<Settings>().preferences().autosave {
            self.save_quietly(window, cx);
        }
    }

    pub fn save_quietly(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut failures = Vec::new();
        for editor in self.all_editors() {
            let Some(tab) = self.tabs.iter_mut().find(|tab| tab.editor == editor) else {
                continue;
            };
            if !is_modified(&editor, cx) {
                tab.autosave_failed = false;
                continue;
            }
            if tab.autosave_failed || editor.read(cx).is_composing() {
                continue;
            }
            let document = &editor.read(cx).document;
            let Some(path) = document.path().map(Path::to_owned) else {
                continue;
            };
            let result = if document.changed_on_disk() {
                Err(format!(
                    "{} è cambiato sul disco: non lo salvo da solo. Salva a mano per sovrascriverlo",
                    name_of(document)
                ))
            } else {
                self.store(&editor, &path, window, cx)
            };
            if let Err(error) = result {
                failures.push(error);
                if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.editor == editor) {
                    tab.autosave_failed = true;
                }
            }
        }
        if !failures.is_empty() {
            self.show(failures.join(" · "), true, cx);
        }
    }

    /// Salva ogni file modificato. Per i documenti senza percorso apre la finestra di
    /// dialogo solo se sono nella scheda attiva. Se tra i file ce ne sono di cambiati da altri
    /// programmi lo chiede una volta per tutti: annullando non ne salva nessuno, e risponde
    /// `false`.
    pub fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Task<bool> {
        let mut modified = self.all_editors();
        modified.retain(|editor| is_modified(editor, cx));
        if self.changed_by_others(&modified, cx).is_empty() {
            self.save_all_unasked(window, cx);
            return Task::ready(true);
        }
        let confirming = self.confirm_overwrite(modified, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let confirmed = confirming.await;
            this.update_in(cx, |this, window, cx| match confirmed {
                true => this.save_all_unasked(window, cx),
                false => this.show("Salvataggio annullato: nessun file scritto", true, cx),
            })
            .ok();
            confirmed
        })
    }

    fn save_all_unasked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editors: Vec<_> = self.tabs.iter().map(|tab| tab.editor.clone()).collect();
        let mut failures = Vec::new();
        for editor in editors {
            let document = &editor.read(cx).document;
            let path = document.path().map(Path::to_owned);
            if !document.is_modified() && (path.is_some() || editor != *self.editor()) {
                continue;
            }
            match path {
                Some(path) => {
                    if !self.write(&editor, &path, window, cx) {
                        failures.extend(self.message.take().map(|message| message.text));
                    }
                }
                None if editor == *self.editor() => {
                    self.save_unasked(editor, false, window, cx).detach();
                }
                None => {}
            }
        }
        if !failures.is_empty() {
            self.show(failures.join(" · "), true, cx);
        }
    }

    /// Esegue `then` subito, oppure dopo che l'utente ha deciso cosa fare delle
    /// modifiche non salvate. Se annulla, o un salvataggio fallisce, non lo esegue.
    pub fn with_changes_handled(
        &mut self,
        mut editors: Vec<Entity<Editor>>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.prompting {
            return;
        }
        self.autosave(window, cx);
        editors.retain(|editor| is_modified(editor, cx));
        if editors.is_empty() {
            then(self, window, cx);
            return;
        }
        self.prompting = true;
        let names: Vec<_> = editors
            .iter()
            .map(|editor| name_of(&editor.read(cx).document))
            .collect();
        let answer = window.prompt(
            PromptLevel::Warning,
            "Salvare le modifiche?",
            Some(&format!(
                "Se non le salvi andranno perse: {}.",
                names.join(", ")
            )),
            &[
                PromptButton::Ok("Salva".into()),
                PromptButton::new("Non salvare"),
                PromptButton::Cancel("Annulla".into()),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            this.update(cx, |this, _| this.prompting = false).ok();
            match answer {
                Ok(0) => {
                    // Una domanda sola per tutti i file cambiati da altri: annullarla ferma tutto.
                    let all = editors.clone();
                    let confirming = this.update_in(cx, |this, window, cx| {
                        this.confirm_overwrite(all, window, cx)
                    });
                    let Ok(confirming) = confirming else {
                        return;
                    };
                    if !confirming.await {
                        return;
                    }
                    for editor in editors {
                        let saving = this.update_in(cx, |this, window, cx| {
                            this.save_unasked(editor, false, window, cx)
                        });
                        let Ok(saving) = saving else {
                            return;
                        };
                        if !saving.await {
                            return;
                        }
                    }
                }
                Ok(1) => {
                    this.update_in(cx, |this, window, cx| {
                        this.discard_changes(&editors, window, cx)
                    })
                    .ok();
                }
                _ => return,
            }
            this.update_in(cx, |this, window, cx| then(this, window, cx))
                .ok();
        })
        .detach();
    }

    pub fn all_editors(&self) -> Vec<Entity<Editor>> {
        self.tabs.iter().map(|tab| tab.editor.clone()).collect()
    }

    /// Applica `settings.json` se è stato modificato a mano.
    fn reload_settings(&mut self, cx: &mut Context<Self>) {
        match cx.global_mut::<Settings>().reload() {
            Ok(false) => {}
            Ok(true) => {
                commands::apply(cx);
                cx.refresh_windows();
            }
            Err(error) => self.show(error, true, cx),
        }
    }

    // --- Esecuzione ---

    pub fn project(&self, cx: &App) -> Option<PathBuf> {
        let (tree, _) = self.tree.as_ref()?;
        Some(tree.read(cx).root().to_owned())
    }

    pub fn reload_configurations(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            self.configurations.clear();
            self.project_name = None;
            return;
        };
        let file = ProjectFile::load(&project).unwrap_or_else(|error| {
            self.show(error, true, cx);
            ProjectFile::default()
        });
        if let Some(kind) = detect::unknown_kind(&file.modules) {
            let kind = kind.to_owned();
            self.show(
                format!("{}: tipo sconosciuto «{kind}»", project::FILE),
                true,
                cx,
            );
        }
        let modules = match file.modules.is_empty() {
            true => detect::modules(&project),
            false => file.modules,
        };
        self.project_name = Some(file.name).filter(|name| !name.is_empty());
        let mut configurations = file.configurations;
        let detected = detect::commands(&project, &modules)
            .into_iter()
            .filter(|detected| {
                !(configurations.iter()).any(|saved| {
                    saved.name == detected.name
                        || (saved.command == detected.command
                            && saved.directory == detected.directory)
                })
            });
        let detected: Vec<_> = detected.collect();
        configurations.extend(detected);
        self.configurations = configurations;
        cx.notify();
    }

    /// Come eseguire il file aperto nell'editor, se si può.
    pub fn current_file(&self, cx: &App) -> Option<RunConfiguration> {
        let path = self.editor().read(cx).document.path()?;
        let project = self.project(cx)?;
        path.starts_with(&project)
            .then(|| detect::file(&project, path))?
    }

    pub fn runs_current_file(&self) -> bool {
        match &self.selected_run {
            Some(name) if name == CURRENT_FILE => true,
            _ => self.configurations.is_empty(),
        }
    }

    pub fn selected_configuration(&self) -> Option<&RunConfiguration> {
        (self.configurations.iter())
            .find(|configuration| Some(&configuration.name) == self.selected_run.as_ref())
            .or(self.configurations.first())
    }

    fn run_selected(&mut self, _: &RunSelected, window: &mut Window, cx: &mut Context<Self>) {
        // Si esegue ciò che si vede nell'editor, anche senza salvataggio automatico.
        self.save_quietly(window, cx);
        if self.runs_current_file() {
            if let (Some(file), Some(project)) = (self.current_file(cx), self.project(cx)) {
                self.launch(&file, &project, window, cx);
                return;
            }
            if self.selected_run.as_deref() == Some(CURRENT_FILE) {
                self.show("Questo file non si può eseguire da solo", true, cx);
                return;
            }
        }
        let selected = self.selected_configuration().cloned();
        let (Some(configuration), Some(project)) = (selected, self.project(cx)) else {
            self.edit_configurations(&EditRunConfigurations, window, cx);
            return;
        };
        self.selected_run = Some(configuration.name.clone());
        if configuration.command.is_empty() {
            let name = &configuration.name;
            self.show(format!("«{name}» si può solo avviare con Debug"), true, cx);
            return;
        }
        self.launch(&configuration, &project, window, cx);
    }

    pub fn run_in_console(
        &mut self,
        spec: ConsoleSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.console
            .update(cx, |console, cx| console.run(spec, window, cx));
        self.open_tool(RUN, window, cx);
    }

    fn console_finished(
        &mut self,
        _: &Entity<ConsoleView>,
        event: &ConsoleFinished,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Il programma può aver cambiato dei file, o creato un ambiente di Python.
        self.refresh_tree(cx);
        self.reload_configurations(cx);
        self.reload_files(window, cx);
        self.retry_languages(window, cx);
        let callback = &event.spec.process.callback;
        if event.spec.plugin.is_none() && callback == js_debug::DOWNLOADED {
            self.js_debug_downloaded(event.success, window, cx);
        }
        if let Some(plugin) = event.spec.plugin.as_ref().filter(|_| !callback.is_empty()) {
            let output = ProcessOutput {
                success: event.success,
                ..ProcessOutput::default()
            };
            self.respond(plugin, callback, Response::Process(output), window, cx);
        }
        cx.notify();
    }

    fn choose_configuration(&mut self, _: &ChooseRun, window: &mut Window, cx: &mut Context<Self>) {
        let mut items: Vec<_> = self
            .configurations
            .iter()
            .filter(|configuration| !configuration.command.is_empty())
            .map(|configuration| PaletteItem {
                title: configuration.name.clone().into(),
                source: match configuration.command == configuration.name {
                    true => "".into(),
                    false => configuration.command.clone().into(),
                },
                action: Box::new(RunConfigurationNamed {
                    name: configuration.name.clone(),
                }),
            })
            .collect();
        if self.is_available("run.debug", cx) {
            let debug = self.configurations.iter().filter_map(|configuration| {
                let program = configuration.debug.as_ref()?.program.clone();
                Some(PaletteItem {
                    title: format!("Debug di {}", configuration.name).into(),
                    source: program.into(),
                    action: Box::new(DebugConfigurationNamed {
                        name: configuration.name.clone(),
                    }),
                })
            });
            items.extend(debug);
        }
        if let Some(file) = self.current_file(cx) {
            if file.debug.is_some() && self.is_available("run.debug", cx) {
                items.push(PaletteItem {
                    title: format!("Debug di {CURRENT_FILE}").into(),
                    source: file.name.into(),
                    action: Box::new(DebugConfigurationNamed {
                        name: CURRENT_FILE.into(),
                    }),
                });
            }
            items.push(PaletteItem {
                title: CURRENT_FILE.into(),
                source: file.command.into(),
                action: Box::new(RunConfigurationNamed {
                    name: CURRENT_FILE.into(),
                }),
            });
        }
        items.push(PaletteItem {
            title: "Modifica configurazioni…".into(),
            source: "".into(),
            action: Box::new(EditRunConfigurations),
        });
        self.close_overlays(window, cx);
        self.show_palette(items, "Cosa vuoi eseguire?", window, cx);
    }

    pub fn edit_configurations(
        &mut self,
        _: &EditRunConfigurations,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            self.show("Apri prima un progetto", true, cx);
            return;
        };
        let configurations = match run::load(&project) {
            Ok(configurations) => configurations,
            // Modificarle da qui cancellerebbe il file che non si legge.
            Err(error) => {
                self.show(error, true, cx);
                return;
            }
        };
        let selected = (configurations.iter())
            .position(|configuration| Some(&configuration.name) == self.selected_run.as_ref());
        self.close_overlays(window, cx);
        let view = cx
            .new(|cx| RunSettings::new(project, configurations, selected.unwrap_or(0), window, cx));
        window.focus(&view.focus_handle(cx), cx);
        let subscription = cx.subscribe_in(
            &view,
            window,
            |this, _, event: &RunSettingsEvent, window, cx| {
                this.close_overlays(window, cx);
                if let RunSettingsEvent::Saved(name) = event {
                    this.selected_run = name.clone();
                    this.reload_configurations(cx);
                    this.reload_files(window, cx);
                    this.refresh_tree(cx);
                    this.save_session(cx);
                }
            },
        );
        self.run_settings = Some((view, subscription));
        cx.notify();
    }

    /// Scelta della configurazione, avvio e arresto, nella barra in alto.
    fn run_controls(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        self.tree.as_ref()?;
        let narrow = menu_bar::is_narrow(window);
        let colors = theme::colors(cx);
        let running = self.is_available("run.stop", cx);
        let can_debug = self.is_available("run.debug", cx);
        let current_file = self.runs_current_file()
            && (self.selected_run.is_some() || self.current_file(cx).is_some());
        let name = match self.selected_configuration() {
            _ if current_file => CURRENT_FILE.into(),
            Some(configuration) => configuration.name.clone(),
            None => "Configura esecuzione…".into(),
        };
        let button = |id: &'static str, source, tint| {
            icon_button(id, source, tint, 30., colors).debug_selector(|| id.into())
        };
        let has_configurations = current_file || !self.configurations.is_empty();
        Some(
            div()
                .flex()
                // Se manca spazio si accorcia il nome, non i pulsanti.
                .min_w(px(32.
                    + if running { 34. } else { 0. }
                    + if narrow { 34. } else { 102. }))
                .items_center()
                .gap_1()
                .child(
                    div()
                        .id("run-choose")
                        .debug_selector(|| "run-choose".into())
                        .flex()
                        .items_center()
                        .gap_1()
                        .h(px(30.))
                        .min_w_0()
                        .max_w(px(220.))
                        .px_2()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(move |button| button.bg(colors.pressed()))
                        .on_click(cx.listener(
                            move |this, _, window, cx| match has_configurations {
                                true => this.choose_configuration(&ChooseRun, window, cx),
                                false => {
                                    this.edit_configurations(&EditRunConfigurations, window, cx)
                                }
                            },
                        ))
                        .child(div().min_w_0().truncate().child(name))
                        .when(has_configurations, |button| {
                            button.child(icon(icons::CHEVRON_DOWN, 12., colors.muted))
                        }),
                )
                .child(
                    button("run-start", icons::PLAY, colors.added)
                        .tooltip(hint("Esegui".into()))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.run_selected(&RunSelected, window, cx)
                        })),
                )
                .when(!narrow, |controls| {
                    let tint = if can_debug {
                        colors.added
                    } else {
                        colors.muted
                    };
                    controls.child(
                        button("run-debug", icons::DEBUG, tint)
                            .tooltip(hint("Debug".into()))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.debug_selected(&DebugSelected, window, cx)
                            })),
                    )
                })
                .when(running, |controls| {
                    controls.child(
                        button("run-stop", icons::STOP, colors.error)
                            .tooltip(hint("Ferma".into()))
                            .on_click(cx.listener(|this, _, _, cx| this.stop_run(cx))),
                    )
                })
                .when(!narrow, |controls| {
                    controls.child(
                        button("run-edit", icons::EDIT, colors.muted)
                            .tooltip(hint("Modifica configurazioni".into()))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.edit_configurations(&EditRunConfigurations, window, cx)
                            })),
                    )
                }),
        )
    }

    fn project_name(&self, cx: &App) -> Option<String> {
        let root = self.project(cx)?;
        Some(
            self.project_name
                .clone()
                .unwrap_or_else(|| folder_name(&root)),
        )
    }

    /// Nome del progetto aperto. Un clic mostra il menu dei progetti.
    fn project_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        let name = self.project_name(cx);
        let badge = name.as_ref().map(|name| project_badge(name, 20.));
        div()
            .id("project")
            .flex()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap_2()
            .h(px(30.))
            .px_2()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |button| button.bg(colors.pressed()))
            .debug_selector(|| "project".into())
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                this.project_menu(event.position(), cx)
            }))
            .children(badge)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(name.unwrap_or_else(|| "Nessun progetto".into())),
            )
            .child(icon(icons::CHEVRON_DOWN, 12., colors.muted))
    }

    pub fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Coprirebbe le domande sulle modifiche.
        self.remove_search_window(cx);
        self.with_changes_handled(self.all_editors(), window, cx, |_, window, _| {
            window.remove_window()
        });
    }

    // --- Progetto e sessione ---

    pub fn show_folder(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        let tree = match FileTree::new(path.clone()) {
            Ok(tree) => cx.new(|_| tree),
            Err(error) => {
                self.show(
                    format!("Impossibile aprire {}: {error}", path.display()),
                    true,
                    cx,
                );
                return;
            }
        };
        let subscription = cx.subscribe_in(
            &tree,
            window,
            |this, _, event: &FileTreeEvent, window, cx| match event {
                FileTreeEvent::Open(path) => this.open_path(path, false, window, cx),
                FileTreeEvent::Failed(error) => this.show(error.clone(), true, cx),
                FileTreeEvent::Menu {
                    path,
                    is_directory,
                    position,
                } => this.tree_menu(path, *is_directory, *position, cx),
            },
        );
        // Quelli del progetto di prima.
        self.stop_debugging(cx);
        self.save_breakpoints(cx);
        self.tree = Some((tree, subscription));
        self.load_breakpoints(cx);
        self.load_watches(cx);
        self.keeps_session = true;
        self.start = None;
        if let Err(error) = cx.global::<Settings>().remember_project(&path) {
            self.show(format!("Progetti recenti non salvati: {error}"), true, cx);
        }
        commands::set_system_menus(cx);
        self.reload_configurations(cx);
        self.reconcile_languages(window, cx);
        self.emit(Event::ProjectChanged, &self.editor().clone(), window, cx);
        cx.notify();
    }

    pub fn refresh_tree(&self, cx: &mut Context<Self>) {
        if let Some((tree, _)) = &self.tree {
            tree.update(cx, |tree, cx| tree.refresh(cx));
        }
    }

    /// Riallinea tutto a ciò che è successo fuori dall'editor.
    pub fn refresh_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_settings(cx);
        self.reload_configurations(cx);
        self.refresh_tree(cx);
        self.reload_files(window, cx);
        self.retry_languages(window, cx);
        self.emit(Event::WindowActivated, &self.editor().clone(), window, cx);
    }

    /// Aggiorna i documenti senza modifiche se il file è cambiato sul disco.
    pub fn reload_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for editor in self.all_editors() {
            let mut changed = false;
            editor.update(cx, |editor, cx| {
                // Un file sparito o illeggibile resta com'era nell'editor.
                if editor.document.reload().unwrap_or(false) {
                    editor.changed(window, cx);
                    changed = true;
                }
            });
            let document = &editor.read(cx).document;
            if let Some(path) = document.path().filter(|_| changed).map(Path::to_owned) {
                let text = document.text();
                self.record_text(&path, &text, "Cambiato fuori dall'editor", cx);
                self.save_breakpoints(cx);
            }
        }
    }

    fn restore_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keeps_session = true;
        let session = cx.global::<Settings>().session();
        // File e cartelle spariti dall'ultima volta si ignorano.
        if let Some(folder) = session.folder.filter(|folder| folder.is_dir()) {
            self.show_folder(&folder, window, cx);
        }
        let active = session.files.get(session.active).cloned();
        // Finché la sessione non è ripristinata del tutto, non va riscritta.
        self.keeps_session = false;
        for path in session.files.iter().filter(|path| path.is_file()) {
            self.open_path(path, false, window, cx);
        }
        if let Some(index) = active.and_then(|path| self.tab_with_path(&path, cx)) {
            self.activate(index, window, cx);
        }
        self.keeps_session = true;
    }

    pub fn save_session(&mut self, cx: &mut Context<Self>) {
        if !self.keeps_session {
            return;
        }
        let path_of = |tab: &Tab| tab.editor.read(cx).document.path().map(Path::to_owned);
        let files: Vec<_> = self.tabs.iter().filter_map(path_of).collect();
        let active = path_of(&self.tabs[self.active])
            .and_then(|path| files.iter().position(|file| *file == path))
            .unwrap_or(0);
        let folder = self
            .tree
            .as_ref()
            .map(|(tree, _)| tree.read(cx).root().to_owned());
        let session = Session {
            folder,
            files,
            active,
            layout: self.layout.clone(),
            selected_run: self.selected_run.clone(),
        };
        if let Err(error) = cx.global::<Settings>().save_session(&session) {
            self.show(format!("Sessione non salvata: {error}"), true, cx);
        }
    }

    // --- Plugin ---

    /// Chiede un testo da proporre quando l'utente smette per un attimo di scrivere.
    fn schedule_suggestion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.plugins.wants_typing() {
            return;
        }
        self.typing_timer = Some(cx.spawn_in(window, async move |this, cx| {
            (cx.background_executor().timer(Duration::from_millis(300))).await;
            this.update_in(cx, |this, window, cx| {
                let editor = this.editor().clone();
                let state = editor.read(cx);
                if state.is_composing() || state.suggestion.is_some() {
                    return;
                }
                this.suggesting = Some((editor.entity_id(), state.revision));
                let snapshot = this.snapshot(&editor, cx);
                for (plugin, response) in this.plugins.typing(&snapshot) {
                    this.apply(&plugin, response, &editor, window, cx);
                }
            })
            .ok();
        }));
    }

    pub fn snapshot(&self, editor: &Entity<Editor>, cx: &App) -> DocumentSnapshot {
        let document = &editor.read(cx).document;
        DocumentSnapshot {
            path: document.path().map(Path::to_owned),
            text: document.text(),
            selection: document.selection().range(),
            project: self
                .tree
                .as_ref()
                .map(|(tree, _)| tree.read(cx).root().to_owned()),
            unsaved_files: self
                .tabs
                .iter()
                .filter(|tab| {
                    tab.editor.read(cx).document.path().is_some() && is_modified(&tab.editor, cx)
                })
                .count(),
        }
    }

    pub fn emit(
        &mut self,
        event: Event,
        editor: &Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.is_empty() {
            return;
        }
        // Fuori da `self` durante la chiamata, perché le risposte modificano `self`.
        let mut plugins = std::mem::take(&mut self.plugins);
        let snapshot = self.snapshot(editor, cx);
        plugins.emit(event, snapshot, |manifest, response| {
            self.apply(&manifest.id, response, editor, window, cx);
            self.snapshot(editor, cx)
        });
        self.plugins = plugins;
    }

    fn run_plugin_command(
        &mut self,
        action: &RunPluginCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.autosave(window, cx);
        let editor = self.editor().clone();
        let snapshot = self.snapshot(&editor, cx);
        let response = self
            .plugins
            .run_command(&action.plugin, &action.command, &snapshot);
        self.apply(&action.plugin, response, &editor, window, cx);
    }

    pub fn file_plugin_command(
        &mut self,
        action: &FilePluginCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.autosave(window, cx);
        let editor = self.editor().clone();
        let mut snapshot = self.snapshot(&editor, cx);
        if snapshot.path.as_ref() != Some(&action.path) {
            snapshot.path = Some(action.path.clone());
            snapshot.text.clear();
            snapshot.selection = 0..0;
        }
        let response = self
            .plugins
            .run_command(&action.plugin, &action.command, &snapshot);
        self.apply(&action.plugin, response, &editor, window, cx);
    }

    pub fn apply(
        &mut self,
        plugin: &str,
        response: Result<Vec<PluginAction>, String>,
        editor: &Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let actions = match response {
            Ok(actions) => actions,
            Err(error) => {
                self.show(error, true, cx);
                return;
            }
        };
        let mut edits = Vec::new();
        for action in actions {
            match action {
                PluginAction::Edit { range, text } => edits.push(TextEdit { range, text }),
                PluginAction::ShowMessage(text) => self.show(text, false, cx),
                PluginAction::ShowError(text) => self.show(text, true, cx),
                PluginAction::SetStatus(Some(text)) => {
                    self.plugin_status.insert(plugin.to_owned(), text);
                    cx.notify();
                }
                PluginAction::SetStatus(None) => {
                    self.plugin_status.remove(plugin);
                    cx.notify();
                }
                PluginAction::SetFileMarks(marks) => {
                    self.file_marks.insert(plugin.to_owned(), marks);
                    self.update_marks(cx);
                }
                PluginAction::OpenText { title, text } => self.open_text(&title, &text, window, cx),
                PluginAction::CompareFile {
                    path,
                    old_title,
                    old,
                } => self.compare_file(&path, &old_title, old, window, cx),
                PluginAction::MergeFile {
                    path,
                    base,
                    ours,
                    ours_title,
                    theirs,
                    theirs_title,
                    callback,
                } => {
                    let view = cx.new(|cx| {
                        let versions = [base.as_str(), &ours, &theirs];
                        MergeView::new(path.clone(), versions, [ours_title, theirs_title], cx)
                    });
                    self.merge_file(plugin, callback, view, path, window, cx)
                }
                PluginAction::OpenFile(path) => self.open_path(&path, false, window, cx),
                PluginAction::SetPanel { panel, content } => {
                    if let Some(view) = self.panel(plugin, &panel) {
                        view.update(cx, |view, cx| view.set_content(content, window, cx));
                    }
                }
                PluginAction::ShowPanel(panel) => {
                    self.open_tool(&format!("{plugin}.{panel}"), window, cx)
                }
                PluginAction::ClearPanelInput(panel) => {
                    if let Some(view) = self.panel(plugin, &panel) {
                        view.update(cx, |view, cx| view.clear_input(window, cx));
                    }
                }
                PluginAction::RecordHistory { paths, label } => {
                    self.record_files(&paths, &label, cx)
                }
                PluginAction::ReloadFiles => {
                    self.reload_files(window, cx);
                    self.refresh_tree(cx);
                }
                PluginAction::RunProcess(process) => {
                    self.run_process(plugin.to_owned(), process, window, cx)
                }
                PluginAction::StartProcess(process) => {
                    self.start_conversation(plugin, process, window, cx)
                }
                PluginAction::WriteProcess { callback, text } => {
                    let key = (plugin.to_owned(), callback);
                    if let Some((conversation, _)) = self.conversations.get(&key) {
                        // Se non legge più sta finendo, e il plugin lo saprà da lì.
                        conversation.write(text);
                    }
                }
                PluginAction::StopProcess(callback) => {
                    self.conversations.remove(&(plugin.to_owned(), callback));
                }
                PluginAction::WriteFile {
                    path,
                    text,
                    label,
                    callback,
                } => {
                    self.record_files(std::slice::from_ref(&path), &label, cx);
                    let folder = path.parent().map_or(Ok(()), fs::create_dir_all);
                    let result = folder.and_then(|()| write_file(&path, &text));
                    self.reload_files(window, cx);
                    self.refresh_tree(cx);
                    let output = ProcessOutput {
                        success: result.is_ok(),
                        stderr: result.err().map(|e| e.to_string()).unwrap_or_default(),
                        ..ProcessOutput::default()
                    };
                    self.respond_later(plugin, callback, Response::Process(output), window, cx);
                }
                PluginAction::Assign {
                    assistant,
                    text,
                    callback,
                } => {
                    let plugin = plugin.to_owned();
                    // Dopo: ora i plugin possono essere fuori da `self`.
                    cx.defer_in(window, move |this, window, cx| {
                        this.assign(&plugin, &assistant, &text, &callback, window, cx)
                    })
                }
                PluginAction::Suggest(text) => {
                    let current = (editor.entity_id(), editor.read(cx).revision);
                    if self.suggesting == Some(current) {
                        editor.update(cx, |editor, cx| editor.suggest(text, cx));
                    }
                }
                PluginAction::Remember { key, value } => {
                    let result = cx.global_mut::<Settings>().change(|preferences| {
                        let memory = preferences.plugin_settings.entry(plugin.into());
                        let memory = memory.or_default();
                        match value {
                            Some(value) => memory.insert(key, value),
                            None => memory.remove(&key),
                        };
                    });
                    if let Err(error) = result {
                        self.show(error, true, cx);
                    }
                }
                PluginAction::RefreshProject => {
                    // Dopo: ora il plugin sta ancora rispondendo.
                    cx.defer_in(window, |this, window, cx| this.refresh_all(window, cx))
                }
                PluginAction::RunInConsole { title, process } => {
                    let description = [std::slice::from_ref(&process.program), &process.arguments]
                        .concat()
                        .join(" ");
                    let spec = ConsoleSpec {
                        title,
                        description,
                        process,
                        plugin: Some(plugin.to_owned()),
                    };
                    self.run_in_console(spec, window, cx)
                }
                PluginAction::AskText {
                    title,
                    multiline,
                    callback,
                } => self.ask_text(plugin.to_owned(), title, multiline, callback, window, cx),
                PluginAction::Choose {
                    title,
                    choices,
                    callback,
                } => self.choose(plugin, title, choices, &callback, window, cx),
            }
        }
        if edits.is_empty() {
            return;
        }
        let result = editor.update(cx, |editor, cx| {
            let result = editor.document.apply_edits(edits);
            editor.changed(window, cx);
            result
        });
        if let Err(error) = result {
            self.show(format!("{plugin}: {error}"), true, cx);
        }
    }

    fn panel(&self, plugin: &str, panel: &str) -> Option<Entity<PanelView>> {
        let id = format!("{plugin}.{panel}");
        let tool = self.tools.iter().find(|tool| tool.id == id)?;
        tool.panel.as_ref().map(|(view, _)| view.clone())
    }

    pub fn panel_event(
        &mut self,
        plugin: &str,
        panel: &str,
        event: PanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Chi riceve un messaggio lavora sui file: deve trovarli come si vedono nell'editor.
        let is_message =
            matches!(&event, PanelEvent::ButtonPressed { input, .. } if !input.is_empty());
        let chats = (self.panel(plugin, panel)).is_some_and(|panel| panel.read(cx).is_chat());
        if is_message && chats {
            self.save_quietly(window, cx);
        } else {
            self.autosave(window, cx);
        }
        let editor = self.editor().clone();
        let snapshot = self.snapshot(&editor, cx);
        let response = self.plugins.panel_event(plugin, panel, event, &snapshot);
        self.apply(plugin, response, &editor, window, cx);
    }

    pub fn update_marks(&self, cx: &mut Context<Self>) {
        if let Some((tree, _)) = &self.tree {
            tree.update(cx, |tree, cx| {
                tree.set_marks(self.file_marks.values().flatten(), cx)
            });
        }
    }

    /// Riusa la scheda con lo stesso titolo, se l'utente non l'ha modificata.
    pub fn open_text(
        &mut self,
        title: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let document = Document::with_title(title, text);
        let existing = self.tabs.iter().position(|tab| {
            let open = &tab.editor.read(cx).document;
            open.path().is_none() && open.title() == Some(title) && !open.is_modified()
        });
        match existing {
            Some(index) => {
                self.tabs[index]
                    .editor
                    .update(cx, |editor, cx| editor.set_document(document, window, cx));
                self.activate(index, window, cx);
            }
            None => self.add_tab(document, window, cx),
        }
    }

    fn run_process(
        &mut self,
        plugin: String,
        process: Process,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let callback = process.callback.clone();
            let running = cx
                .background_executor()
                .spawn(async move { process::run(&process) });
            let response = Response::Process(running.await);
            this.update_in(cx, |this, window, cx| {
                this.respond(&plugin, &callback, response, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn start_conversation(
        &mut self,
        plugin: &str,
        process: Process,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (plugin.to_owned(), process.callback.clone());
        // Prima si ferma quello che sostituisce.
        self.conversations.remove(&key);
        let (conversation, events) = match process::converse(&process) {
            Ok(started) => started,
            Err(error) => {
                let output = ProcessOutput {
                    stderr: format!("{}: {error}", process.program),
                    ..ProcessOutput::default()
                };
                let response = Response::Process(output);
                self.respond_later(plugin, process.callback, response, window, cx);
                return;
            }
        };
        let (plugin, callback) = key.clone();
        let reader = cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events.recv().await {
                // Tutto ciò che è già arrivato, in un solo aggiornamento.
                let mut lines = Vec::new();
                let mut finished = None;
                for event in
                    std::iter::once(event).chain(std::iter::from_fn(|| events.try_recv().ok()))
                {
                    match event {
                        LineEvent::Line(line) => lines.push(line),
                        LineEvent::Finished(output) => finished = Some(output),
                    }
                }
                if !lines.is_empty() {
                    let updated = this.update_in(cx, |this, window, cx| {
                        this.respond(&plugin, &callback, Response::Lines(lines), window, cx)
                    });
                    if updated.is_err() {
                        return;
                    }
                }
                // Le righe che arrivano intanto si disegnano insieme. Se la risposta ha
                // fermato il programma, da qui non si prosegue.
                cx.background_executor()
                    .timer(Duration::from_millis(30))
                    .await;
                if let Some(output) = finished {
                    this.update_in(cx, |this, window, cx| {
                        this.respond(&plugin, &callback, Response::Process(output), window, cx)
                    })
                    .ok();
                    return;
                }
            }
        });
        self.conversations.insert(key, (conversation, reader));
    }

    /// Risponde alla fine dell'aggiornamento in corso.
    fn respond_later(
        &mut self,
        plugin: &str,
        callback: String,
        response: Response,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let plugin = plugin.to_owned();
        cx.defer_in(window, move |this, window, cx| {
            this.respond(&plugin, &callback, response, window, cx)
        });
    }

    pub fn respond(
        &mut self,
        plugin: &str,
        callback: &str,
        response: Response,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Il plugin può essere stato tolto mentre un suo programma lavorava.
        if !self.plugins.contains(plugin) {
            return;
        }
        let editor = self.editor().clone();
        let snapshot = self.snapshot(&editor, cx);
        let response = self.plugins.respond(plugin, callback, response, &snapshot);
        self.apply(plugin, response, &editor, window, cx);
    }

    /// Passa un compito da un plugin a un assistente e dice al primo com'è andata.
    fn assign(
        &mut self,
        plugin: &str,
        assistant: &str,
        text: &str,
        callback: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Come per i messaggi: l'assistente deve trovare i file come si vedono nell'editor.
        self.save_quietly(window, cx);
        let editor = self.editor().clone();
        let snapshot = self.snapshot(&editor, cx);
        let accepted = self.plugins.assign(assistant, text, &snapshot);
        let output = ProcessOutput {
            success: accepted.is_ok(),
            stderr: accepted.as_ref().err().cloned().unwrap_or_default(),
            ..ProcessOutput::default()
        };
        if accepted.is_ok() {
            self.apply(assistant, accepted, &editor, window, cx);
        }
        self.respond(plugin, callback, Response::Process(output), window, cx);
    }

    fn ask_text(
        &mut self,
        plugin: String,
        title: String,
        multiline: bool,
        callback: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask(
            title,
            multiline,
            "",
            window,
            cx,
            move |this, text, window, cx| {
                this.respond(
                    &plugin,
                    &callback,
                    Response::Text(text.to_owned()),
                    window,
                    cx,
                )
            },
        );
    }

    /// Chiede un testo e lo passa a `then`, se l'utente conferma.
    pub fn ask(
        &mut self,
        title: String,
        multiline: bool,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &str, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.close_overlays(window, cx);
        let prompt = cx.new(|cx| TextPrompt::new(title, multiline, text, cx));
        window.focus(&prompt.focus_handle(cx), cx);
        let subscription = cx.subscribe_in(
            &prompt,
            window,
            move |this, _, event: &TextPromptEvent, window, cx| {
                this.close_overlays(window, cx);
                if let TextPromptEvent::Confirmed(text) = event {
                    then(this, text, window, cx);
                }
            },
        );
        self.prompt = Some((prompt, subscription));
    }

    fn choose(
        &mut self,
        plugin: &str,
        title: String,
        choices: Vec<Choice>,
        callback: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = choices
            .into_iter()
            .map(|choice| PaletteItem {
                title: choice.title.into(),
                source: choice.detail.into(),
                action: Box::new(AnswerPlugin {
                    plugin: plugin.to_owned(),
                    callback: callback.to_owned(),
                    text: choice.value,
                }),
            })
            .collect();
        self.close_overlays(window, cx);
        self.show_palette(items, title, window, cx);
    }

    // --- Palette e impostazioni ---

    /// Chiude ciò che copre l'editor e gli ridà il focus.
    pub fn close_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.settings = None;
        self.prompt = None;
        self.run_settings = None;
        self.compare = None;
        self.open_menu = None;
        self.submenu = None;
        self.context_menu = None;
        // Un comando dato da tastiera non deve fermare uno scaricamento o una creazione.
        self.clone = (self.clone.take()).filter(|(view, _)| view.read(cx).is_cloning());
        self.downloading = (self.downloading.take()).filter(|open| open.view.read(cx).is_running());
        self.new_project =
            (self.new_project.take()).filter(|(view, _)| view.read(cx).is_creating());
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }

    fn toggle_palette(&mut self, _: &CommandPalette, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette("Cerca un'azione", window, cx);
    }

    /// Azioni e file del progetto insieme, come il doppio shift di IntelliJ.
    fn search_everywhere(
        &mut self,
        _: &SearchEverywhere,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(palette) = self.open_palette("Cerca file e azioni", window, cx) else {
            return;
        };
        let Some((tree, _)) = &self.tree else {
            return;
        };
        let root = tree.read(cx).root().to_owned();
        // I file arrivano dopo: su un progetto grande la ricerca non deve bloccarsi.
        cx.spawn(async move |_, cx| {
            let listing = cx.background_executor().spawn({
                let root = root.clone();
                async move { project_files(&root) }
            });
            let items = listing
                .await
                .into_iter()
                .map(|file| PaletteItem {
                    title: file
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                        .into(),
                    source: file
                        .parent()
                        .map_or_else(String::new, |parent| parent.display().to_string())
                        .into(),
                    action: Box::new(OpenFile {
                        path: root.join(&file),
                    }),
                })
                .collect();
            palette
                .update(cx, |palette, cx| palette.extend(items, cx))
                .ok();
        })
        .detach();
    }

    /// Apre la palette con tutte le azioni. Se era già aperta, la chiude.
    fn open_palette(
        &mut self,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<WeakEntity<Palette>> {
        let was_open = self.palette.is_some();
        self.close_overlays(window, cx);
        if was_open {
            return None;
        }
        let items = commands::all(cx)
            .iter()
            .filter(|command| {
                !matches!(
                    command.id.as_str(),
                    "view.palette" | "view.search-everywhere"
                ) && self.is_available(&command.id, cx)
            })
            .map(|command| PaletteItem {
                title: command.title.clone().into(),
                source: match commands::shortcut(command, cx) {
                    Some(keys) => format!("{}  {keys}", command.group).into(),
                    None => command.group.clone().into(),
                },
                action: command.action.boxed_clone(),
            })
            .collect();
        Some(self.show_palette(items, placeholder, window, cx))
    }

    pub fn show_palette(
        &mut self,
        items: Vec<PaletteItem>,
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> WeakEntity<Palette> {
        let palette = cx.new(|cx| Palette::new(items, placeholder, cx));
        window.focus(&palette.focus_handle(cx), cx);
        let subscription = cx.subscribe_in(
            &palette,
            window,
            |this, _, event: &PaletteEvent, window, cx| {
                this.close_overlays(window, cx);
                if let PaletteEvent::Confirmed(action) = event {
                    window.dispatch_action(action.boxed_clone(), cx);
                }
            },
        );
        let weak = palette.downgrade();
        self.palette = Some((palette, subscription));
        weak
    }

    fn open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlays(window, cx);
        let (sdks, project) = (self.sdks.clone(), self.project(cx));
        let page = cx.new(|cx| SdkPage::new(sdks, project, cx));
        let view = cx.new(|cx| {
            let mut view = SettingsView::new(cx);
            view.sdks = Some(page);
            view
        });
        window.focus(&view.focus_handle(cx), cx);
        let subscription =
            cx.subscribe_in(&view, window, |this, _, _: &SettingsClosed, window, cx| {
                this.close_overlays(window, cx);
            });
        let external = cx.subscribe_in(&view, window, |this, _, changed, window, cx| {
            this.external_changed(changed, window, cx);
        });
        let subscription = Subscription::join(subscription, external);
        self.settings = Some((view, subscription));
    }

    fn open_sdks(&mut self, _: &OpenSdks, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(&OpenSettings, window, cx);
        if let Some((view, _)) = &self.settings {
            view.update(cx, |view, cx| view.show_sdks(window, cx));
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // Qualunque tasto chiude il menu; Esc non fa altro.
        if self.close_menus(cx) && event.keystroke.key == "escape" {
            cx.stop_propagation();
        }
    }

    // --- Disegno ---

    fn tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        let tabs = self.tabs.iter().enumerate().map(|(index, tab)| {
            let document = &tab.editor.read(cx).document;
            let marker = if document.is_modified() { "• " } else { "" };
            let name = name_of(document);
            let (source, tint) = icons::file_icon(Path::new(&name), cx);
            let editor = tab.editor.clone();
            let menu_editor = editor.clone();
            let active = index == self.active;
            let group = SharedString::from(format!("tab-{index}"));
            div()
                .id(("tab", index))
                .group(group.clone())
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h_full()
                .pl_3()
                .pr(px(6.))
                .cursor_pointer()
                .hover(move |tab| tab.bg(colors.hover))
                .when(!active, |tab| tab.text_color(colors.muted))
                .on_click(cx.listener(move |this, _, window, cx| this.activate(index, window, cx)))
                .debug_selector(|| format!("tab-{index}"))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.tab_menu(&menu_editor, event.position, cx)
                    }),
                )
                .child(icon(&source, 16., tint))
                .child(format!("{marker}{name}"))
                .child(
                    // Sulle altre schede compare passandoci sopra.
                    div()
                        .when(!active, |close| {
                            close
                                .opacity(0.)
                                .group_hover(group, |close| close.opacity(1.))
                        })
                        .child(
                            icon_button(
                                ("close-tab", index),
                                icons::CLOSE,
                                colors.muted,
                                18.,
                                colors,
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_tabs(vec![editor.clone()], window, cx);
                                },
                            )),
                        ),
                )
                .when(active, |tab| {
                    tab.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(3.))
                            .bg(colors.accent),
                    )
                })
        });
        let tabs: Vec<_> = tabs.collect();
        div()
            .id("tabs")
            .flex()
            .flex_none()
            .h(px(38.))
            .bg(colors.background)
            .border_b_1()
            .border_color(colors.hover)
            .overflow_x_scroll()
            .children(tabs)
    }

    pub fn shows_status_bar(&self, cx: &App) -> bool {
        let wanted = cx.global::<Settings>().preferences().status_bar && self.start.is_none();
        wanted || self.message.is_some() || self.update_status().is_some()
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = theme::colors(cx);
        let language = self.language_status(cx).map(|text| {
            div()
                .id("language")
                .debug_selector(|| "language".into())
                .flex_none()
                .cursor_pointer()
                .hover(move |status| status.text_color(colors.text))
                .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                    this.language_clicked(event.position(), window, cx)
                }))
                .child(text)
        });
        let update = self.update_status().map(|text| {
            div()
                .id("update")
                .debug_selector(|| "update".into())
                .flex_none()
                .cursor_pointer()
                .text_color(colors.accent)
                .on_click(cx.listener(|this, _, window, cx| this.update_clicked(window, cx)))
                .child(text)
        });
        let editor = self.editor().read(cx);
        let document = &editor.document;
        let problem = editor
            .diagnostic_at_cursor()
            .filter(|_| self.start.is_none());
        let problem = problem.map(|problem| problem.message.replace('\n', " "));
        let (line, column) = document.cursor_position();
        let path = document.path().map_or_else(
            || name_of(document),
            |path| breadcrumbs(path, self.project(cx).as_deref()),
        );
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_4()
            .h(STATUS_HEIGHT)
            .px_3()
            .bg(colors.panel)
            .border_t_1()
            .border_color(colors.border)
            .text_size(px(12.))
            .text_color(colors.muted)
            .child(match &self.message {
                Some(message) => div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if message.is_error {
                        colors.error
                    } else {
                        colors.text
                    })
                    .child(message.text.clone()),
                None => (div().flex_1().min_w_0().truncate()).child(problem.unwrap_or(path)),
            })
            .children(update)
            // Il resto riguarda l'editor, che la prima schermata copre.
            .when(self.start.is_none(), |bar| {
                bar.children(language)
                    .children(
                        self.plugin_status
                            .values()
                            .map(|text| div().flex_none().child(text.clone())),
                    )
                    .child(div().flex_none().child(format!("{line}:{column}")))
                    .child(div().flex_none().child(document.line_ending().label()))
                    .child(div().flex_none().child("UTF-8"))
            })
    }

    /// Barra in alto: menu, progetto, esecuzione e, se serve, pulsanti della finestra.
    fn top_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let framed = frame::needs_frame(window);
        let colors = theme::colors(cx);
        let workspace = cx.weak_entity();
        // Come in IntelliJ, una sfumatura ricorda in quale progetto ci si trova.
        let tint = match self.project_name(cx) {
            Some(name) => mix(colors.panel, project_color(&name), 0.22),
            None => colors.panel,
        };
        let action = |id: &'static str, source, name: &str| {
            icon_button(id, source, colors.muted, 30., colors)
                .debug_selector(|| id.into())
                .tooltip(hint(name.to_owned()))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(menu_bar::HEIGHT)
            .pr_2()
            .bg(linear_gradient(
                90.,
                linear_color_stop(tint, 0.),
                linear_color_stop(colors.panel, 0.6),
            ))
            .border_b_1()
            .border_color(colors.border)
            .when(!cfg!(target_os = "macos"), |bar| {
                bar.child(self.menu_titles(window, cx))
            })
            .child(self.project_button(cx))
            .child(match framed {
                true => frame::drag_area().into_any_element(),
                false => div().flex_1().into_any_element(),
            })
            .children(self.run_controls(window, cx))
            .when(!menu_bar::is_narrow(window), |bar| {
                bar.child(
                    action("search", icons::SEARCH, "Cerca file e azioni").on_click(
                        |_, window, cx| window.dispatch_action(Box::new(SearchEverywhere), cx),
                    ),
                )
            })
            .child(
                action("settings", icons::SETTINGS, "Impostazioni")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx)),
            )
            .when(framed, |bar| {
                bar.child(frame::controls(window, colors, move |window, cx| {
                    workspace
                        .update(cx, |this, cx| this.close_window(window, cx))
                        .ok();
                }))
            })
    }
}

/// Il quadrato colorato con le iniziali del progetto.
pub fn project_badge(name: &str, size: f32) -> impl IntoElement + use<> {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(size / 5.))
        .bg(project_color(name))
        .text_color(gpui::white())
        .text_size(px(size / 2.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(initials(name))
}

pub fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into(),
    )
}

/// Le iniziali delle prime due parole.
fn initials(name: &str) -> String {
    name.split(|letter: char| !letter.is_alphanumeric())
        .filter_map(|word| word.chars().next())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

/// Un colore che resta lo stesso a ogni avvio.
fn project_color(name: &str) -> Rgba {
    const COLORS: [u32; 8] = [
        0x3b78d8ff, 0x8a5bd6ff, 0xc0548fff, 0xc4553fff, 0xb5762aff, 0x4f8f3aff, 0x2a8f86ff,
        0x5a6bd0ff,
    ];
    let sum = name.bytes().fold(0u32, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(byte.into())
    });
    rgba(COLORS[sum as usize % COLORS.len()])
}

fn mix(from: Rgba, to: Rgba, amount: f32) -> Rgba {
    let mix = |from: f32, to: f32| from + (to - from) * amount;
    Rgba {
        r: mix(from.r, to.r),
        g: mix(from.g, to.g),
        b: mix(from.b, to.b),
        a: from.a,
    }
}

/// Il percorso a partire dal progetto, o completo per i file esterni.
fn breadcrumbs(path: &Path, project: Option<&Path>) -> String {
    let inside = project.and_then(|root| Some((root, path.strip_prefix(root).ok()?)));
    let Some((root, relative)) = inside else {
        return path.display().to_string();
    };
    std::iter::once(folder_name(root))
        .chain(
            relative
                .iter()
                .map(|part| part.to_string_lossy().into_owned()),
        )
        .collect::<Vec<_>>()
        .join("  ›  ")
}

fn is_modified(editor: &Entity<Editor>, cx: &App) -> bool {
    editor.read(cx).document.is_modified()
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

/// Cosa ne sarà delle versioni sul disco dei file che si sovrascrivono.
fn fate(kept: &[PathBuf], lost: &[PathBuf], has_history: bool) -> String {
    let names = |paths: &[PathBuf]| {
        let names: Vec<_> = paths.iter().map(|path| file_name(path)).collect();
        names.join(", ")
    };
    let why = format!(
        "la cronologia locale conserva solo file di testo leggibili, fino a {} MB",
        MAX_FILE / 1024 / 1024
    );
    match (kept, lost) {
        ([], [_]) if !has_history => "La versione che c'è ora sul disco andrà persa.".into(),
        ([], _) if !has_history => "Le versioni che ci sono ora sul disco andranno perse.".into(),
        ([_], []) => "La versione che c'è ora sul disco resta nella cronologia locale.".into(),
        (_, []) => "Le versioni che ci sono ora sul disco restano nella cronologia locale.".into(),
        ([], [_]) => format!("La versione che c'è ora sul disco andrà persa: {why}."),
        ([], _) => format!("Le versioni che ci sono ora sul disco andranno perse: {why}."),
        _ => format!(
            "Di ciò che c'è ora sul disco resta nella cronologia locale {}; andrà perso {}: {why}.",
            names(kept),
            names(lost)
        ),
    }
}

fn name_of(document: &Document) -> String {
    document
        .path()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .or_else(|| document.title().map(str::to_owned))
        .unwrap_or_else(|| "Senza titolo".into())
}

/// Riconosce lo stesso file anche attraverso collegamenti simbolici.
pub fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

impl Focusable for Workspace {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if let Some((merge, _)) = &self.merge {
            return merge.focus_handle(cx);
        }
        if let Some((clone, _)) = &self.clone {
            return clone.focus_handle(cx);
        }
        match &self.start {
            Some(start) => start.focus_handle(cx),
            None => self.editor().focus_handle(cx),
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let framed = frame::needs_frame(window);
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.background)
            .text_color(colors.text)
            .text_size(px(cx.global::<Settings>().preferences().ui_font_size))
            .capture_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(|this, _: &New, window, cx| {
                this.add_tab(Document::default(), window, cx)
            }))
            .on_action(cx.listener(|this, _: &Open, window, cx| {
                this.ask_path(false, window, cx, |this, path, window, cx| {
                    this.open_path(path, false, window, cx)
                })
            }))
            .on_action(cx.listener(|this, _: &OpenFolder, window, cx| {
                this.ask_path(true, window, cx, |this, path, window, cx| {
                    this.open_project(path, window, cx)
                })
            }))
            .on_action(cx.listener(Self::close_project))
            .on_action(cx.listener(Self::clone_project))
            .on_action(cx.listener(Self::forget_recent))
            .on_action(cx.listener(Self::choose_recent))
            .on_action(cx.listener(|this, action: &OpenRecent, window, cx| {
                this.open_project(&action.path, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Save, window, cx| {
                this.save_by_hand(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SaveAs, window, cx| {
                this.save_by_hand(true, window, cx);
            }))
            .on_action(cx.listener(Self::save_all_by_hand))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.close_tabs(vec![this.editor().clone()], window, cx)
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle_tab(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.cycle_tab(this.tabs.len() - 1, window, cx)
            }))
            .on_action(cx.listener(|this, action: &ToggleTool, window, cx| {
                this.toggle_tool(&action.id, window, cx)
            }))
            .on_action(cx.listener(|this, action: &OpenFile, window, cx| {
                this.open_path(&action.path, false, window, cx)
            }))
            .on_action(cx.listener(|this, action: &MoveTool, window, cx| {
                this.move_tool(&action.id, action.side, None, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &FocusEditor, window, cx| this.close_overlays(window, cx)),
            )
            .on_action(cx.listener(|this, menu: &EditorMenu, _, cx| this.editor_menu(menu, cx)))
            .on_action(cx.listener(Self::copy_text))
            .on_action(cx.listener(Self::file_plugin_command))
            .on_action(cx.listener(Self::local_history))
            .on_action(cx.listener(Self::recover_deleted))
            .on_action(cx.listener(Self::new_project))
            .on_action(cx.listener(Self::choose_sdk))
            .on_action(cx.listener(Self::new_terminal))
            .on_action(cx.listener(Self::choose_shell))
            .on_action(cx.listener(Self::terminal_menu))
            .on_action(cx.listener(Self::use_sdk))
            .on_action(cx.listener(Self::download_sdk))
            .on_action(cx.listener(Self::add_sdk))
            .on_action(cx.listener(Self::open_sdks))
            .on_action(cx.listener(Self::detect_project))
            .on_action(cx.listener(Self::run_file))
            .on_action(cx.listener(Self::file_command))
            .on_action(cx.listener(Self::tab_command))
            .on_action(cx.listener(Self::run_selected))
            .on_action(cx.listener(Self::choose_configuration))
            .on_action(cx.listener(Self::refuse_breakpoint))
            .on_action(cx.listener(Self::edit_configurations))
            .on_action(cx.listener(|this, _: &StopRun, _, cx| this.stop_run(cx)))
            .map(|root| self.debug_actions(root, cx))
            .on_action(
                cx.listener(|this, action: &RunConfigurationNamed, window, cx| {
                    this.selected_run = Some(action.name.clone());
                    this.run_selected(&RunSelected, window, cx)
                }),
            )
            .on_action(cx.listener(Self::restart_analysis))
            .on_action(cx.listener(Self::toggle_analysis))
            .on_action(cx.listener(Self::check_updates))
            .on_action(cx.listener(Self::format))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::replace))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_previous))
            .on_action(cx.listener(Self::search_in_project))
            .on_action(cx.listener(Self::replace_in_project))
            .on_action(cx.listener(Self::search_everywhere))
            .on_action(cx.listener(Self::toggle_palette))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::run_plugin_command))
            .on_action(cx.listener(|this, answer: &AnswerPlugin, window, cx| {
                let response = Response::Text(answer.text.clone());
                this.respond(&answer.plugin, &answer.callback, response, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Quit, window, cx| {
                this.with_changes_handled(this.all_editors(), window, cx, |_, _, cx| cx.quit());
            }))
            .map(|root| match (&self.start, framed) {
                (None, _) => root.child(self.top_bar(window, cx)),
                (Some(_), true) => root.child(self.start_title(window, cx)),
                (Some(_), false) => root,
            })
            .child(match &self.start {
                Some(start) => self.start_screen(start, window, cx).into_any_element(),
                None => div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.left_stripe(cx))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_h_0()
                                    .children(self.dock(DockSide::Left, window, cx))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .min_w_0()
                                            .on_key_down(cx.listener(Self::find_key_down))
                                            .child(self.tab_bar(cx))
                                            .children(self.find_bar(cx))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_h_0()
                                                    .child(self.editor().clone()),
                                            ),
                                    )
                                    .children(self.dock(DockSide::Right, window, cx)),
                            )
                            .children(self.dock(DockSide::Bottom, window, cx))
                            .children(self.drop_zones(cx)),
                    )
                    .children(self.right_stripe(cx))
                    .into_any_element(),
            })
            .when(self.shows_status_bar(cx), |root| {
                root.child(self.status_bar(cx))
            })
            .children(self.menu_dropdown(window, cx))
            .children(self.compare.as_ref().map(|(view, _)| view.clone()))
            .children(self.merge.as_ref().map(|(view, _)| view.clone()))
            .children(self.new_project.as_ref().map(|(view, _)| view.clone()))
            .children(self.clone.as_ref().map(|(view, _)| view.clone()))
            .children(self.palette.as_ref().map(|(palette, _)| palette.clone()))
            .children(self.run_settings.as_ref().map(|(view, _)| view.clone()))
            .children(self.prompt.as_ref().map(|(prompt, _)| prompt.clone()))
            .children(self.settings.as_ref().map(|(settings, _)| settings.clone()))
            .children(self.downloading.as_ref().map(|open| open.view.clone()))
            .children(self.resize_overlay(cx))
            .children(self.context_menu(window, cx))
            .when(framed, |root| root.children(frame::resize_handles(window)))
    }
}
