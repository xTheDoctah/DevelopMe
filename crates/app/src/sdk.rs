//! Le versioni di Java, di Node e di npm: quelle installate, quella predefinita e quella voluta
//! dal progetto. Quelle da scaricare sono in [`crate::sdk_catalog`], il download in
//! [`crate::sdk_store`].

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

use developme_plugin_api::Process;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{
    creation::Control,
    js_debug, process,
    project::ProjectFile,
    sdk_catalog::Sites,
    sdk_store,
    settings::{read_json, write_json},
};

/// Usare ciò che c'è nel sistema, anche se un altro file del progetto chiede altro.
pub const SYSTEM: &str = "system";

/// Chi chiede una versione, quando non è un file del progetto.
pub const DEFAULT: &str = "La scelta predefinita";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Java,
    Node,
    Npm,
}

pub const KINDS: [Kind; 3] = [Kind::Java, Kind::Node, Kind::Npm];

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Node => "Node",
            Self::Java => "Java",
            Self::Npm => "npm",
        }
    }

    /// Ciò che si scarica: per Java non basta poter eseguire i programmi.
    pub fn package(self) -> &'static str {
        match self {
            Self::Java => "JDK",
            other => other.title(),
        }
    }

    /// Lo strumento di cui un comando ha bisogno, secondo la sua prima parola.
    fn of(command: &str) -> Option<Self> {
        let first = command.split_whitespace().next()?;
        let name = first.rsplit(['/', '\\']).next()?;
        match name.split('.').next()? {
            "node" | "npm" | "npx" | "pnpm" | "yarn" | "corepack" | "ng" | "tsc" | "tsx" => {
                Some(Self::Node)
            }
            "java" | "javac" | "jar" | "mvn" | "mvnw" | "gradle" | "gradlew" => Some(Self::Java),
            _ => None,
        }
    }

    fn program(self) -> String {
        let name = match self {
            Self::Node => "node",
            Self::Java => "java",
            Self::Npm => "npm",
        };
        format!("{name}{}", env::consts::EXE_SUFFIX)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub version: String,
    /// Il distributore, o da dove viene, da mostrare all'utente.
    pub source: String,
    /// `JAVA_HOME`, o la cartella della versione di Node o di npm.
    pub home: PathBuf,
}

/// Una versione che non sta nelle cartelle dove si cerca.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Added {
    pub kind: Kind,
    pub version: String,
    pub source: String,
    pub home: PathBuf,
}

/// Contenuto di `sdks.json`: le scelte che valgono per tutti i progetti. Si rilegge ogni volta,
/// perché chi esegue i programmi ha copie diverse di [`Sdks`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Registry {
    java: Option<String>,
    node: Option<String>,
    npm: Option<String>,
    pub added: Vec<Added>,
}

impl Registry {
    /// La versione predefinita. `None` lascia usare quella del sistema.
    pub fn chosen(&self, kind: Kind) -> Option<&str> {
        match kind {
            Kind::Java => self.java.as_deref(),
            Kind::Node => self.node.as_deref(),
            Kind::Npm => self.npm.as_deref(),
        }
    }

    pub fn set_default(&mut self, kind: Kind, version: Option<String>) {
        match kind {
            Kind::Java => self.java = version,
            Kind::Node => self.node = version,
            Kind::Npm => self.npm = version,
        }
    }
}

impl Installed {
    /// Quella di Java dice anche il distributore, che non sempre basta la versione a distinguere.
    pub fn name(&self) -> String {
        match self.source.as_str() {
            "" => self.version.clone(),
            source => format!("{} · {source}", self.version),
        }
    }

    pub fn programs(&self, kind: Kind) -> PathBuf {
        match kind {
            Kind::Npm => self.home.join(sdk_store::SHIMS),
            // Su Windows Node non ha una cartella `bin`.
            Kind::Node if cfg!(windows) => self.home.clone(),
            _ => self.home.join("bin"),
        }
    }
}

/// Una versione chiesta dal progetto che non è installata.
#[derive(Debug, PartialEq)]
pub struct Missing {
    pub kind: Kind,
    pub version: String,
    pub file: &'static str,
}

/// Quello che trovano le copie fatte da [`Sdks::system`].
static SYSTEM_NODE: LazyLock<SystemNode> = LazyLock::new(SystemNode::default);

/// Dove cercare. Nei test sono cartelle temporanee.
#[derive(Debug, Clone)]
pub struct Sdks {
    pub nvm: PathBuf,
    /// La prima è quella in cui si scaricano i nuovi.
    pub jdks: Vec<PathBuf>,
    /// Dove si scarica js-debug.
    pub js_debug: PathBuf,
    /// La cartella di Fucina, con le versioni di Node e di npm scaricate e `sdks.json`.
    pub own: PathBuf,
    /// Da dove si scarica.
    pub sites: Sites,
    /// Il Node del sistema, se lo si è già cercato.
    pub system_node: SystemNode,
}

/// Il Node che si trova nel `PATH`, con il nome della sua serie LTS, vuoto se non lo è. Per
/// saperlo bisogna eseguirlo: lo si cerca in background e qui resta ciò che si è trovato, così
/// chi sceglie la versione di un progetto non aspetta. Le copie di [`Sdks`] lo condividono.
#[derive(Debug, Clone, Default)]
pub struct SystemNode(Arc<Mutex<Option<(Installed, String)>>>);

impl SystemNode {
    pub fn get(&self) -> Option<(Installed, String)> {
        self.0.lock().ok()?.clone()
    }

    pub fn set(&self, found: Option<(Installed, String)>) {
        if let Ok(mut known) = self.0.lock() {
            *known = found;
        }
    }
}

