//! Finestra per creare un progetto: a sinistra le categorie, a destra le scelte di ognuna.
//! Qui ci sono i valori e ciò che fanno; [`crate::new_project_form`] li disegna.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use developme_core::{Document, Movement};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, PathPromptOptions,
    PromptButton, PromptLevel, ScrollHandle, ScrollStrategy, Subscription, Task,
    UniformListScrollHandle, Window, prelude::*,
};

use crate::{
    commands::{AddSdk, DownloadSdk},
    creation::{self, Job, Progress},
    dropdown::{Dropdown, Picked, Row as MenuRow},
    editor::Editor,
    generators::{self, Angular, Created, Order, Recipe, Vite},
    initializr::{self, BOOT, Dependency, JAVA, Metadata, Options},
    java_template::{Build, DEFAULT_GROUP, JavaProject},
    sdk::{Installed, Kind, Sdks, major},
    sdk_actions,
    settings::Settings,
    templates::{Template, package_name},
    user_templates::{self, UserTemplate},
};

/// La posizione proposta: di fianco a `near`, o nella cartella dell'utente.
pub fn default_place(near: Option<&Path>) -> String {
    let place = near.and_then(Path::parent).map(Path::to_owned);
    let place = place.or_else(dirs::home_dir).unwrap_or_default();
    place.display().to_string()
}

/// La posizione scritta dall'utente, che può cominciare con `~`.
pub fn absolute_place(place: &str) -> Result<PathBuf, String> {
    let place = match (place.strip_prefix('~'), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest.trim_start_matches(['/', '\\'])),
        _ => PathBuf::from(place),
    };
    match place.is_absolute() {
        true => Ok(place),
        false => Err("La posizione deve essere un percorso completo".into()),
    }
}

/// Il nome diventa quello di una cartella.
fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Scrivi il nome del progetto".into());
    }
    if name.contains(['/', '\\']) || name == "." || name == ".." {
        return Err("Il nome non può contenere barre".into());
    }
    if name.contains(|ch: char| ch.is_control()) {
        return Err("Il nome deve stare su una riga".into());
    }
    if cfg!(windows) && (name.contains(['<', '>', ':', '"', '|', '?', '*']) || name.ends_with('.'))
    {
        return Err("Windows non accetta questo nome per una cartella".into());
    }
    Ok(())
}

pub enum NewProjectEvent {
    Closed,
    Created {
        root: PathBuf,
        main: Option<PathBuf>,
        /// Il progetto c'è, ma `git init` non è riuscito.
        warning: Option<String>,
        /// Installare subito le dipendenze.
        install: bool,
    },
}

/// Una voce a sinistra: un linguaggio, un generatore o un modello dell'utente.
#[derive(Debug, Clone, PartialEq)]
pub enum Generator {
    Java,
    Python,
    JavaScript,
    TypeScript,
    Rust,
    Empty,
    Spring,
    Angular,
    React,
    Vue,
    Svelte,
    FastApi,
    User(UserTemplate),
    /// Non crea un progetto: salva una cartella come modello.
    SaveTemplate,
}

const GENERATORS: [Generator; 12] = [
    Generator::Java,
    Generator::Python,
    Generator::JavaScript,
    Generator::TypeScript,
    Generator::Rust,
    Generator::Empty,
    Generator::Spring,
    Generator::Angular,
    Generator::React,
    Generator::Vue,
    Generator::Svelte,
    Generator::FastApi,
];

impl Generator {
    pub fn id(&self) -> String {
        let id = match self {
            Self::Java => "java",
            Self::Python => "python",
            Self::JavaScript => "javascript",
            Self::TypeScript => "typescript",
            Self::Rust => "rust",
            Self::Empty => "empty",
            Self::Spring => "spring",
            Self::Angular => "angular",
            Self::React => "react",
            Self::Vue => "vue",
            Self::Svelte => "svelte",
            Self::FastApi => "fastapi",
            Self::User(template) => {
                let folder = template.folder.file_name().unwrap_or_default();
                return format!("user-{}", folder.to_string_lossy());
            }
            Self::SaveTemplate => "save-template",
        };
        id.into()
    }

    pub fn title(&self) -> String {
        let title = match self {
            Self::Java => "Java",
            Self::Python => "Python",
            Self::JavaScript => "JavaScript",
            Self::TypeScript => "TypeScript",
            Self::Rust => "Rust",
            Self::Empty => "Progetto vuoto",
            Self::Spring => "Spring Boot",
            Self::Angular => "Angular",
            Self::React => "React",
            Self::Vue => "Vue",
            Self::Svelte => "Svelte",
            Self::FastApi => "FastAPI",
            Self::User(template) => &template.title,
            Self::SaveTemplate => "Salva una cartella…",
        };
        title.into()
    }

    /// Il titolo sotto cui sta nell'elenco.
    pub fn group(&self) -> &'static str {
        match self {
            Self::Java
            | Self::Python
            | Self::JavaScript
            | Self::TypeScript
            | Self::Rust
            | Self::Empty => "Nuovo progetto",
            Self::Spring
            | Self::Angular
            | Self::React
            | Self::Vue
            | Self::Svelte
            | Self::FastApi => "Generatori",
            Self::User(_) | Self::SaveTemplate => "I miei modelli",
        }
    }
}

// --- I controlli della finestra ---

