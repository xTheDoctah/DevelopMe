//! Finestra per creare un progetto: a sinistra i generatori, a destra le scelte di ognuno.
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
    creation::{self, Job, Progress},
    editor::Editor,
    generators::{self, Angular, Created, Order, Recipe},
    initializr::{self, BOOT, Dependency, JAVA, Metadata, Options},
    sdk::{Kind, Sdks, major},
    settings::Settings,
    templates::{TEMPLATES, Template, package_name},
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

#[derive(Debug, Clone, PartialEq)]
pub enum Generator {
    Spring,
    Angular,
    Vite,
    Bundled(&'static str),
    User(UserTemplate),
    /// Non crea un progetto: salva una cartella come modello.
    SaveTemplate,
}

impl Generator {
    pub fn id(&self) -> String {
        match self {
            Self::Spring => "spring".into(),
            Self::Angular => "angular-cli".into(),
            Self::Vite => "vite".into(),
            Self::Bundled(id) => (*id).into(),
            Self::User(template) => {
                let folder = template.folder.file_name().unwrap_or_default();
                format!("user-{}", folder.to_string_lossy())
            }
            Self::SaveTemplate => "save-template".into(),
        }
    }

    pub fn title(&self) -> String {
        match self {
            Self::Spring => "Spring Boot".into(),
            Self::Angular => "Angular".into(),
            Self::Vite => "React, Vue, Svelte".into(),
            Self::Bundled(_) => self.template().map_or("", |template| template.title).into(),
            Self::User(template) => template.title.clone(),
            Self::SaveTemplate => "Salva una cartella…".into(),
        }
    }

    pub fn template(&self) -> Option<&'static Template> {
        match self {
            Self::Bundled(id) => TEMPLATES.iter().find(|template| template.id == *id),
            _ => None,
        }
    }