/// I nomi delle serie LTS di Node, per chi non ha nvm a dirli. Le più nuove non ci sono: di
/// quelle conta solo il numero pari.
const LTS_LINES: [(u64, &str); 11] = [
    (4, "argon"),
    (6, "boron"),
    (8, "carbon"),
    (10, "dubnium"),
    (12, "erbium"),
    (14, "fermium"),
    (16, "gallium"),
    (18, "hydrogen"),
    (20, "iron"),
    (22, "jod"),
    (24, "krypton"),
];

/// Se una versione di Node è della serie `line`, come si scrive dopo `lts/`: un nome o `*`
/// per una qualunque. `name` è il nome che il programma dà alla sua serie, se lo si è chiesto;
/// altrimenti si va per numero, e tra le pari l'ultima può non essere ancora LTS.
fn is_lts(version: &str, name: Option<&str>, line: &str) -> bool {
    let major = major(version);
    let known = LTS_LINES.iter().find(|(number, _)| Some(*number) == major);
    match (line, name) {
        ("*", Some(name)) => !name.is_empty(),
        ("*", None) => major.is_some_and(|major| major >= 4 && major % 2 == 0),
        (line, Some(name)) if !name.is_empty() => name.eq_ignore_ascii_case(line),
        (line, _) => known.is_some_and(|(_, name)| name.eq_ignore_ascii_case(line)),
    }
}

/// Il nome del distributore, che nei JDK è quello della società.
fn distributor(implementor: &str) -> &str {
    match implementor {
        "Eclipse Adoptium" => "Eclipse Temurin",
        "Amazon.com Inc." => "Amazon Corretto",
        "Azul Systems, Inc." => "Azul Zulu",
        other => other,
    }
}

/// Il distributore come si scrive davanti a una versione: `corretto-21.0.2`.
fn prefix(source: &str) -> String {
    let word = match source {
        "Eclipse Temurin" => "temurin",
        "Amazon Corretto" => "corretto",
        "Azul Zulu" => "zulu",
        other => other.split_whitespace().next().unwrap_or_default(),
    };
    let plain = word.chars().filter(char::is_ascii_alphabetic);
    plain.collect::<String>().to_ascii_lowercase()
}

/// Separa il distributore, se c'è, dalla versione.
pub fn split_prefix(version: &str) -> (&str, &str) {
    match version.split_once('-') {
        Some((prefix, rest))
            if !prefix.is_empty() && prefix.chars().all(|ch| ch.is_ascii_alphabetic()) =>
        {
            (prefix, rest)
        }
        _ => ("", version),
    }
}

pub fn numbers(version: &str) -> Vec<u64> {
    let parts = version.trim_start_matches('v').split(['.', '+', '_', '-']);
    parts.map_while(|part| part.parse().ok()).collect()
}

/// La parte che identifica una generazione: `8` anche per il vecchio `1.8.0`.
pub fn major(version: &str) -> Option<u64> {
    match numbers(split_prefix(version).1).as_slice() {
        [1, minor, ..] => Some(*minor),
        [major, ..] => Some(*major),
        [] => None,
    }
}

/// Un nome che può finire in un percorso o come argomento di un programma.
pub fn is_plain(name: &str) -> bool {
    let plain = |ch: char| ch.is_ascii_alphanumeric() || "._-+/*".contains(ch);
    !name.is_empty()
        && name.chars().all(plain)
        && !name.starts_with(['-', '/'])
        && !name.contains("..")
}

/// `20` trova la più recente delle 20. Con `lenient`, se manca la versione esatta va
/// bene un'altra della stessa generazione.
fn find(installed: &[Installed], version: &str, lenient: bool) -> Option<Installed> {
    let (vendor, version) = split_prefix(version);
    if !vendor.is_empty() {
        let same = installed.iter().filter(|sdk| prefix(&sdk.source) == vendor);
        let same: Vec<_> = same.cloned().collect();
        // Di un altro distributore solo se non c'è niente di meglio.
        return find(&same, version, false)
            .or_else(|| lenient.then(|| find(installed, version, true))?);
    }
    let wanted = numbers(version);
    if wanted.is_empty() {
        return None;
    }
    let newest = |matches: &dyn Fn(&Installed) -> bool| {
        let found = installed.iter().filter(|sdk| matches(sdk));
        found.max_by_key(|sdk| numbers(&sdk.version)).cloned()
    };
    newest(&|sdk| numbers(&sdk.version).starts_with(&wanted))
        .or_else(|| lenient.then(|| newest(&|sdk| major(&sdk.version) == major(version)))?)
}