pub const NAME: usize = 0;
pub const PLACE: usize = 1;
pub const GROUP: usize = 2;
pub const ARTIFACT: usize = 3;
pub const PACKAGE: usize = 4;
/// La ricerca tra le dipendenze.
pub const SEARCH: usize = 5;
/// Per salvare un modello: la cartella, il suo nome e quello da sostituire.
pub const SOURCE: usize = 6;
pub const TITLE: usize = 7;
pub const REPLACE: usize = 8;
const FIELDS: usize = 9;

/// Un controllo del modulo, nell'ordine in cui Tab li attraversa.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Item {
    Field(usize),
    Choice(&'static str),
    /// Una versione, in una tendina.
    Menu(&'static str),
    Switch(&'static str),
}

/// Un valore tra pochi.
pub struct Choice {
    pub values: Vec<(String, String)>,
    pub selected: usize,
    pub focus: FocusHandle,
}

pub struct Switch {
    pub on: bool,
    pub focus: FocusHandle,
}

pub const GIT: &str = "git";
pub const INSTALL: &str = "install";
/// Mostra i controlli che servono di rado.
pub const ADVANCED: &str = "advanced";
const SAMPLE: &str = "sample";
const ESLINT: &str = "eslint";
const SWITCHES: [(&str, bool); 8] = [
    (SAMPLE, true),
    (ESLINT, false),
    (ADVANCED, false),
    ("routing", true),
    ("ssr", false),
    ("tests", true),
    (INSTALL, true),
    (GIT, true),
];

const STYLES: [(&str, &str); 5] = [
    ("css", "CSS"),
    ("scss", "SCSS"),
    ("sass", "Sass"),
    ("less", "Less"),
    ("tailwind", "Tailwind"),
];
const SCRIPTS: [(&str, &str); 2] = [("ts", "TypeScript"), ("js", "JavaScript")];
const RUNNERS: [(&str, &str); 2] = [("node", "Semplice, con Node"), ("vite", "Vite")];
const DSLS: [(&str, &str); 2] = [("groovy", "Groovy"), ("kotlin", "Kotlin")];

pub const BUILD: &str = "build";
pub const DSL: &str = "dsl";
pub const JDK: &str = "jdk";
pub const NODE: &str = "node";
/// Le versioni, in un elenco a tendina, e il nome che ha nei test.
const MENUS: [(&str, Kind, &str); 3] = [
    (JDK, Kind::Java, "choice-jdk"),
    (NODE, Kind::Node, "choice-node"),
    (JAVA, Kind::Java, "choice-java"),
];

/// Le scelte fisse. Ogni categoria ha le proprie, così tornandoci si ritrovano.
const CHOICES: [(&str, &[(&str, &str)]); 11] = [
    (
        BUILD,
        &[
            ("none", "Nessuno"),
            ("maven", "Maven"),
            ("gradle", "Gradle"),
        ],
    ),
    (DSL, &DSLS),
    (
        "python-tool",
        &[
            ("pip", "pip (venv)"),
            ("uv", "uv"),
            ("poetry", "Poetry"),
            ("pipenv", "Pipenv"),
            ("pdm", "PDM"),
            ("hatch", "Hatch"),
            ("conda", "conda"),
        ],
    ),
    ("javascript-with", &RUNNERS),
    ("typescript-with", &RUNNERS),
    ("crate", &[("bin", "Eseguibile"), ("lib", "Libreria")]),
    (
        "angular-with",
        &[("cli", "Angular CLI"), ("minimal", "Minimo, senza rete")],
    ),
    ("style", &STYLES),
    ("react-script", &SCRIPTS),
    ("vue-script", &SCRIPTS),
    ("svelte-script", &SCRIPTS),
];

/// Ciò che si sa del servizio di Spring.
pub enum Service {
    /// Non lo si è ancora scelto: la rete non si è usata.
    Unknown,
    Loading {
        _job: Job,
        _reading: Task<()>,
    },
    Failed(String),
    Ready(Metadata),
}

pub enum Row {
    Header(String),
    /// La posizione tra le dipendenze del servizio.
    Dependency(usize),
}

/// I programmi e le cartelle che servono alla finestra. Nei test sono finti.
#[derive(Clone)]
pub struct Tools {
    pub sdks: Sdks,
    /// Dove cercare `npx` e `java`.
    pub programs: Vec<PathBuf>,
    pub site: String,
    /// Dove stanno i modelli dell'utente.
    pub templates: PathBuf,
}

impl Tools {
    pub fn new(sdks: Sdks, programs: Vec<PathBuf>, cx: &App) -> Self {
        Self {
            sdks,
            programs,
            site: initializr::SITE.into(),
            templates: user_templates::directory(cx.global::<Settings>().directory()),
        }
    }
}

pub struct NewProject {
    pub tools: Tools,
    pub fields: [Entity<Editor>; FIELDS],
    /// Il nome dell'artefatto e il package proposti: finché restano questi, seguono gli altri.
    proposed: [String; 2],
    pub choices: BTreeMap<&'static str, Choice>,
    pub switches: BTreeMap<&'static str, Switch>,
    /// L'installazione delle dipendenze scelta per ogni tipo di progetto.
    installs: BTreeMap<String, bool>,
    pub generators: Vec<Generator>,
    pub generator: usize,
    pub service: Service,
    /// Le generazioni dei JDK installati.
    pub jdks: Vec<u64>,
    pub menus: BTreeMap<&'static str, Entity<Dropdown>>,
    /// Il JDK e il Node scelti, come si scrivono in `.devme`. Vuoto: nessuna scelta.
    picked: BTreeMap<&'static str, String>,
    /// Java e Node del sistema, quando si sanno.
    system: [Option<Installed>; 2],
    /// Gli identificatori delle dipendenze scelte, nell'ordine in cui lo sono state.
    pub chosen: Vec<String>,
    /// La riga su cui agisce Invio nella ricerca, e il testo cercato quando si è scelta.
    pub highlighted: Option<usize>,
    searched: String,
    running: Option<(Job, Task<()>)>,
    pub status: Option<String>,
    pub error: Option<String>,
    prompting: bool,
    /// Il cursore sull'elenco delle categorie.
    pub list: FocusHandle,
    pub list_scroll: ScrollHandle,
    pub form_scroll: ScrollHandle,
    pub rows_scroll: UniformListScrollHandle,
    _fields_changed: Vec<Subscription>,
}

impl EventEmitter<NewProjectEvent> for NewProject {}

fn choice(values: &[(&str, &str)], cx: &App) -> Choice {
    let owned = |(id, name): &(&str, &str)| ((*id).to_owned(), (*name).to_owned());
    Choice {
        values: values.iter().map(owned).collect(),
        selected: 0,
        focus: cx.focus_handle(),
    }
}

impl NewProject {
    /// `near` è il progetto aperto: il nuovo va di fianco.
    pub fn new(
        near: Option<&Path>,
        tools: Tools,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let fields: [_; FIELDS] = std::array::from_fn(|field| {
            let text = match field {
                PLACE => default_place(near),
                GROUP => DEFAULT_GROUP.into(),
                _ => String::new(),
            };
            cx.new(|cx| Editor::field(&text, cx))
        });
        let changed = fields.iter().map(|field| {
            cx.observe_in(field, window, |this, _, window, cx| {
                this.field_changed(window, cx)
            })
        });
        let changed = changed.collect();
        cx.on_app_quit(|this, _| {
            if let Some((job, _)) = this.running.take() {
                job.abort();
            }
            if let Service::Loading { _job: job, .. } = &this.service {
                job.abort();
            }
            async {}
        })
        .detach();
        let switches = SWITCHES.map(|(id, on)| {
            let focus = cx.focus_handle();
            (id, Switch { on, focus })
        });
        let mut this = Self {
            tools,
            fields,
            proposed: Default::default(),
            choices: CHOICES.map(|(id, values)| (id, choice(values, cx))).into(),
            switches: switches.into(),
            installs: BTreeMap::new(),
            generators: Vec::new(),
            generator: 0,
            service: Service::Unknown,
            jdks: Vec::new(),
            menus: BTreeMap::new(),
            picked: BTreeMap::new(),
            system: [None, None],
            chosen: Vec::new(),
            highlighted: None,
            searched: String::new(),
            running: None,
            status: None,
            error: None,
            prompting: false,
            list: cx.focus_handle(),
            list_scroll: ScrollHandle::new(),
            form_scroll: ScrollHandle::new(),
            rows_scroll: UniformListScrollHandle::new(),
            _fields_changed: changed,
        };
        if let Some(dsl) = this.choices.get_mut(DSL) {
            dsl.selected = 1;
        }
        for (id, kind, selector) in MENUS {
            let menu = cx.new(|cx| Dropdown::new(selector, cx));
            let picked = cx.subscribe_in(&menu, window, move |this, _, picked, window, cx| {
                this.menu_picked(id, kind, picked, window, cx)
            });
            this._fields_changed.push(picked);
            this.menus.insert(id, menu);
        }
        this.list_sdks(cx);
        this.find_system(cx);
        this.list_generators(&GENERATORS[0]);
        this
    }

    pub fn is_creating(&self) -> bool {
        self.running.is_some()
    }

    pub fn text(&self, field: usize, cx: &App) -> String {
        let text = self.fields[field].read(cx).document.text();
        text.trim().to_owned()
    }

    fn set_text(&self, field: usize, text: &str, window: &Window, cx: &mut Context<Self>) {
        self.fields[field].update(cx, |editor, cx| {
            editor.set_document(Document::new(text), window, cx);
            cx.notify();
        });
    }

    /// Rilegge i modelli dell'utente e sceglie `selected`, se c'è ancora.
    fn list_generators(&mut self, selected: &Generator) {
        let user = user_templates::list(&self.tools.templates);
        self.generators = GENERATORS
            .into_iter()
            .chain(user.into_iter().map(Generator::User))
            .chain([Generator::SaveTemplate])
            .collect();
        let position = self.generators.iter().position(|one| one == selected);
        self.generator = position.unwrap_or(0);
    }

    /// Legge le versioni installate e le mostra nelle tendine.
    pub fn list_sdks(&mut self, cx: &mut Context<Self>) {
        let installed = self.tools.sdks.installed(Kind::Java);
        self.jdks = (installed.iter())
            .filter_map(|jdk| major(&jdk.version))
            .collect();
        for (id, kind, _) in MENUS {
            let rows = match (id, kind) {
                (JAVA, _) => self.spring_rows(&installed),
                (_, Kind::Java) => {
                    sdk_actions::rows(kind, &self.tools.sdks, self.system[0].as_ref())
                }
                _ => sdk_actions::rows(kind, &self.tools.sdks, self.system[1].as_ref()),
            };
            let value = self.value(id).to_owned();
            self.menus[id].update(cx, |menu, cx| menu.show(rows, &value, cx));
        }
        cx.notify();
    }

    /// Le generazioni che offre il servizio, ognuna con il JDK che si userebbe.
    fn spring_rows(&self, installed: &[Installed]) -> Vec<MenuRow> {
        let Some(choice) = self.choices.get(JAVA) else {
            return Vec::new();
        };
        let versions = choice.values.iter().map(|(id, name)| {
            let same = |jdk: &&Installed| major(&jdk.version) == major(id);
            let detail = match installed.iter().find(same) {
                Some(jdk) => format!("{} · {}", jdk.name(), jdk.home.display()),
                None => "non installato".into(),
            };
            MenuRow::choice(id, name, detail)
        });
        versions.chain(sdk_actions::actions(Kind::Java)).collect()
    }

    fn find_system(&mut self, cx: &mut Context<Self>) {
        let sdks = self.tools.sdks.clone();
        let found = cx.background_spawn(async move {
            [Kind::Java, Kind::Node].map(|kind| sdks.system_version(kind))
        });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                this.system = found;
                this.list_sdks(cx);
            })
            .ok();
        })
        .detach();
    }

    fn menu_picked(
        &mut self,
        id: &'static str,
        kind: Kind,
        Picked(value): &Picked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match value.as_str() {
            sdk_actions::DOWNLOAD => {
                // Di Spring si sa già quale serve.
                let version = (id == JAVA).then(|| self.value(JAVA).to_owned());
                window.dispatch_action(Box::new(DownloadSdk { kind, version }), cx);
            }
            sdk_actions::ADD => window.dispatch_action(Box::new(AddSdk { kind }), cx),
            value => self.pick(id, value, cx),
        }
    }

    /// Sceglie una versione tra quelle di una tendina.
    pub fn pick(&mut self, id: &'static str, value: &str, cx: &mut Context<Self>) {
        match self.choices.get_mut(id) {
            Some(choice) => {
                let index = choice.values.iter().position(|(one, _)| one == value);
                choice.selected = index.unwrap_or(choice.selected);
            }
            None => drop(self.picked.insert(id, value.to_owned())),
        }
        self.error = None;
        self.list_sdks(cx);
    }

    /// Una versione appena scaricata o aggiunta: si sceglie da sola.
    pub fn sdk_ready(&mut self, kind: Kind, sdk: &Installed, cx: &mut Context<Self>) {
        let value = self.tools.sdks.choice(kind, sdk);
        match kind {
            Kind::Java if *self.current() == Generator::Spring => {
                let version = major(&sdk.version).unwrap_or_default().to_string();
                self.pick(JAVA, &version, cx);
                if self.value(JAVA) != version {
                    self.error = Some(format!("Spring Boot non offre Java {version}"));
                }
            }
            Kind::Java => self.pick(JDK, &value, cx),
            _ => self.pick(NODE, &value, cx),
        }
    }

    /// La versione da scrivere in `.devme`, se la si è scelta e la categoria la usa.
    fn written(&self, id: &'static str) -> Option<String> {
        let value = self.value(id);
        let shown = self.items().contains(&Item::Menu(id));
        (shown && !value.is_empty()).then(|| value.to_owned())
    }

    pub fn current(&self) -> &Generator {
        &self.generators[self.generator]
    }

    pub fn choose_generator(&mut self, index: usize, cx: &mut Context<Self>) {
        self.generator = index;
        self.error = None;
        self.status = None;
        self.list_scroll.scroll_to_item(index);
        self.form_scroll.scroll_to_item(0);
        self.update_install();
        if *self.current() == Generator::Spring && matches!(self.service, Service::Unknown) {
            self.load_service(cx);
        }
        cx.notify();
    }

    /// Il modello incluso che corrisponde alle scelte, se è uno di quelli.
    pub fn template(&self) -> Option<&'static Template> {
        let id = match self.current() {
            Generator::Empty => "empty",
            Generator::Python => &format!("python-{}", self.value("python-tool")),
            Generator::FastApi => "python-fastapi",
            Generator::JavaScript if self.value("javascript-with") == "node" => "javascript",
            Generator::TypeScript if self.value("typescript-with") == "node" => "typescript",
            Generator::Rust if self.value("crate") == "lib" => "rust-lib",
            Generator::Rust => "rust",
            Generator::Angular if self.value("angular-with") == "minimal" => "angular",
            _ => return None,
        };
        Template::find(id)
    }

    /// Se il progetto lo crea un programma di npm.
    fn uses_npx(&self) -> bool {
        match self.current() {
            Generator::Angular | Generator::JavaScript | Generator::TypeScript => {
                self.template().is_none()
            }
            Generator::React | Generator::Vue | Generator::Svelte => true,
            _ => false,
        }
    }

    /// Se ha dipendenze da installare dopo la creazione, e se proporlo.
    pub fn installs(&self) -> Option<bool> {
        match self.template() {
            Some(template) => template.installs,
            None => self.uses_npx().then_some(true),
        }
    }

    /// Distingue i tipi di progetto che installano dipendenze diverse.
    fn variant(&self) -> String {
        let template = self.template().map_or("", |template| template.id);
        format!("{} {template}", self.current().id())
    }

    fn update_install(&mut self) {
        let wanted = self.installs.get(&self.variant()).copied();
        let on = wanted.or(self.installs()).unwrap_or(false);
        if let Some(install) = self.switches.get_mut(INSTALL) {
            install.on = on;
        }
    }

    /// I controlli della categoria scelta, dall'alto in basso.
    pub fn items(&self) -> Vec<Item> {
        let mut items = vec![Item::Field(NAME), Item::Field(PLACE), Item::Switch(GIT)];
        match self.current() {
            Generator::SaveTemplate => {
                return [SOURCE, TITLE, REPLACE].map(Item::Field).to_vec();
            }
            Generator::Java => {
                items.push(Item::Choice(BUILD));
                if self.value(BUILD) == "gradle" {
                    items.push(Item::Choice(DSL));
                }
                items.extend([Item::Menu(JDK), Item::Switch(SAMPLE)]);
                if self.value(BUILD) != "none" {
                    items.push(Item::Switch(ADVANCED));
                    if self.is_on(ADVANCED) {
                        items.extend([GROUP, ARTIFACT].map(Item::Field));
                    }
                }
            }
            Generator::Python => items.push(Item::Choice("python-tool")),
            Generator::JavaScript => items.push(Item::Choice("javascript-with")),
            Generator::TypeScript => items.push(Item::Choice("typescript-with")),
            Generator::Rust => items.push(Item::Choice("crate")),
            Generator::Spring => {
                if let Service::Ready(found) = &self.service {
                    items.extend([GROUP, ARTIFACT, PACKAGE].map(Item::Field));
                    items.extend(found.choices.iter().map(|one| match one.id {
                        JAVA => Item::Menu(JAVA),
                        id => Item::Choice(id),
                    }));
                    items.push(Item::Field(SEARCH));
                }
            }
            Generator::Angular => {
                items.push(Item::Choice("angular-with"));
                if self.uses_npx() {
                    items.push(Item::Choice("style"));
                    items.extend(["routing", "ssr", "tests"].map(Item::Switch));
                }
            }
            Generator::React => {
                items.extend([Item::Choice("react-script"), Item::Switch(ESLINT)]);
            }
            Generator::Vue => items.push(Item::Choice("vue-script")),
            Generator::Svelte => items.push(Item::Choice("svelte-script")),
            Generator::Empty | Generator::FastApi | Generator::User(_) => {}
        }
        if matches!(
            self.current(),
            Generator::JavaScript
                | Generator::TypeScript
                | Generator::Angular
                | Generator::React
                | Generator::Vue
                | Generator::Svelte
        ) {
            items.push(Item::Menu(NODE));
        }
        if self.installs().is_some() {
            items.push(Item::Switch(INSTALL));
        }
        items
    }

    pub fn focus_of(&self, item: Item, cx: &App) -> FocusHandle {
        match item {
            Item::Field(field) => self.fields[field].focus_handle(cx),
            Item::Choice(id) => self.choices[id].focus.clone(),
            Item::Menu(id) => self.menus[id].focus_handle(cx),
            Item::Switch(id) => self.switches[id].focus.clone(),
        }
    }

    pub fn select(&mut self, id: &'static str, index: usize, cx: &mut Context<Self>) {
        if let Some(choice) = self.choices.get_mut(id) {
            choice.selected = index;
        }
        self.update_install();
        self.error = None;
        cx.notify();
    }

    pub fn toggle(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let variant = self.variant();
        if let Some(switch) = self.switches.get_mut(id) {
            switch.on = !switch.on;
            if id == INSTALL {
                self.installs.insert(variant, switch.on);
            }
        }
        cx.notify();
    }

    pub fn is_on(&self, id: &str) -> bool {
        self.switches[id].on
    }

    pub fn value(&self, id: &str) -> &str {
        if let Some(value) = self.picked.get(id) {
            return value;
        }
        let choice = self.choices.get(id);
        let value = choice.and_then(|choice| choice.values.get(choice.selected));
        value.map_or("", |(id, _)| id)
    }

    // --- Campi che dipendono da altri ---

    fn field_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.follow(ARTIFACT, window, cx);
        self.follow(PACKAGE, window, cx);
        let searched = self.text(SEARCH, cx);
        if searched != self.searched {
            self.highlighted = (!searched.is_empty())
                .then(|| self.next_dependency(None, 1, cx))
                .flatten();
            self.searched = searched;
            self.rows_scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    /// Aggiorna un campo che l'utente non ha cambiato.
    fn follow(&mut self, field: usize, window: &mut Window, cx: &mut Context<Self>) {
        let old = &mut self.proposed[field - ARTIFACT];
        let current = self.fields[field].read(cx).document.text();
        if current != *old {
            return;
        }
        let new = match field {
            ARTIFACT if self.text(NAME, cx).is_empty() => String::new(),
            ARTIFACT => package_name(&self.text(NAME, cx)),
            _ => initializr::package_of(&self.text(GROUP, cx), &self.text(ARTIFACT, cx)),
        };
        if new != current {
            self.proposed[field - ARTIFACT] = new.clone();
            self.set_text(field, &new, window, cx);
        }
    }

    // --- Spring ---

    pub fn load_service(&mut self, cx: &mut Context<Self>) {
        let site = self.tools.site.clone();
        let (job, events) = creation::spawn(move |control| initializr::metadata(control, &site));
        // La finestra serve a scrivere il gruppo proposto.
        let reading = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let Progress::Finished(result) = event else {
                    continue;
                };
                this.update(cx, |this, cx| {
                    let old = std::mem::replace(&mut this.service, Service::Unknown);
                    // Questo lavoro è ancora in corso: lasciandolo cadere si fermerebbe qui.
                    if let Service::Loading { _reading, .. } = old {
                        _reading.detach();
                    }
                    match result {
                        Ok(found) => this.service_ready(found, cx),
                        Err(error) => this.service = Service::Failed(error),
                    }
                    cx.notify();
                })
                .ok();
                break;
            }
        });
        self.service = Service::Loading {
            _job: job,
            _reading: reading,
        };
        cx.notify();
    }

    fn service_ready(&mut self, found: Metadata, cx: &mut Context<Self>) {
        for Options {
            id,
            values,
            default,
        } in &found.choices
        {
            let mut selected = *default;
            if *id == JAVA {
                let has = |index: usize| {
                    let version = values.get(index).and_then(|(id, _)| major(id));
                    version.is_some_and(|version| self.jdks.contains(&version))
                };
                // Meglio una versione che si può già usare.
                if !has(selected) {
                    let usable = (0..values.len()).filter(|index| has(*index));
                    let newest = usable.max_by_key(|index| major(&values[*index].0));
                    selected = newest.unwrap_or(selected);
                }
            }
            let choice = Choice {
                values: values.clone(),
                selected,
                focus: cx.focus_handle(),
            };
            self.choices.insert(id, choice);
        }
        if self.text(GROUP, cx).is_empty() {
            // Il cursore non c'è ancora stato: il campo si può sostituire.
            let group = found.group.clone();
            self.fields[GROUP].update(cx, |editor, cx| {
                editor.document = Document::new(&group);
                cx.notify();
            });
        }
        self.service = Service::Ready(found);
        self.list_sdks(cx);
    }

    pub fn dependencies(&self) -> &[Dependency] {
        match &self.service {
            Service::Ready(found) => &found.dependencies,
            _ => &[],
        }
    }

    /// Le righe dell'elenco delle dipendenze: quelle trovate, sotto la loro categoria.
    pub fn rows(&self, cx: &App) -> Vec<Row> {
        let wanted = self.text(SEARCH, cx).to_lowercase();
        let words: Vec<_> = wanted.split_whitespace().collect();
        let mut rows = Vec::new();
        let mut group = None;
        for (index, one) in self.dependencies().iter().enumerate() {
            let all = [&one.name, &one.id, &one.group, &one.description];
            let all = all.map(|text| text.to_lowercase()).join("\n");
            if !words.iter().all(|word| all.contains(word)) {
                continue;
            }
            if group != Some(&one.group) {
                group = Some(&one.group);
                rows.push(Row::Header(one.group.clone()));
            }
            rows.push(Row::Dependency(index));
        }
        rows
    }

    /// La riga di una dipendenza dopo `from`, o prima se `step` è negativo.
    fn next_dependency(&self, from: Option<usize>, step: isize, cx: &App) -> Option<usize> {
        let rows = self.rows(cx);
        let mut at = from.map_or(Some(0), |from| from.checked_add_signed(step));
        while let Some(index) = at {
            match rows.get(index)? {
                Row::Dependency(_) => return Some(index),
                Row::Header(_) => at = index.checked_add_signed(step),
            }
        }
        None
    }

    fn move_highlight(&mut self, step: isize, cx: &mut Context<Self>) {
        let next = self.next_dependency(self.highlighted, step, cx);
        if next.is_some() {
            self.highlighted = next;
        } else if step < 0 {
            // Da qui Invio torna a creare il progetto.
            self.highlighted = None;
        }
        // Con il titolo della categoria, quando c'è spazio.
        let shown = self.highlighted.unwrap_or(0).saturating_sub(1);
        let shown = if step < 0 {
            shown
        } else {
            self.highlighted.unwrap_or(0)
        };
        self.rows_scroll
            .scroll_to_item(shown, ScrollStrategy::Nearest);
        cx.notify();
    }

    pub fn toggle_dependency(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.chosen.iter().position(|chosen| chosen == id) {
            Some(index) => drop(self.chosen.remove(index)),
            None => self.chosen.push(id.to_owned()),
        }
        self.error = None;
        cx.notify();
    }

    fn spring(&self, cx: &App) -> Result<Recipe, String> {
        let Service::Ready(found) = &self.service else {
            return Err("Servono le informazioni di Spring Initializr: aspetta o riprova".into());
        };
        let [group, artifact, package] =
            [GROUP, ARTIFACT, PACKAGE].map(|field| self.text(field, cx));
        initializr::check_names(&group, &artifact, &package)?;
        let boot = self.value(BOOT);
        let chosen = |one: &&Dependency| self.chosen.contains(&one.id);
        let refused = (found.dependencies.iter())
            .filter(chosen)
            .find(|one| !one.is_compatible(boot));
        if let Some(Dependency {
            name,
            range: Some(range),
            ..
        }) = refused
        {
            return Err(format!(
                "{name} non funziona con Spring Boot {boot}: serve {}. Toglila o cambia versione",
                range.describe()
            ));
        }
        let choices = found.choices.iter();
        let mut parameters: Vec<_> = choices
            .map(|one| (one.id, self.value(one.id).to_owned()))
            .collect();
        parameters.extend([
            ("groupId", group),
            ("artifactId", artifact),
            ("name", self.text(NAME, cx)),
            ("packageName", package),
        ]);
        if !self.chosen.is_empty() {
            parameters.push(("dependencies", self.chosen.join(",")));
        }
        Ok(Recipe::Spring {
            site: self.tools.site.clone(),
            parameters,
        })
    }

    // --- Creare ---

    pub fn root(&self, cx: &App) -> Result<PathBuf, String> {
        let name = self.text(NAME, cx);
        check_name(&name)?;
        Ok(absolute_place(&self.text(PLACE, cx))?.join(name))
    }

    /// Gli argomenti di `npx`, per i progetti che lo usano.
    pub fn npx(&self, cx: &App) -> Option<Vec<String>> {
        if !self.uses_npx() {
            return None;
        }
        let name = self.text(NAME, cx);
        let (framework, typescript) = match self.current() {
            Generator::Angular => {
                let options = Angular {
                    style: self.value("style").into(),
                    routing: self.is_on("routing"),
                    ssr: self.is_on("ssr"),
                    tests: self.is_on("tests"),
                };
                return Some(generators::angular(&name, &options));
            }
            Generator::React => ("react", self.value("react-script") == "ts"),
            Generator::Vue => ("vue", self.value("vue-script") == "ts"),
            Generator::Svelte => ("svelte", self.value("svelte-script") == "ts"),
            other => ("vanilla", *other == Generator::TypeScript),
        };
        let options = Vite {
            framework,
            typescript,
            eslint: framework == "react" && self.is_on(ESLINT),
        };
        Some(generators::vite(&name, &options))
    }

    pub fn build(&self) -> Build {
        match self.value(BUILD) {
            "maven" => Build::Maven,
            "gradle" => Build::Gradle {
                kotlin: self.value(DSL) == "kotlin",
            },
            _ => Build::None,
        }
    }

    fn java(&mut self, cx: &App) -> Result<Recipe, String> {
        let project = JavaProject {
            build: self.build(),
            group: self.text(GROUP, cx),
            artifact: self.text(ARTIFACT, cx),
            // Con il predefinito non si sa quale sarà: come sempre, la più diffusa.
            jdk: major(self.value(JDK)),
            sample: self.is_on(SAMPLE),
        };
        match project.package() {
            Some(package) => {
                let checked = initializr::check_names(&project.group, &project.artifact, &package);
                if let (Err(_), Some(advanced)) = (&checked, self.switches.get_mut(ADVANCED)) {
                    // L'errore riguarda campi che possono essere nascosti.
                    advanced.on = true;
                }
                checked?;
            }
            None if project.jdk.is_some_and(|jdk| jdk < 11) => {
                return Err("Senza un sistema di build serve Java 11 o successivo".into());
            }
            None => {}
        }
        Ok(Recipe::Java(project))
    }

    fn order(&mut self, cx: &App) -> Result<Order, String> {
        let root = self.root(cx)?;
        creation::check_free(&root)?;
        let recipe = match self.current() {
            Generator::Java => self.java(cx)?,
            Generator::Spring => self.spring(cx)?,
            Generator::User(template) => Recipe::User(template.clone()),
            _ => match (self.template(), self.npx(cx)) {
                (Some(template), _) => Recipe::Bundled(template),
                (None, Some(arguments)) => Recipe::Npx(arguments),
                (None, None) => return Err("Scegli da cosa partire".into()),
            },
        };
        Ok(Order {
            recipe,
            name: self.text(NAME, cx),
            root,
            git: self.is_on(GIT),
            sdks: self.tools.sdks.clone(),
            java: self.written(JDK),
            node: self.written(NODE),
            programs: self.tools.programs.clone(),
        })
    }

    /// L'azione principale della finestra.
    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.is_creating() {
            return;
        }
        self.status = None;
        if *self.current() == Generator::SaveTemplate {
            self.save_template(cx);
            return;
        }
        let order = match self.order(cx) {
            Ok(order) => order,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let root = order.root.clone();
        let install = self.installs().is_some() && self.is_on(INSTALL);
        let work = move |control: &creation::Control| generators::make(control, &order);
        self.start(work, cx, move |_, created, cx| {
            let Created { main, warning } = created;
            cx.emit(NewProjectEvent::Created {
                root,
                main,
                warning,
                install,
            });
        });
    }

    fn save_template(&mut self, cx: &mut Context<Self>) {
        let [source, title, replace] = [SOURCE, TITLE, REPLACE].map(|field| self.text(field, cx));
        let checked = match (source.as_str(), title.as_str()) {
            ("", _) => Err("Scegli la cartella da salvare".into()),
            (_, "") => Err("Scrivi il nome del modello".into()),
            _ => absolute_place(&source),
        };
        let source = match checked {
            Ok(source) => source,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let directory = self.tools.templates.clone();
        let work = move |control: &creation::Control| {
            control.say("Copio i file…");
            user_templates::save(control, &directory, &source, &title, &replace)
        };
        self.start(work, cx, |this, saved, cx| {
            let status = format!("Modello «{}» salvato", saved.title);
            this.list_generators(&Generator::User(saved));
            this.choose_generator(this.generator, cx);
            this.status = Some(status);
        });
    }

    fn start<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&creation::Control) -> Result<T, String> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let (job, events) = creation::spawn(work);
        let reading = cx.spawn(async move |this, cx| {
            let mut done = Some(done);
            while let Ok(event) = events.recv().await {
                let updated = this.update(cx, |this, cx| {
                    match event {
                        // Dopo Annulla conta solo l'esito.
                        Progress::Text(text) => this.status = Some(text),
                        Progress::Finished(result) => {
                            this.status = None;
                            // Contiene l'attività che sta girando.
                            if let Some((_, reading)) = this.running.take() {
                                reading.detach();
                            }
                            match (result, done.take()) {
                                (Ok(made), Some(done)) => done(this, made, cx),
                                (Err(error), _) => this.error = Some(error),
                                (Ok(_), None) => {}
                            }
                        }
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        self.error = None;
        self.running = Some((job, reading));
        cx.notify();
    }

    /// Ferma la creazione, che toglie ciò che ha fatto; se non c'è, chiude la finestra.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        match self.running.take() {
            Some(_) => {
                self.status = None;
                self.error = Some("Creazione annullata".into());
            }
            None => cx.emit(NewProjectEvent::Closed),
        }
        cx.notify();
    }

    // --- Modelli dell'utente ---

    pub fn ask_removal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Generator::User(template) = self.current().clone() else {
            return;
        };
        if self.prompting || self.is_creating() {
            return;
        }
        self.prompting = true;
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Eliminare il modello «{}»?", template.title),
            Some("I progetti già creati restano come sono."),
            &[
                PromptButton::new("Elimina"),
                PromptButton::Cancel("Annulla".into()),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            this.update(cx, |this, cx| {
                this.prompting = false;
                if answer != Ok(0) {
                    return;
                }
                let removed = template.remove();
                this.list_generators(&GENERATORS[0]);
                this.choose_generator(this.generator, cx);
                this.error = removed
                    .err()
                    .map(|error| format!("Modello non eliminato: {error}"));
            })
            .ok();
        })
        .detach();
    }

    /// Sceglie una cartella per il campo `field`.
    pub fn browse(&mut self, field: usize, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = paths.await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            this.set_text(field, &path.display().to_string(), window, cx);
                            if field == SOURCE {
                                this.suggest_template(path, window, cx);
                            }
                        }
                    }
                    Ok(Err(error)) => this.error = Some(format!("{error:#}")),
                    Ok(Ok(None)) | Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Propone i nomi per il modello di una cartella, dove non ce ne sono già.
    fn suggest_template(&mut self, source: &Path, window: &Window, cx: &mut Context<Self>) {
        let (title, replace) = user_templates::suggestions(source);
        for (field, text) in [(TITLE, title), (REPLACE, replace)] {
            if self.text(field, cx).is_empty() {
                self.set_text(field, &text, window, cx);
            }
        }
    }

    // --- Tastiera ---

    pub fn move_focus(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.items();
        // Dopo l'ultimo controllo viene l'elenco delle categorie.
        let count = items.len() + 1;
        let focused = |item: &Item| self.focus_of(*item, cx).is_focused(window);
        let current = items.iter().position(focused);
        let current = current.unwrap_or(items.len());
        let next = (current + if back { count - 1 } else { 1 }) % count;
        let focus = match items.get(next) {
            Some(item) => {
                self.form_scroll.scroll_to_item(next);
                self.focus_of(*item, cx)
            }
            None => {
                self.list_scroll.scroll_to_item(self.generator);
                self.list.clone()
            }
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Se il controllo con il cursore non c'è più, i tasti non arriverebbero a nessuno.
    pub fn keep_focus(&self, window: &Window, cx: &mut Context<Self>) {
        let fields = (0..FIELDS).map(Item::Field);
        let choices = self.choices.keys().map(|id| Item::Choice(id));
        let menus = self.menus.keys().map(|id| Item::Menu(id));
        let switches = self.switches.keys().map(|id| Item::Switch(id));
        let items = self.items();
        let lost = fields
            .chain(choices)
            .chain(menus)
            .chain(switches)
            .any(|item| !items.contains(&item) && self.focus_of(item, cx).is_focused(window));
        if lost {
            let focus = self.focus_of(items[0], cx);
            cx.defer_in(window, move |_, window, cx| window.focus(&focus, cx));
        }
    }

    /// Invio in un campo di testo.
    pub fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let searching = self.focus_of(Item::Field(SEARCH), cx).is_focused(window);
        let row = self.highlighted.filter(|_| searching);
        let rows = self.rows(cx);
        match row.and_then(|row| rows.get(row)) {
            Some(Row::Dependency(index)) => {
                let id = self.dependencies()[*index].id.clone();
                self.toggle_dependency(&id, cx);
            }
            _ => self.confirm(cx),
        }
    }

    /// Le frecce nella ricerca scorrono le dipendenze. Falso se il cursore è altrove.
    pub fn arrow(&mut self, movement: Movement, window: &Window, cx: &mut Context<Self>) -> bool {
        let searching = self.focus_of(Item::Field(SEARCH), cx).is_focused(window);
        match movement {
            Movement::Lines(rows) if searching => {
                self.move_highlight(rows.signum(), cx);
                true
            }
            _ => false,
        }
    }

    /// I tasti fuori dai campi di testo, più Esc.
    pub fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let step = match key {
            "left" | "up" => -1,
            "right" | "down" => 1,
            _ => 0,
        };
        let focused = self.items().into_iter();
        let focused = focused
            .filter(|item| !matches!(item, Item::Field(_)))
            .find(|item| self.focus_of(*item, cx).is_focused(window));
        match (key, focused) {
            ("escape", _) => self.cancel(cx),
            ("tab", _) => self.move_focus(event.keystroke.modifiers.shift, window, cx),
            ("enter", Some(Item::Switch(ADVANCED))) => self.toggle(ADVANCED, cx),
            ("enter", _) => self.confirm(cx),
            ("space", Some(Item::Switch(id))) => self.toggle(id, cx),
            (_, Some(Item::Choice(id))) if step != 0 => {
                let Choice {
                    values, selected, ..
                } = &self.choices[id];
                let next = selected.saturating_add_signed(step);
                self.select(id, next.min(values.len() - 1), cx);
            }
            (_, None) if step != 0 && self.list.is_focused(window) => {
                let next = self.generator.saturating_add_signed(step);
                self.choose_generator(next.min(self.generators.len() - 1), cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Focusable for NewProject {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.fields[NAME].focus_handle(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_must_be_folders() {
        assert!(check_name("Mio Progetto è 2").is_ok());
        for wrong in ["", ".", "..", "a/b", "a\\b", "a\nb"] {
            assert!(check_name(wrong).is_err(), "{wrong:?}");
        }
        assert!(absolute_place("relativa").is_err());
    }
}