    /// Se ha dipendenze da installare dopo la creazione, e se proporlo.
    pub fn installs(&self) -> Option<bool> {
        match self {
            Self::Angular | Self::Vite => Some(true),
            Self::Bundled(_) => self.template()?.installs,
            _ => None,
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
const SWITCHES: [(&str, bool); 5] = [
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
const FRAMEWORKS: [(&str, &str); 4] = [
    ("react", "React"),
    ("vue", "Vue"),
    ("svelte", "Svelte"),
    ("vanilla", "Nessuno"),
];
const SCRIPTS: [(&str, &str); 2] = [("ts", "TypeScript"), ("js", "JavaScript")];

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
    /// L'installazione delle dipendenze scelta per ogni generatore.
    installs: BTreeMap<String, bool>,
    pub generators: Vec<Generator>,
    pub generator: usize,
    pub service: Service,
    /// Le generazioni dei JDK installati.
    pub jdks: Vec<u64>,
    /// Gli identificatori delle dipendenze scelte, nell'ordine in cui lo sono state.
    pub chosen: Vec<String>,
    /// La riga su cui agisce Invio nella ricerca, e il testo cercato quando si è scelta.
    pub highlighted: Option<usize>,
    searched: String,
    running: Option<(Job, Task<()>)>,
    pub status: Option<String>,
    pub error: Option<String>,
    prompting: bool,
    /// Il cursore sull'elenco dei generatori.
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
            choices: [
                ("style", choice(&STYLES, cx)),
                ("framework", choice(&FRAMEWORKS, cx)),
                ("script", choice(&SCRIPTS, cx)),
            ]
            .into(),
            switches: switches.into(),
            installs: BTreeMap::new(),
            generators: Vec::new(),
            generator: 0,
            service: Service::Unknown,
            jdks: Vec::new(),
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
        this.list_generators(&Generator::Bundled(TEMPLATES[0].id));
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
        self.generators = [Generator::Spring, Generator::Angular, Generator::Vite]
            .into_iter()
            .chain(TEMPLATES.iter().map(|one| Generator::Bundled(one.id)))
            .chain(user.into_iter().map(Generator::User))
            .chain([Generator::SaveTemplate])
            .collect();
        let position = self.generators.iter().position(|one| one == selected);
        self.generator = position.unwrap_or(0);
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
        let default = self.current().installs().unwrap_or(false);
        let wanted = self.installs.get(&self.current().id()).copied();
        if let Some(install) = self.switches.get_mut(INSTALL) {
            install.on = wanted.unwrap_or(default);
        }
        if *self.current() == Generator::Spring && matches!(self.service, Service::Unknown) {
            self.load_service(cx);
        }
        cx.notify();
    }

    /// I controlli del generatore scelto, dall'alto in basso.
    pub fn items(&self) -> Vec<Item> {
        let mut items = vec![Item::Field(NAME), Item::Field(PLACE)];
        match self.current() {
            Generator::SaveTemplate => {
                return [SOURCE, TITLE, REPLACE].map(Item::Field).to_vec();
            }
            Generator::Spring => {
                if let Service::Ready(found) = &self.service {
                    items.extend([GROUP, ARTIFACT, PACKAGE].map(Item::Field));
                    items.extend(found.choices.iter().map(|one| Item::Choice(one.id)));
                    items.push(Item::Field(SEARCH));
                }
            }
            Generator::Angular => {
                items.push(Item::Choice("style"));
                items.extend(["routing", "ssr", "tests"].map(Item::Switch));
            }
            Generator::Vite => items.extend(["framework", "script"].map(Item::Choice)),
            Generator::Bundled(_) | Generator::User(_) => {}
        }
        if self.current().installs().is_some() {
            items.push(Item::Switch(INSTALL));
        }
        items.push(Item::Switch(GIT));
        items
    }

    pub fn focus_of(&self, item: Item, cx: &App) -> FocusHandle {
        match item {
            Item::Field(field) => self.fields[field].focus_handle(cx),
            Item::Choice(id) => self.choices[id].focus.clone(),
            Item::Switch(id) => self.switches[id].focus.clone(),
        }
    }

    pub fn select(&mut self, id: &'static str, index: usize, cx: &mut Context<Self>) {
        if let Some(choice) = self.choices.get_mut(id) {
            choice.selected = index;
        }
        self.error = None;
        cx.notify();
    }

    pub fn toggle(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let generator = self.current().id();
        if let Some(switch) = self.switches.get_mut(id) {
            switch.on = !switch.on;
            if id == INSTALL {
                self.installs.insert(generator, switch.on);
            }
        }
        cx.notify();
    }

    fn is_on(&self, id: &str) -> bool {
        self.switches[id].on
    }

    pub fn value(&self, id: &str) -> &str {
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
        let (site, sdks) = (self.tools.site.clone(), self.tools.sdks.clone());
        let (job, events) = creation::spawn(move |control| {
            let found = initializr::metadata(control, &site)?;
            let installed = sdks.installed(Kind::Java);
            let jdks = installed.iter().filter_map(|jdk| major(&jdk.version));
            Ok((found, jdks.collect::<Vec<_>>()))
        });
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
                        Ok((found, jdks)) => this.service_ready(found, jdks, cx),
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

    fn service_ready(&mut self, found: Metadata, jdks: Vec<u64>, cx: &mut Context<Self>) {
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
                    version.is_some_and(|version| jdks.contains(&version))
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
        self.jdks = jdks;
        if self.text(GROUP, cx).is_empty() {
            // Il cursore non c'è ancora stato: il campo si può sostituire.
            let group = found.group.clone();
            self.fields[GROUP].update(cx, |editor, cx| {
                editor.document = Document::new(&group);
                cx.notify();
            });
        }
        self.service = Service::Ready(found);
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

    /// Gli argomenti di `npx`, per i generatori che lo usano.
    pub fn npx(&self, cx: &App) -> Option<Vec<String>> {
        let name = self.text(NAME, cx);
        match self.current() {
            Generator::Angular => {
                let options = Angular {
                    style: self.value("style").into(),
                    routing: self.is_on("routing"),
                    ssr: self.is_on("ssr"),
                    tests: self.is_on("tests"),
                };
                Some(generators::angular(&name, &options))
            }
            Generator::Vite => {
                let typescript = self.value("script") == "ts";
                Some(generators::vite(&name, self.value("framework"), typescript))
            }
            _ => None,
        }
    }

    fn order(&self, cx: &App) -> Result<Order, String> {
        let root = self.root(cx)?;
        creation::check_free(&root)?;
        let recipe = match self.current() {
            Generator::Spring => self.spring(cx)?,
            Generator::User(template) => Recipe::User(template.clone()),
            other => match (other.template(), self.npx(cx)) {
                (Some(template), _) => Recipe::Bundled(template),
                (None, Some(arguments)) => Recipe::Npx(arguments),
                (None, None) => return Err("Scegli un generatore".into()),
            },
        };
        Ok(Order {
            recipe,
            name: self.text(NAME, cx),
            root,
            git: self.is_on(GIT),
            sdks: self.tools.sdks.clone(),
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
        let install = self.current().installs().is_some() && self.is_on(INSTALL);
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
                this.list_generators(&Generator::Bundled(TEMPLATES[0].id));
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
        // Dopo l'ultimo controllo viene l'elenco dei generatori.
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
        let switches = self.switches.keys().map(|id| Item::Switch(id));
        let items = self.items();
        let lost = fields
            .chain(choices)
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