impl Sdks {
    pub fn system() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        let variable = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
        let nvm = match cfg!(windows) {
            true => variable("NVM_HOME").map(PathBuf::from),
            false => variable("NVM_DIR").map(PathBuf::from),
        };
        let mut jdks = Vec::new();
        if cfg!(target_os = "macos") {
            jdks.push(home.join("Library/Java/JavaVirtualMachines"));
            jdks.push("/Library/Java/JavaVirtualMachines".into());
        } else {
            // La stessa cartella di IntelliJ.
            jdks.push(home.join(".jdks"));
        }
        jdks.push(home.join(".sdkman/candidates/java"));
        if cfg!(windows) {
            if let Some(programs) = variable("ProgramFiles").map(PathBuf::from) {
                jdks.extend(
                    ["Java", "Eclipse Adoptium", "Microsoft", "Zulu"]
                        .map(|name| programs.join(name)),
                );
            }
        } else {
            jdks.push("/usr/lib/jvm".into());
        }
        Self {
            nvm: nvm.unwrap_or_else(|| home.join(".nvm")),
            jdks,
            js_debug: js_debug::folder(),
            own: own_folder(),
            sites: Sites::default(),
            // Nei test ognuno per sé: quello di chi li esegue non deve cambiarne l'esito.
            system_node: match cfg!(test) {
                true => SystemNode::default(),
                false => SYSTEM_NODE.clone(),
            },
        }
    }

    /// Cerca il Node del sistema senza far aspettare nessuno: una volta all'avvio, poi lo
    /// aggiorna chi lo mostra.
    pub fn detect_system_node(&self) {
        let sdks = self.clone();
        std::thread::spawn(move || sdks.system_version(Kind::Node));
    }

    // --- Le scelte per tutti i progetti ---

    fn registry_file(&self) -> PathBuf {
        self.own.join("sdks.json")
    }

    /// Un file illeggibile vale come vuoto, ma non si sovrascrive.
    pub fn registry(&self) -> Registry {
        read_json(&self.registry_file())
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub fn change(&self, change: impl FnOnce(&mut Registry)) -> Result<(), String> {
        let path = self.registry_file();
        let read = read_json::<Registry>(&path);
        let mut registry = read
            .map_err(|error| format!("{}: {error}", path.display()))?
            .unwrap_or_default();
        change(&mut registry);
        write_json(&path, &registry)
    }

    /// Ricorda una versione che non sta nelle cartelle dove si cerca.
    pub fn add(&self, kind: Kind, sdk: &Installed) -> Result<(), String> {
        if self.installed(kind).iter().any(|one| one.home == sdk.home) {
            return Ok(());
        }
        self.change(|registry| {
            registry.added.push(Added {
                kind,
                version: sdk.version.clone(),
                source: sdk.source.clone(),
                home: sdk.home.clone(),
            })
        })
    }

    /// Dove si scarica, se l'utente non dice altro.
    pub fn place(&self, kind: Kind) -> PathBuf {
        match kind {
            Kind::Java => (self.jdks.first().cloned()).unwrap_or_else(|| self.own.join("jdk")),
            Kind::Node => self.own.join("node"),
            Kind::Npm => self.own.join("npm"),
        }
    }

    /// Come indicare `sdk` in `.devme` o come predefinito: con il distributore solo se serve a
    /// distinguerlo.
    pub fn choice(&self, kind: Kind, sdk: &Installed) -> String {
        let installed = self.installed(kind);
        let twin = |one: &Installed| one.version == sdk.version && one.source != sdk.source;
        let prefix = prefix(&sdk.source);
        match kind == Kind::Java && !prefix.is_empty() && installed.iter().any(twin) {
            true => format!("{prefix}-{}", sdk.version),
            false => sdk.version.clone(),
        }
    }

    /// Dalla più recente.
    pub fn installed(&self, kind: Kind) -> Vec<Installed> {
        let mut found = match kind {
            Kind::Node => self.nodes(),
            Kind::Java => self.javas(),
            Kind::Npm => self.npms(),
        };
        found.sort_by_key(|sdk| std::cmp::Reverse(numbers(&sdk.version)));
        found
    }

    fn added(&self, kind: Kind) -> impl Iterator<Item = Installed> + use<> {
        let added = self.registry().added.into_iter();
        added.filter(move |one| one.kind == kind).map(|one| {
            let Added {
                version,
                source,
                home,
                ..
            } = one;
            Installed {
                version,
                source,
                home,
            }
        })
    }

    fn nodes(&self) -> Vec<Installed> {
        let nvm = match cfg!(windows) {
            true => self.nvm.clone(),
            false => self.nvm.join("versions/node"),
        };
        let mut found = Vec::new();
        for (folder, source) in [(nvm, "nvm"), (self.place(Kind::Node), "Fucina")] {
            for home in folders(&folder) {
                let name = home.file_name().and_then(|name| name.to_str());
                if let Some(version) = name.and_then(|name| name.strip_prefix('v')) {
                    found.push(Installed {
                        version: version.to_owned(),
                        source: source.into(),
                        home,
                    });
                }
            }
        }
        for one in self.added(Kind::Node) {
            if !found.iter().any(|known| known.home == one.home) {
                found.push(one);
            }
        }
        let program = Kind::Node.program();
        found.retain(|sdk| sdk.programs(Kind::Node).join(&program).is_file());
        found
    }

    fn npms(&self) -> Vec<Installed> {
        folders(&self.place(Kind::Npm))
            .filter(|home| home.join(sdk_store::NPM).is_file())
            .filter_map(|home| {
                let version = home.file_name()?.to_str()?.to_owned();
                numbers(&version).first()?;
                Some(Installed {
                    version,
                    source: "Fucina".into(),
                    home,
                })
            })
            .collect()
    }

    fn javas(&self) -> Vec<Installed> {
        let mut found: Vec<(PathBuf, Installed)> = Vec::new();
        let scanned = self.jdks.iter().flat_map(|folder| folders(folder));
        let added = self.added(Kind::Java).map(|one| one.home);
        for folder in scanned.chain(added) {
            // I collegamenti ripetono altre cartelle.
            if let Some(sdk) = jdk_at(&folder)
                && let Ok(real) = fs::canonicalize(&sdk.home)
                && !found.iter().any(|(known, _)| *known == real)
            {
                found.push((real, sdk));
            }
        }
        found.into_iter().map(|(_, sdk)| sdk).collect()
    }

    /// Quella che il sistema userebbe da solo. Può eseguire il programma: va chiamata in
    /// background.
    pub fn system_version(&self, kind: Kind) -> Option<Installed> {
        let found = self.find_system(kind);
        if kind == Kind::Node {
            let series = |node: &Installed| {
                let program = node.home.join(kind.program());
                node_series(&program).unwrap_or_default()
            };
            let found = found.clone().map(|node| {
                let series = series(&node);
                (node, series)
            });
            self.system_node.set(found);
        }
        found
    }

    fn find_system(&self, kind: Kind) -> Option<Installed> {
        let program = path_program(&kind.program())?;
        let real = fs::canonicalize(&program).ok()?;
        let source = "sistema".to_owned();
        match kind {
            Kind::Java => {
                // Su macOS `/usr/bin/java`, senza un JDK, apre una finestra: non si esegue.
                let home = real.parent()?.parent()?;
                let version = release_field(home, "JAVA_VERSION")?;
                Some(Installed {
                    version,
                    source: format!("{}, {source}", jdk_source(home)),
                    home: home.to_owned(),
                })
            }
            Kind::Node => Some(Installed {
                version: node_version(&program)?,
                source,
                home: program.parent()?.to_owned(),
            }),
            Kind::Npm => None,
        }
    }

    /// La versione di npm inclusa in `node`, o in quello del sistema.
    pub fn bundled_npm(&self, node: Option<&Installed>) -> Option<String> {
        let folder = match node {
            Some(node) if cfg!(windows) => node.home.join("node_modules/npm"),
            Some(node) => node.home.join("lib/node_modules/npm"),
            None => {
                let name = if cfg!(windows) { "npm.cmd" } else { "npm" };
                let program = fs::canonicalize(path_program(name)?).ok()?;
                match cfg!(windows) {
                    true => program.parent()?.join("node_modules/npm"),
                    // Di solito è un collegamento a `npm/bin/npm-cli.js`.
                    false => program.parent()?.parent()?.to_owned(),
                }
            }
        };
        let package: Value = read_json(&folder.join("package.json")).ok()??;
        let is_npm = package["name"] == "npm";
        is_npm.then(|| Some(package["version"].as_str()?.to_owned()))?
    }

    /// Segue gli alias di nvm, come `default` e `lts/*`, fino a una versione.
    fn node_alias(&self, name: &str) -> String {
        let mut name = name.to_owned();
        for _ in 0..5 {
            if !numbers(&name).is_empty() || !is_plain(&name) {
                break;
            }
            match fs::read_to_string(self.nvm.join("alias").join(&name)) {
                Ok(next) => name = next.trim().to_owned(),
                Err(_) => break,
            }
        }
        name
    }

    fn find_node(&self, version: &str, lenient: bool) -> Option<Installed> {
        let mut installed = self.installed(Kind::Node).into_iter();
        let version = self.node_alias(version);
        match (version.as_str(), version.strip_prefix("lts/")) {
            ("node" | "stable" | "latest", _) => installed.next(),
            // Senza nvm nessuno dice quale versione sia: la più recente di quella serie.
            (_, Some(line)) => installed.find(|sdk| is_lts(&sdk.version, None, line)),
            (version, None) => find(installed.as_slice(), version, lenient),
        }
    }

    /// Se il Node del sistema è quello che si chiede. Non lo esegue: vale l'ultima ricerca.
    fn system_node_fits(&self, version: &str) -> bool {
        let Some((node, series)) = self.system_node.get() else {
            return false;
        };
        let version = self.node_alias(version);
        match (version.as_str(), version.strip_prefix("lts/")) {
            ("node" | "stable" | "latest", _) => true,
            (_, Some(line)) => is_lts(&node.version, Some(&series), line),
            (version, None) => find(&[node], version, false).is_some(),
        }
    }

    /// Quella che vale per un progetto: la sua scelta, poi i suoi file, poi la predefinita.
    pub fn used(
        &self,
        kind: Kind,
        file: &ProjectFile,
        root: &Path,
        directory: &Path,
    ) -> Result<Used, Missing> {
        let Some((version, file)) = self.wanted(kind, file, root, directory) else {
            return Ok(Used::Unspecified);
        };
        if version == SYSTEM {
            return Ok(Used::System);
        }
        let lenient = kind == Kind::Java || [crate::project::FILE, DEFAULT].contains(&file);
        let found = match kind {
            // Quello del sistema, se va bene, prima di uno soltanto simile: non c'è da scaricare.
            Kind::Node => match self.find_node(&version, false) {
                None if self.system_node_fits(&version) => return Ok(Used::System),
                None if lenient => self.find_node(&version, true),
                found => found,
            },
            // npm si sceglie apposta: un'altra versione non va bene.
            Kind::Npm => find(&self.installed(kind), &version, false),
            Kind::Java => find(&self.installed(kind), &version, lenient),
        };
        found.map(Used::Version).ok_or(Missing {
            kind,
            version,
            file,
        })
    }

    /// La versione voluta e chi la chiede.
    pub fn wanted(
        &self,
        kind: Kind,
        file: &ProjectFile,
        root: &Path,
        directory: &Path,
    ) -> Option<(String, &'static str)> {
        wanted(kind, file, root, directory)
            .or_else(|| Some((self.registry().chosen(kind)?.to_owned(), DEFAULT)))
    }

    /// Le variabili per eseguire `command`: `PATH` e, per Java, `JAVA_HOME`. Se il
    /// progetto non chiede nulla resta ciò che c'è nel sistema.
    pub fn environment(
        &self,
        root: &Path,
        directory: &Path,
        command: &str,
    ) -> Result<Vec<(String, String)>, Missing> {
        let file = ProjectFile::load(root).unwrap_or_default();
        self.environment_for(&file, root, directory, command)
    }

    /// Come [`Sdks::environment`], con le scelte di `file` invece di quelle scritte nel progetto.
    pub fn environment_for(
        &self,
        file: &ProjectFile,
        root: &Path,
        directory: &Path,
        command: &str,
    ) -> Result<Vec<(String, String)>, Missing> {
        let needed = Kind::of(command);
        let mut programs = Vec::new();
        let mut variables = Vec::new();
        // npm davanti a Node, che ha il suo nella stessa cartella.
        for kind in [Kind::Npm, Kind::Node, Kind::Java] {
            let needed = match kind {
                Kind::Npm => is_npm(command),
                _ => needed == Some(kind),
            };
            let sdk = match self.used(kind, file, root, directory) {
                Err(missing) if needed => return Err(missing),
                Err(_) => None,
                // Un'app avviata dal menu non vede il `PATH` della shell, e quindi nvm.
                Ok(Used::Unspecified) if needed && path_program(&kind.program()).is_none() => {
                    match kind {
                        Kind::Node => (self.find_node("default", true))
                            .or_else(|| self.installed(kind).into_iter().next()),
                        Kind::Java => self.installed(kind).into_iter().next(),
                        Kind::Npm => None,
                    }
                }
                Ok(Used::Unspecified | Used::System) => None,
                Ok(Used::Version(sdk)) => Some(sdk),
            };
            if let Some(sdk) = sdk {
                programs.push(sdk.programs(kind));
                if kind == Kind::Java {
                    variables.push(("JAVA_HOME".into(), sdk.home.display().to_string()));
                }
            }
        }
        if !programs.is_empty() {
            let path = env::var_os("PATH").unwrap_or_default();
            programs.extend(env::split_paths(&path));
            if let Ok(path) = env::join_paths(programs) {
                variables.push(("PATH".into(), path.to_string_lossy().into_owned()));
            }
        }
        Ok(variables)
    }
}

/// La versione che vale per un progetto.
#[derive(Debug, PartialEq)]
pub enum Used {
    /// Nessuno chiede niente: quella del sistema, se c'è.
    Unspecified,
    System,
    Version(Installed),
}

fn is_npm(command: &str) -> bool {
    let first = command.split_whitespace().next().unwrap_or_default();
    let name = first.rsplit(['/', '\\']).next().unwrap_or_default();
    ["npm", "npx"].contains(&name.split('.').next().unwrap_or_default())
}

fn own_folder() -> PathBuf {
    // I test non devono leggere né toccare le versioni di chi li esegue.
    if cfg!(test) {
        return env::temp_dir().join("fucina-senza-sdk");
    }
    let data = dirs::data_local_dir().unwrap_or_else(env::temp_dir);
    data.join("developme").join("sdk")
}

/// Un campo del file `release` di un JDK.
pub fn release_field(home: &Path, name: &str) -> Option<String> {
    let release = fs::read_to_string(home.join("release")).ok()?;
    let value = release.lines().find_map(|line| line.strip_prefix(name))?;
    Some(value.strip_prefix('=')?.trim_matches('"').to_owned())
}

fn jdk_source(home: &Path) -> String {
    let implementor = release_field(home, "IMPLEMENTOR").unwrap_or_default();
    distributor(&implementor).to_owned()
}

/// Il JDK in una cartella, che su macOS lo tiene più dentro. Senza il compilatore è solo un JRE.
pub fn jdk_at(folder: &Path) -> Option<Installed> {
    let inside = folder.join("Contents/Home");
    let home = if inside.is_dir() {
        inside
    } else {
        folder.to_owned()
    };
    let compiler = format!("bin/javac{}", env::consts::EXE_SUFFIX);
    if !home.join(compiler).is_file() {
        return None;
    }
    Some(Installed {
        version: release_field(&home, "JAVA_VERSION")?,
        source: jdk_source(&home),
        home,
    })
}

/// La versione che dichiara un programma `node`.
fn node_version(program: &Path) -> Option<String> {
    let output = process::run_for(
        &Process {
            program: program.display().to_string(),
            arguments: vec!["--version".into()],
            directory: env::temp_dir(),
            ..Process::default()
        },
        std::time::Duration::from_secs(30),
    );
    let Ok(process::Limited::Finished {
        success: true,
        stdout,
        ..
    }) = output
    else {
        return None;
    };
    let version = String::from_utf8(stdout).ok()?;
    let version = version.trim().strip_prefix('v')?;
    (numbers(version).len() >= 3 && is_plain(version)).then(|| version.to_owned())
}

/// Il nome della serie LTS di un programma `node`, vuoto se non lo è.
fn node_series(program: &Path) -> Option<String> {
    let output = process::run_for(
        &Process {
            program: program.display().to_string(),
            arguments: vec!["-p".into(), "process.release.lts || ''".into()],
            directory: env::temp_dir(),
            ..Process::default()
        },
        std::time::Duration::from_secs(30),
    );
    let Ok(process::Limited::Finished {
        success: true,
        stdout,
        ..
    }) = output
    else {
        return None;
    };
    let name = String::from_utf8(stdout).ok()?.trim().to_owned();
    name.chars().all(char::is_alphanumeric).then_some(name)
}

/// La versione in una cartella scelta dall'utente. Esegue `node`: va chiamata in background.
pub fn inspect(kind: Kind, folder: &Path) -> Result<Installed, String> {
    let shown = folder.display();
    match kind {
        Kind::Java => {
            // Si può aver scelto anche `bin`.
            let parent = folder.parent().filter(|_| folder.ends_with("bin"));
            let found = jdk_at(folder).or_else(|| jdk_at(parent?));
            found.ok_or(format!("{shown} non contiene un JDK"))
        }
        _ => {
            let home = match folder.parent() {
                Some(parent) if folder.ends_with("bin") => parent,
                _ => folder,
            };
            let sdk = Installed {
                version: String::new(),
                source: "aggiunta".into(),
                home: home.to_owned(),
            };
            let program = sdk.programs(Kind::Node).join(Kind::Node.program());
            if !program.is_file() {
                return Err(format!("{shown} non contiene Node"));
            }
            let version = node_version(&program)
                .ok_or(format!("{} non dice la sua versione", program.display()))?;
            Ok(Installed { version, ..sdk })
        }
    }
}

fn folders(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let entries = fs::read_dir(folder).into_iter().flatten();
    let paths = entries.filter_map(Result::ok).map(|entry| entry.path());
    paths.filter(|path| path.is_dir())
}

fn path_program(program: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    let mut found = env::split_paths(&path).map(|folder| folder.join(program));
    found.find(|path| path.is_file())
}

/// La versione chiesta dal progetto e il file che la chiede. `.devme` vince sugli altri,
/// che si cercano dalla cartella del modulo fino alla radice.
fn wanted(
    kind: Kind,
    file: &ProjectFile,
    root: &Path,
    directory: &Path,
) -> Option<(String, &'static str)> {
    let chosen = match kind {
        Kind::Node => &file.node,
        Kind::Java => &file.java,
        Kind::Npm => &file.npm,
    };
    if let Some(version) = chosen {
        return Some((version.clone(), crate::project::FILE));
    }
    let names: &[&'static str] = match kind {
        Kind::Node => &[".nvmrc", ".node-version"],
        Kind::Java => &[".java-version", ".sdkmanrc"],
        Kind::Npm => &[],
    };
    let folders = directory
        .ancestors()
        .take_while(|folder| folder.starts_with(root));
    for folder in folders {
        for name in names {
            let Ok(text) = fs::read_to_string(folder.join(name)) else {
                continue;
            };
            let mut lines = text
                .lines()
                .map(|line| line.split('#').next().unwrap_or("").trim());
            let version = match *name {
                ".sdkmanrc" => lines.find_map(|line| line.strip_prefix("java=")),
                _ => lines.find(|line| !line.is_empty()),
            };
            // jenv e simili scrivono anche il fornitore: `temurin-21.0.2`.
            let version = version.map(|version| match kind {
                Kind::Java => version.trim_start_matches(|ch: char| !ch.is_ascii_digit()),
                _ => version,
            });
            if let Some(version) = version.filter(|version| !version.is_empty()) {
                return Some((version.to_owned(), name));
            }
        }
    }
    None
}

// --- Download ---

/// L'impronta SHA-256 di un file.
pub fn checksum(path: &Path) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut file = fs::File::open(path)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        match io::Read::read(&mut file, &mut buffer)? {
            0 => break,
            count => hasher.update(&buffer[..count]),
        }
    }
    let bytes = hasher.finalize();
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Attende la risposta: va chiamata in background.
pub fn fetch(url: &str) -> Result<Value, String> {
    let output = process::run(&Process {
        program: "curl".into(),
        arguments: [
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--max-time",
            "30",
            url,
        ]
        .map(str::to_owned)
        .to_vec(),
        directory: env::temp_dir(),
        ..Process::default()
    });
    if !output.success {
        return Err(output.stderr.trim().to_owned());
    }
    serde_json::from_str(&output.stdout).map_err(|error| error.to_string())
}

/// Scarica un file mostrando i progressi.
pub fn download(link: &str, archive: &Path, folder: &Path) -> Process {
    let archive = archive.display().to_string();
    Process {
        program: "curl".into(),
        arguments: [
            "--fail",
            "--location",
            "--proto",
            "=https",
            "--progress-bar",
            "--output",
            &archive,
            link,
        ]
        .map(str::to_owned)
        .to_vec(),
        directory: folder.to_owned(),
        ..Process::default()
    }
}

/// Controlla l'archivio, lo estrae di fianco e solo alla fine dà alla sua unica cartella il
/// nome definitivo. L'archivio si cancella in ogni caso. Va chiamata in background.
pub fn install_archive(
    archive: &Path,
    checksum: &str,
    target: &Path,
    title: &str,
) -> Result<(), String> {
    let mut unpacked = archive.as_os_str().to_owned();
    unpacked.push(".unpacked");
    let unpacked = PathBuf::from(unpacked);
    let result = unpack(archive, checksum, &unpacked, target);
    fs::remove_file(archive).ok();
    fs::remove_dir_all(&unpacked).ok();
    result.map_err(|error| format!("{title} non installato: {error}"))
}

fn unpack(archive: &Path, expected: &str, unpacked: &Path, target: &Path) -> Result<(), String> {
    let explain = |error: io::Error| error.to_string();
    if !checksum(archive)
        .map_err(explain)?
        .eq_ignore_ascii_case(expected)
    {
        return Err(sdk_store::CORRUPTED.into());
    }
    if target.exists() {
        return Ok(());
    }
    fs::remove_dir_all(unpacked).ok();
    fs::create_dir_all(unpacked).map_err(explain)?;
    let inside = sdk_store::extract(&Control::detached(), archive, unpacked)?;
    fs::rename(inside, target).map_err(explain)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Un nvm con tre versioni e due JDK, senza programmi veri.
    fn sdks(root: &Path) -> Sdks {
        let sdks = Sdks {
            nvm: root.join("nvm"),
            jdks: vec![root.join("jdks")],
            js_debug: root.join("js-debug"),
            own: root.join("fucina"),
            sites: Sites::default(),
            system_node: SystemNode::default(),
        };
        for version in ["18.20.1", "20.9.0", "20.11.0"] {
            let folder = if cfg!(windows) { "" } else { "versions/node" };
            let home = sdks.nvm.join(folder).join(format!("v{version}"));
            let folder = if cfg!(windows) { "" } else { "bin" };
            write(home.join(folder).join(Kind::Node.program()), "");
        }
        write(sdks.nvm.join("alias/default"), "lts/*\n");
        write(
            sdks.nvm.join("alias/lts/*").with_file_name("iron"),
            "v20.9.0\n",
        );
        for (name, version) in [("a", "17.0.9"), ("b", "21.0.2")] {
            let home = sdks.jdks[0].join(name);
            let compiler = format!("bin/javac{}", env::consts::EXE_SUFFIX);
            write(home.join(compiler), "");
            let release = format!("IMPLEMENTOR=\"Prova\"\nJAVA_VERSION=\"{version}\"\n");
            write(home.join("release"), &release);
        }
        write(sdks.jdks[0].join("jre/release"), "JAVA_VERSION=\"25\"\n");
        sdks
    }

    fn path(variables: &[(String, String)]) -> String {
        let path = variables.iter().find(|(name, _)| name == "PATH");
        let path = path.map(|(_, path)| env::split_paths(path).next().unwrap());
        path.unwrap_or_default().display().to_string()
    }

    #[test]
    fn versions_are_found_by_prefix() {
        let folder = tempfile::tempdir().unwrap();
        let sdks = sdks(folder.path());
        let node = |version, lenient| Some(sdks.find_node(version, lenient)?.version);
        assert_eq!(node("20", false).as_deref(), Some("20.11.0"));
        assert_eq!(node("v20.9.0", false).as_deref(), Some("20.9.0"));
        assert_eq!(node("lts/iron", false).as_deref(), Some("20.9.0"));
        assert_eq!(node("node", false).as_deref(), Some("20.11.0"));
        assert_eq!(node("20.1", false), None);
        assert_eq!(node("20.1", true).as_deref(), Some("20.11.0"));
        assert_eq!(node("../../etc", true), None);
        let java = sdks.installed(Kind::Java);
        let versions: Vec<_> = java.iter().map(|sdk| sdk.version.as_str()).collect();
        assert_eq!(versions, ["21.0.2", "17.0.9"], "un JRE non conta");
        assert_eq!(major("1.8.0_402"), Some(8));
    }

    #[test]
    fn lts_lines_are_known_without_nvm() {
        let folder = tempfile::tempdir().unwrap();
        let sdks = sdks(folder.path());
        fs::remove_dir_all(sdks.nvm.join("alias")).unwrap();
        let node = |version| Some(sdks.find_node(version, false)?.version);
        assert_eq!(node("lts/*").as_deref(), Some("20.11.0"));
        assert_eq!(node("lts/iron").as_deref(), Some("20.11.0"));
        assert_eq!(node("lts/Hydrogen").as_deref(), Some("18.20.1"));
        assert_eq!(node("lts/jod"), None);
        assert_eq!(node("lts/nessuna"), None);
        assert!(is_lts("22.1.0", Some("Jod"), "jod") && is_lts("22.1.0", Some("Jod"), "*"));
        // Il programma sa della sua serie più di un elenco e più del numero.
        assert!(is_lts("30.1.0", Some("Nuova"), "nuova"));
        assert!(!is_lts("26.0.0", Some(""), "*") && is_lts("26.0.0", None, "*"));
        assert!(!is_lts("23.1.0", None, "*") && !is_lts("22.1.0", Some("Jod"), "iron"));
    }

    #[test]
    fn the_system_node_counts_when_it_fits() {
        let folder = tempfile::tempdir().unwrap();
        let sdks = sdks(folder.path());
        let root = folder.path().join("progetto");
        let used = |version: &str| {
            write(root.join(".nvmrc"), version);
            sdks.used(Kind::Node, &ProjectFile::default(), &root, &root)
        };
        assert_eq!(used("22").unwrap_err().version, "22");
        let system = Installed {
            version: "22.3.0".into(),
            source: "sistema".into(),
            home: folder.path().join("bin"),
        };
        sdks.system_node.set(Some((system, "Jod".into())));
        // Vale anche per le copie, che sono quelle che eseguono i programmi.
        let sdks = sdks.clone();
        for fits in ["22", "v22.3.0", "lts/jod", "lts/Jod"] {
            assert_eq!(used(fits), Ok(Used::System), "{fits}");
        }
        assert!(
            sdks.environment(&root, &root, "node a.js")
                .unwrap()
                .is_empty()
        );
        assert_eq!(used("22.4").unwrap_err().version, "22.4");
        assert_eq!(used("lts/krypton").unwrap_err().version, "lts/krypton");
        // Una installata che va bene viene prima, e prima di una soltanto simile quella del sistema.
        assert!(matches!(used("20"), Ok(Used::Version(sdk)) if sdk.version == "20.11.0"));
        write(root.join(".devme"), r#"{"node": "22.1.0"}"#);
        let file = ProjectFile::load(&root).unwrap();
        assert!(sdks.used(Kind::Node, &file, &root, &root).is_err());
        write(root.join(".devme"), r#"{"node": "20.1.0"}"#);
        let file = ProjectFile::load(&root).unwrap();
        let near = sdks.used(Kind::Node, &file, &root, &root);
        assert!(matches!(near, Ok(Used::Version(sdk)) if sdk.version == "20.11.0"));
    }

    #[test]
    fn project_files_choose_the_version() {
        let folder = tempfile::tempdir().unwrap();
        let sdks = sdks(folder.path());
        let root = folder.path().join("progetto");
        let web = root.join("web");
        write(root.join(".nvmrc"), "18\n");
        write(web.join(".nvmrc"), "20 # commento\n");
        write(root.join(".sdkmanrc"), "# x\njava=17.0.1-tem\n");
        let run = |directory: &Path, command| sdks.environment(&root, directory, command);

        assert!(path(&run(&root, "npm test").unwrap()).contains("v18.20.1"));
        assert!(path(&run(&web, "npm test").unwrap()).contains("v20.11.0"));
        let java = run(&root, "./mvnw test").unwrap();
        let home = java.iter().find(|(name, _)| name == "JAVA_HOME").unwrap();
        assert!(home.1.ends_with('a'), "{home:?}");

        // Manca: si ferma solo il comando che ne ha bisogno.
        write(root.join(".nvmrc"), "22\n");
        let missing = run(&root, "node a.js").unwrap_err();
        assert_eq!((missing.version.as_str(), missing.file), ("22", ".nvmrc"));
        assert!(run(&root, "make").is_ok());

        // `.devme` vince su tutto.
        write(
            root.join(".devme"),
            r#"{"node": "20.9.0", "java": "system"}"#,
        );
        let variables = run(&root, "node a.js").unwrap();
        assert!(path(&variables).contains("v20.9.0"));
        assert!(!variables.iter().any(|(name, _)| name == "JAVA_HOME"));
    }

    #[test]
    fn the_default_comes_after_the_project() {
        let folder = tempfile::tempdir().unwrap();
        let sdks = sdks(folder.path());
        let root = folder.path().join("progetto");
        fs::create_dir(&root).unwrap();
        let node = || path(&sdks.environment(&root, &root, "node a.js").unwrap());
        let default = |version: Option<&str>| {
            let version = version.map(str::to_owned);
            sdks.change(|registry| registry.set_default(Kind::Node, version))
        };
        default(Some("18")).unwrap();
        assert!(node().contains("v18.20.1"));
        write(root.join(".nvmrc"), "20.9.0\n");
        assert!(node().contains("v20.9.0"));
        write(root.join(".devme"), r#"{"node": "20.11.0"}"#);
        assert!(node().contains("v20.11.0"));
        // La scelta del progetto può essere proprio quella del sistema.
        write(root.join(".devme"), r#"{"node": "system"}"#);
        assert!(sdks.environment(&root, &root, "make").unwrap().is_empty());

        fs::remove_file(root.join(".devme")).unwrap();
        fs::remove_file(root.join(".nvmrc")).unwrap();
        default(Some("99")).unwrap();
        let missing = sdks.environment(&root, &root, "node a.js").unwrap_err();
        assert_eq!((missing.version.as_str(), missing.file), ("99", DEFAULT));
        default(None).unwrap();
        assert!(sdks.environment(&root, &root, "make").unwrap().is_empty());

        // Un file rovinato non si perde.
        write(sdks.own.join("sdks.json"), "{");
        assert!(default(Some("18")).is_err());
        assert_eq!(fs::read_to_string(sdks.own.join("sdks.json")).unwrap(), "{");
    }

    #[test]
    fn distributors_tell_equal_versions_apart() {
        let folder = tempfile::tempdir().unwrap();
        let sdks = sdks(folder.path());
        let jdks = &sdks.jdks[0];
        for (name, company) in [("c", "Amazon.com Inc."), ("t", "Eclipse Adoptium")] {
            let compiler = format!("bin/javac{}", env::consts::EXE_SUFFIX);
            write(jdks.join(name).join(compiler), "");
            let release = format!("IMPLEMENTOR=\"{company}\"\nJAVA_VERSION=\"25.0.1\"\n");
            write(jdks.join(name).join("release"), &release);
        }
        let installed = sdks.installed(Kind::Java);
        let choices: Vec<_> = (installed.iter())
            .map(|sdk| sdks.choice(Kind::Java, sdk))
            .collect();
        for wanted in ["corretto-25.0.1", "temurin-25.0.1", "21.0.2", "17.0.9"] {
            assert!(choices.iter().any(|one| one == wanted), "{choices:?}");
        }
        let home = |version| find(&installed, version, true).unwrap().home;
        assert_eq!(home("corretto-25.0.1"), jdks.join("c"));
        assert_eq!(home("temurin-25"), jdks.join("t"));
        assert_eq!(home("zulu-21"), jdks.join("b"), "meglio di niente");
        assert_eq!(find(&installed, "zulu-21", false), None);
        assert_eq!(major("corretto-21.0.2"), Some(21));
    }

    #[test]
    fn an_archive_is_installed_only_if_intact() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let (archive, target) = (folder.join("scaricato"), folder.join("js-debug"));
        let content = crate::archive::tests::gzip(&crate::archive::tests::tar(&[(
            "js/a.js", b'0', 0o644, "x",
        )]));
        fs::write(&archive, &content).unwrap();
        let wrong = install_archive(&archive, &"0".repeat(64), &target, "js-debug");
        assert!(wrong.unwrap_err().contains("danneggiato"));
        assert_eq!(fs::read_dir(folder).unwrap().count(), 0);

        fs::write(&archive, &content).unwrap();
        let right = checksum(&archive).unwrap();
        install_archive(&archive, &right, &target, "js-debug").unwrap();
        assert!(target.join("a.js").is_file());
        // Non restano file di lavoro.
        assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
    }
}
