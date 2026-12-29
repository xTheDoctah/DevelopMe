//! Riconosce gli strumenti di un progetto dai suoi file e propone cosa eseguire.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

use crate::{
    debuggable, dev_server,
    project::Module,
    run::{self, DebugConfiguration, RunConfiguration},
};

/// Cartelle che contengono risultati o dipendenze, non progetti.
const SKIPPED: [&str; 7] = [
    "node_modules",
    "target",
    "build",
    "dist",
    "out",
    "venv",
    "__pycache__",
];
const PYTHON_FILES: [&str; 8] = [
    "pyproject.toml",
    "requirements.txt",
    "Pipfile",
    "setup.py",
    "manage.py",
    "environment.yml",
    "main.py",
    "app.py",
];
const GRADLE_BUILD: [&str; 2] = ["build.gradle", "build.gradle.kts"];
const GRADLE_SETTINGS: [&str; 2] = ["settings.gradle", "settings.gradle.kts"];

struct Tool {
    /// Usato in `.devme`: non va cambiato.
    kind: &'static str,
    title: &'static str,
    /// I comandi da proporre. Nessuno se la cartella non usa lo strumento.
    commands: fn(&Path) -> Vec<String>,
    is_workspace: fn(&Path) -> bool,
}

const TOOLS: [Tool; 6] = [
    Tool {
        kind: "cargo",
        title: "Cargo",
        commands: cargo,
        is_workspace: |folder| {
            let manifest = read(folder.join("Cargo.toml"));
            manifest
                .lines()
                .any(|line| line.trim_start().starts_with("[workspace"))
        },
    },
    Tool {
        kind: "maven",
        title: "Maven",
        commands: maven,
        is_workspace: |folder| read(folder.join("pom.xml")).contains("<modules>"),
    },
    Tool {
        kind: "gradle",
        title: "Gradle",
        commands: gradle,
        is_workspace: |folder| {
            let settings = GRADLE_SETTINGS.map(|name| read(folder.join(name)));
            let mut lines = settings.iter().flat_map(|text| text.lines());
            lines.any(|line| {
                let rest = line.trim_start().strip_prefix("include");
                rest.is_some_and(|rest| rest.starts_with([' ', '(']))
            })
        },
    },
    Tool {
        kind: "java",
        title: "Java",
        commands: java,
        is_workspace: |_| false,
    },
    Tool {
        kind: "node",
        title: "Node",
        commands: node,
        is_workspace: |folder| {
            folder.join("pnpm-workspace.yaml").is_file()
                || !read_json(&folder.join("package.json"))["workspaces"].is_null()
        },
    },
    Tool {
        kind: "python",
        title: "Python",
        commands: python,
        is_workspace: |folder| read(folder.join("pyproject.toml")).contains("[tool.uv.workspace]"),
    },
];

/// Gli strumenti del progetto. Ognuno si cerca nella radice e, se lì non c'è, nelle
/// sue sottocartelle dirette: i moduli di Maven non vanno ripetuti.
pub fn modules(root: &Path) -> Vec<Module> {
    let folders = subfolders(root);
    let mut found = Vec::new();
    for tool in &TOOLS {
        let module = |directory: &str| {
            let folder = root.join(directory);
            (!(tool.commands)(&folder).is_empty()).then(|| Module {
                kind: tool.kind.into(),
                directory: directory.into(),
                workspace: (tool.is_workspace)(&folder),
            })
        };
        match module("") {
            Some(module) => found.push(module),
            None => found.extend(folders.iter().filter_map(|folder| module(folder))),
        }
    }
    found
}

/// I comandi tipici degli strumenti indicati.
pub fn commands(root: &Path, modules: &[Module]) -> Vec<RunConfiguration> {
    let mut found = Vec::new();
    for module in modules {
        let Some(tool) = TOOLS.iter().find(|tool| tool.kind == module.kind) else {
            continue;
        };
        let folder = root.join(&module.directory);
        let commands = (tool.commands)(&folder).into_iter();
        found.extend(commands.map(|command| RunConfiguration {
            name: match module.directory.as_str() {
                "" => command.clone(),
                directory => format!("{command} ({directory})"),
            },
            debug: match tool.kind {
                "node" if folder.join("angular.json").is_file() => angular_debug(&folder, &command),
                _ => debuggable::find(tool.kind, &folder, &command),
            },
            command,
            directory: module.directory.clone(),
            ..RunConfiguration::default()
        }));
    }
    found
}

/// Il comando che installa le dipendenze del progetto, se serve.
pub fn install(root: &Path, modules: &[Module]) -> Option<RunConfiguration> {
    let is_install = |command: &str| {
        ["npm install", "pnpm install", "yarn install", "bun install"].contains(&command)
            || command == "uv sync"
            || command.contains("-m pip install -r ")
    };
    let mut found = commands(root, modules).into_iter();
    found.find(|found| is_install(&found.command))
}

/// Un tipo di `.devme` che non esiste.
pub fn unknown_kind(modules: &[Module]) -> Option<&str> {
    let known = |module: &&Module| !TOOLS.iter().any(|tool| tool.kind == module.kind);
    modules
        .iter()
        .find(known)
        .map(|module| module.kind.as_str())
}

/// Per esempio "Maven (workspace), Node in frontend".
pub fn describe(modules: &[Module]) -> String {
    let describe = |module: &Module| {
        let tool = TOOLS.iter().find(|tool| tool.kind == module.kind);
        let mut text = tool
            .map_or(module.kind.as_str(), |tool| tool.title)
            .to_owned();
        if module.workspace {
            text += " (workspace)";
        }
        if !module.directory.is_empty() {
            text += &format!(" in {}", module.directory);
        }
        text
    };
    modules.iter().map(describe).collect::<Vec<_>>().join(", ")
}

/// Come eseguire un singolo file. `None` se da solo non si può.
pub fn file(root: &Path, file: &Path) -> Option<RunConfiguration> {
    let extension = file.extension()?.to_str()?;
    let markers: &[&str] = match extension {
        "py" => &PYTHON_FILES[..6],
        "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" => &["package.json"],
        "java" => &["pom.xml", GRADLE_BUILD[0], GRADLE_BUILD[1]],
        _ => return None,
    };
    // Il progetto a cui appartiene il file può essere una sottocartella.
    let directory = file
        .parent()?
        .ancestors()
        .take_while(|folder| folder.starts_with(root))
        .find(|folder| has_any(folder, markers))
        .unwrap_or(root);
    let relative = file.strip_prefix(directory).unwrap_or(file);
    let quoted = quote(&relative.display().to_string());
    let command = match extension {
        "py" => format!("{} {quoted}", python_command(directory)),
        "java" => java_file(directory, file, &quoted)?,
        _ => {
            let package = read_json(&directory.join("package.json"));
            let manager = Manager::of(directory, &package);
            let typescript = extension.ends_with("ts");
            let local = |name: &str| directory.join("node_modules/.bin").join(name).exists();
            match manager {
                Manager::Bun => format!("bun {quoted}"),
                _ if typescript && local("tsx") => format!("{} tsx {quoted}", manager.execute()),
                _ if typescript && local("ts-node") => {
                    format!("{} ts-node {quoted}", manager.execute())
                }
                // Node esegue anche TypeScript, dalla versione 22.18.
                _ => format!("node {quoted}"),
            }
        }
    };
    // Bun ha un debugger tutto suo.
    let debug = file_debug(extension, &relative.to_string_lossy());
    let debug = debug.filter(|_| !command.starts_with("bun "));
    Some(RunConfiguration {
        name: file.file_name()?.to_string_lossy().into_owned(),
        command,
        directory: directory
            .strip_prefix(root)
            .ok()?
            .to_string_lossy()
            .into_owned(),
        debug,
        ..RunConfiguration::default()
    })
}

/// Come eseguire un solo file con il debugger, senza una configurazione. `program` è relativo
/// alla cartella in cui si esegue. I linguaggi che non sono qui la richiedono.
fn file_debug(extension: &str, program: &str) -> Option<DebugConfiguration> {
    let adapter = match extension {
        "py" => run::PYTHON,
        "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" => run::NODE,
        "java" => run::JAVA,
        _ => return None,
    };
    Some(DebugConfiguration {
        adapter: adapter.into(),
        program: program.into(),
        ..DebugConfiguration::default()
    })
}

/// Le sottocartelle dirette, senza quelle nascoste, di dipendenze e di risultati.
pub fn subfolders(root: &Path) -> Vec<String> {
    let mut folders: Vec<_> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.') && !SKIPPED.contains(&name.as_str()))
        .collect();
    folders.sort();
    folders
}

fn has_any(folder: &Path, names: &[&str]) -> bool {
    names.iter().any(|name| folder.join(name).is_file())
}

/// Un file assente vale come vuoto.
pub fn read(path: PathBuf) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

pub fn read_json(path: &Path) -> Value {
    fs::read_to_string(path)
        .ok()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

/// Testo preso dai file del progetto che può finire in una riga di shell.
fn is_safe(name: &str) -> bool {
    let safe = |ch: char| ch.is_ascii_alphanumeric() || "-_:.".contains(ch);
    !name.is_empty() && name.chars().all(safe) && !name.starts_with('-')
}

/// Un percorso come argomento della shell del sistema.
fn quote(path: &str) -> String {
    let plain = |ch: char| ch.is_alphanumeric() || "-_./\\:".contains(ch);
    if cfg!(windows) {
        match path.chars().all(plain) {
            true => path.to_owned(),
            false => format!("\"{path}\""),
        }
    } else if path.chars().all(|ch| plain(ch) && ch != '\\') {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// Lo script incluso nel progetto, se c'è, altrimenti il programma installato.
fn wrapper(folder: &Path, script: &str, windows: &str, installed: &str) -> String {
    if cfg!(windows) && folder.join(windows).is_file() {
        windows.to_owned()
    } else if !cfg!(windows) && folder.join(script).is_file() {
        format!("./{script}")
    } else {
        installed.to_owned()
    }
}

fn cargo(folder: &Path) -> Vec<String> {
    let manifest = folder.join("Cargo.toml");
    if !manifest.is_file() {
        return Vec::new();
    }
    let mut found = vec!["cargo run".into(), "cargo test".into()];
    let is_library = folder.join("src/lib.rs").is_file() && !folder.join("src/main.rs").is_file();
    // Un eseguibile può stare in `src/bin`, altrove, o in un altro pacchetto del workspace.
    if is_library && !folder.join("src/bin").is_dir() {
        let manifest = read(manifest);
        if !manifest.contains("[[bin]]") && !manifest.contains("[workspace") {
            found.remove(0);
        }
    }
    found
}

// --- Java ---

fn maven_command(folder: &Path) -> String {
    wrapper(folder, "mvnw", "mvnw.cmd", "mvn")
}

fn maven(folder: &Path) -> Vec<String> {
    if !folder.join("pom.xml").is_file() {
        return Vec::new();
    }
    let pom = read(folder.join("pom.xml"));
    let start = [
        ("spring-boot-maven-plugin", "spring-boot:run"),
        ("quarkus-maven-plugin", "quarkus:dev"),
        ("exec-maven-plugin", "compile exec:java"),
    ];
    let start = start.iter().find(|(plugin, _)| pom.contains(plugin));
    let maven = maven_command(folder);
    start
        .map(|(_, goal)| *goal)
        .into_iter()
        .chain(["test", "package", "clean install"])
        .map(|goal| format!("{maven} {goal}"))
        .collect()
}

fn gradle(folder: &Path) -> Vec<String> {
    if !has_any(folder, &GRADLE_BUILD) && !has_any(folder, &GRADLE_SETTINGS) {
        return Vec::new();
    }
    // Il modulo che si avvia di solito è una sottocartella, come `app`.
    let modules = subfolders(folder);
    let builds: Vec<_> = std::iter::once(folder.to_owned())
        .chain(modules.iter().map(|module| folder.join(module)))
        .flat_map(|folder| GRADLE_BUILD.map(|name| read(folder.join(name))))
        .collect();
    let any = |found: &dyn Fn(&str) -> bool| builds.iter().any(|build| found(build));
    let start = if any(&|build| build.contains("org.springframework.boot")) {
        Some("bootRun")
    } else if any(&|build| build.contains("io.quarkus")) {
        Some("quarkusDev")
    } else if any(&applies_application) {
        Some("run")
    } else {
        None
    };
    let gradle = wrapper(folder, "gradlew", "gradlew.bat", "gradle");
    start
        .into_iter()
        .chain(["test", "build", "clean"])
        .map(|task| format!("{gradle} {task}"))
        .collect()
}

/// Il plugin `application`, in Groovy o in Kotlin.
fn applies_application(build: &str) -> bool {
    build.lines().map(str::trim).any(|line| {
        line == "application"
            || [
                "id 'application'",
                "id \"application\"",
                "id(\"application\")",
            ]
            .iter()
            .any(|plugin| line.starts_with(plugin))
            || (line.starts_with("apply plugin") && line.contains("application"))
    })
}

/// Un progetto senza Maven né Gradle: le classi con un `main`, nella cartella o in `src`.
fn java(folder: &Path) -> Vec<String> {
    let built = |folder: &Path| {
        folder.join("pom.xml").is_file()
            || has_any(folder, &GRADLE_BUILD)
            || has_any(folder, &GRADLE_SETTINGS)
    };
    if built(folder) || folder.parent().is_some_and(built) {
        return Vec::new();
    }
    let mut found = Vec::new();
    for directory in ["", "src"] {
        let entries = fs::read_dir(folder.join(directory)).into_iter().flatten();
        for path in entries.filter_map(Result::ok).map(|entry| entry.path()) {
            if path
                .extension()
                .is_some_and(|extension| extension == "java")
            {
                let relative = path.strip_prefix(folder).unwrap_or(&path);
                let quoted = quote(&relative.display().to_string());
                found.extend(java_file(folder, &path, &quoted));
            }
        }
    }
    found.sort();
    found
}

fn java_file(folder: &Path, file: &Path, quoted: &str) -> Option<String> {
    let source = read(file.to_owned());
    if !source.contains("void main(") {
        return None;
    }
    if folder.join("pom.xml").is_file() {
        // Con Maven servono le dipendenze e le altre classi.
        let package = source.lines().find_map(|line| {
            let name = line.trim().strip_prefix("package ")?;
            Some(name.split(';').next()?.trim().to_owned())
        });
        let class = file.file_stem()?.to_str()?;
        let class = match package {
            Some(package) => format!("{package}.{class}"),
            None => class.to_owned(),
        };
        let maven = maven_command(folder);
        return is_safe(&class)
            .then(|| format!("{maven} compile exec:java -Dexec.mainClass={class}"));
    }
    // Gradle non sa avviare una classe qualsiasi.
    (!has_any(folder, &GRADLE_BUILD)).then(|| format!("java {quoted}"))
}

// --- Node ---

#[derive(Clone, Copy, PartialEq)]
enum Manager {
    Npm,
    Pnpm,
    Yarn,
    Bun,
}

impl Manager {
    fn of(folder: &Path, package: &Value) -> Self {
        let declared = package["packageManager"].as_str().unwrap_or_default();
        let declared = declared.split('@').next().unwrap_or_default();
        let locked = |names: &[&str]| has_any(folder, names);
        match declared {
            "npm" => Self::Npm,
            "pnpm" => Self::Pnpm,
            "yarn" => Self::Yarn,
            "bun" => Self::Bun,
            _ if locked(&["pnpm-lock.yaml"]) => Self::Pnpm,
            _ if locked(&["yarn.lock"]) => Self::Yarn,
            _ if locked(&["bun.lock", "bun.lockb"]) => Self::Bun,
            _ => Self::Npm,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::Yarn => "yarn",
            Self::Bun => "bun",
        }
    }

    /// Per avviare un programma installato nel progetto.
    fn execute(self) -> &'static str {
        match self {
            Self::Npm => "npx",
            Self::Pnpm => "pnpm exec",
            Self::Yarn => "yarn run",
            Self::Bun => "bunx",
        }
    }
}

fn node(folder: &Path) -> Vec<String> {
    const FIRST: [&str; 3] = ["dev", "start", "serve"];
    if !folder.join("package.json").is_file() {
        return Vec::new();
    }
    let package = read_json(&folder.join("package.json"));
    let manager = Manager::of(folder, &package);
    let angular = folder.join("angular.json").is_file();
    let mut scripts: Vec<(&str, &str)> = package["scripts"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, script)| Some((name.as_str(), script.as_str()?)))
        // `ng` da solo mostra soltanto l'aiuto.
        .filter(|(name, _)| is_safe(name) && !(angular && *name == "ng"))
        .collect();
    scripts.sort_by_key(|(name, _)| {
        FIRST
            .iter()
            .position(|first| first == name)
            .unwrap_or(FIRST.len())
    });
    let mut found: Vec<_> = scripts
        .iter()
        .map(|(name, _)| format!("{} run {name}", manager.name()))
        .collect();
    if angular {
        for task in ["ng serve", "ng build", "ng test"] {
            if !scripts.iter().any(|(_, script)| script.contains(task)) {
                found.push(format!("{} {task}", manager.execute()));
            }
        }
    }
    let uses = |name: &str| {
        ["dependencies", "devDependencies"]
            .iter()
            .any(|group| package[*group].get(name).is_some())
    };
    if uses("typescript") && folder.join("tsconfig.json").is_file() {
        found.push(format!("{} tsc --noEmit", manager.execute()));
    }
    found.push(format!("{} install", manager.name()));
    found
}

/// Come esaminare nel browser un progetto di Angular, se `command` ne avvia il server.
fn angular_debug(folder: &Path, command: &str) -> Option<DebugConfiguration> {
    const SERVE: &str = "ng serve";
    let workspace = read_json(&folder.join("angular.json"));
    let projects = workspace["projects"].as_object()?;
    let package = read_json(&folder.join("package.json"));
    let script = command.split_once(" run ").map(|(_, name)| name);
    let script = script.and_then(|name| package["scripts"][name].as_str());
    let (_, options) = script.unwrap_or(command).split_once(SERVE)?;
    // Uno script può continuare con altri comandi.
    let options = options.split(['&', '|', ';']).next().unwrap_or_default();
    let words: Vec<_> = options.split_whitespace().collect();
    let flag = |name: &str| {
        let mut rest = words
            .iter()
            .skip_while(|word| word.split('=').next() != Some(name));
        let first = rest.next()?;
        let value = first.split_once('=').map(|(_, value)| value);
        Some(value.or(rest.next().copied()).unwrap_or_default())
    };

    // Il progetto indicato, o il primo che si può avviare.
    let serve = |project: &Value| {
        // Le versioni vecchie e i file scritti a mano possono usare l'altro nome.
        let targets = ["architect", "targets"].map(|name| project[name]["serve"].clone());
        targets.into_iter().find(|serve| !serve.is_null())
    };
    let named = words.first().and_then(|name| projects.get(*name));
    let serve = named
        .and_then(serve)
        .or_else(|| projects.values().find_map(serve))?;
    let default = serve["defaultConfiguration"].as_str().unwrap_or_default();
    let configured = |name: &str| {
        let more = &serve["configurations"][default][name];
        [more, &serve["options"][name]]
            .into_iter()
            .find(|value| !value.is_null())
            .cloned()
    };
    let port = flag("--port").and_then(|port| port.parse().ok());
    let port = port
        .or_else(|| configured("port")?.as_u64())
        .unwrap_or(4200);
    let secure = match flag("--ssl") {
        Some(value) => value != "false",
        None => configured("ssl") == Some(true.into()),
    };
    let scheme = if secure { "https" } else { "http" };
    let address = format!("{scheme}://localhost:{port}");
    Some(DebugConfiguration {
        adapter: run::BROWSER.into(),
        // Quello predefinito si può omettere.
        program: if address == dev_server::DEFAULT {
            String::new()
        } else {
            address
        },
        ..DebugConfiguration::default()
    })
}

// --- Python ---

#[derive(Clone, Copy, PartialEq)]
enum Environment {
    Uv,
    Poetry,
    Pdm,
    Pipenv,
    Hatch,
    Conda,
    Pip,
}

impl Environment {
    fn of(folder: &Path) -> Self {
        let project = read(folder.join("pyproject.toml"));
        let uses = |lock: &str, table: &str| {
            folder.join(lock).is_file() || project.lines().any(|line| line.starts_with(table))
        };
        if uses("uv.lock", "[tool.uv") {
            Self::Uv
        } else if uses("poetry.lock", "[tool.poetry") {
            Self::Poetry
        } else if uses("pdm.lock", "[tool.pdm") {
            Self::Pdm
        } else if folder.join("Pipfile").is_file() {
            Self::Pipenv
        } else if uses("hatch.toml", "[tool.hatch.env") {
            Self::Hatch
        } else if conda_name(folder).is_some() {
            Self::Conda
        } else {
            Self::Pip
        }
    }
}

fn conda_name(folder: &Path) -> Option<String> {
    let environment = read(folder.join("environment.yml"));
    let name = environment
        .lines()
        .find_map(|line| line.strip_prefix("name:"))?
        .trim();
    is_safe(name).then(|| name.to_owned())
}

fn system_python() -> &'static str {
    if cfg!(windows) { "python" } else { "python3" }
}

fn virtual_python(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}\\Scripts\\python.exe")
    } else {
        format!("{name}/bin/python")
    }
}

/// L'ambiente virtuale già creato nella cartella.
fn existing_python(folder: &Path) -> Option<String> {
    [".venv", "venv"]
        .map(virtual_python)
        .into_iter()
        .find(|python| folder.join(python).exists())
}

/// Come avviare Python con le dipendenze del progetto.
fn python_command(folder: &Path) -> String {
    match Environment::of(folder) {
        Environment::Uv => "uv run python".into(),
        Environment::Poetry => "poetry run python".into(),
        Environment::Pdm => "pdm run python".into(),
        Environment::Pipenv => "pipenv run python".into(),
        Environment::Hatch => "hatch run python".into(),
        Environment::Conda => format!(
            "conda run --no-capture-output -n {} python",
            conda_name(folder).unwrap_or_default()
        ),
        Environment::Pip => existing_python(folder).unwrap_or_else(|| system_python().into()),
    }
}

/// Dove si trova l'interprete di un progetto.
pub enum Interpreter {
    /// In un ambiente virtuale del progetto.
    Local(PathBuf),
    /// Un programma da cercare nel `PATH`.
    System(&'static str),
    /// Lo sa lo strumento che gestisce l'ambiente, che risponde senza crearlo.
    Managed {
        tool: &'static str,
        arguments: Vec<String>,
        /// Risponde con la cartella dell'ambiente, non con l'interprete.
        is_folder: bool,
        /// Il comando che crea l'ambiente.
        create: &'static str,
    },
    /// L'ambiente non c'è ancora: lo crea questo comando.
    Missing(&'static str),
}

pub struct PythonProject {
    pub folder: PathBuf,
    pub interpreter: Interpreter,
    /// Come aggiungere debugpy, da mostrare all'utente.
    pub install_debugpy: String,
}

/// Il Python delle dipendenze del progetto a cui appartiene `directory`, come programma da
/// avviare direttamente e non come comando di shell.
pub fn python_project(root: &Path, directory: &Path) -> PythonProject {
    let above = || (directory.ancestors()).take_while(|folder| folder.starts_with(root));
    let folder = above()
        .find(|folder| existing_python(folder).is_some() || has_any(folder, &PYTHON_FILES[..6]))
        .unwrap_or(directory);
    // Chi fa parte di un workspace di uv può non dirlo nei suoi file.
    let in_uv = || above().any(|folder| Environment::of(folder) == Environment::Uv);
    let environment = match Environment::of(folder) {
        Environment::Pip if in_uv() => Environment::Uv,
        environment => environment,
    };
    let local = || existing_python(folder).map(|python| folder.join(python));
    // Un workspace di uv ha un solo ambiente, nella cartella più in alto.
    let shared = || above().find_map(|folder| Some(folder.join(existing_python(folder)?)));
    let managed = |tool, arguments: &[&str], create| Interpreter::Managed {
        tool,
        arguments: arguments.iter().map(|&argument| argument.into()).collect(),
        is_folder: tool == "hatch",
        create,
    };
    let or_local = |other: Interpreter| local().map_or(other, Interpreter::Local);
    let (interpreter, install) = match environment {
        Environment::Uv => (
            shared().map_or(Interpreter::Missing("uv sync"), Interpreter::Local),
            "`uv add --dev debugpy`".to_owned(),
        ),
        Environment::Poetry => (
            or_local(managed(
                "poetry",
                &["env", "info", "--executable"],
                "poetry install",
            )),
            "`poetry add --group dev debugpy`".to_owned(),
        ),
        Environment::Pdm => (
            or_local(managed("pdm", &["info", "--python"], "pdm install")),
            "`pdm add --dev debugpy`".to_owned(),
        ),
        Environment::Pipenv => (
            or_local(managed("pipenv", &["--py"], "pipenv install --dev")),
            "`pipenv install --dev debugpy`".to_owned(),
        ),
        Environment::Hatch => (
            managed("hatch", &["env", "find"], "hatch env create"),
            "debugpy tra le `dependencies` dell'ambiente di Hatch".to_owned(),
        ),
        Environment::Conda => {
            let name = conda_name(folder).unwrap_or_default();
            let script = "import sys; print(sys.executable)";
            (
                managed(
                    "conda",
                    &["run", "-n", &name, "python", "-c", script],
                    "conda env create -f environment.yml",
                ),
                format!("`conda install -n {name} debugpy`"),
            )
        }
        Environment::Pip => match shared() {
            Some(python) => {
                let quoted = quote(&python.display().to_string());
                let install = format!("`{quoted} -m pip install debugpy`");
                (Interpreter::Local(python), install)
            }
            // Molti sistemi non permettono di aggiungere pacchetti al loro Python.
            None => (
                Interpreter::System(system_python()),
                format!(
                    "`{} -m venv .venv` e poi `{} -m pip install debugpy`",
                    system_python(),
                    virtual_python(".venv")
                ),
            ),
        },
    };
    PythonProject {
        folder: folder.to_owned(),
        interpreter,
        install_debugpy: install,
    }
}

/// L'interprete di un ambiente virtuale.
pub fn python_in(environment: &Path) -> PathBuf {
    virtual_python(&environment.display().to_string()).into()
}

fn python(folder: &Path) -> Vec<String> {
    if !has_any(folder, &PYTHON_FILES) {
        return Vec::new();
    }
    let python = python_command(folder);
    let mut found = Vec::new();
    if folder.join("manage.py").is_file() {
        for task in ["runserver", "migrate", "test"] {
            found.push(format!("{python} manage.py {task}"));
        }
    }
    for name in ["main.py", "app.py"] {
        if folder.join(name).is_file() {
            found.push(format!("{python} {name}"));
        }
    }
    let project = read(folder.join("pyproject.toml"));
    let requirements = folder.join("requirements.txt").is_file();
    let mentions = ["requirements.txt", "requirements-dev.txt", "Pipfile"]
        .iter()
        .any(|name| read(folder.join(name)).contains("pytest"));
    if mentions || project.contains("pytest") || folder.join("pytest.ini").is_file() {
        found.push(format!("{python} -m pytest"));
    }
    let install = match Environment::of(folder) {
        Environment::Uv => Some("uv sync".into()),
        Environment::Poetry => Some("poetry install".into()),
        Environment::Pdm => Some("pdm install".into()),
        Environment::Pipenv => Some("pipenv install --dev".into()),
        // Hatch prepara l'ambiente da solo.
        Environment::Hatch => None,
        Environment::Conda => Some("conda env update -f environment.yml".into()),
        Environment::Pip => {
            let packages = if requirements {
                Some("-r requirements.txt")
            } else if project.contains("[build-system]") || folder.join("setup.py").is_file() {
                Some("-e .")
            } else {
                None
            };
            packages.map(|packages| match existing_python(folder) {
                Some(python) => format!("{python} -m pip install {packages}"),
                // Mai nel Python di sistema: prima si crea un ambiente per il progetto.
                None => format!(
                    "{} -m venv .venv && {} -m pip install {packages}",
                    system_python(),
                    virtual_python(".venv")
                ),
            })
        }
    };
    found.extend(install);
    found
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn project(root: &Path) -> Vec<RunConfiguration> {
        commands(root, &modules(root))
    }

    #[test]
    fn workspaces_and_folders_are_described() {
        let folder = folder(&[
            ("pom.xml", "<modules><module>a</module></modules>"),
            ("a/pom.xml", ""),
            ("settings.gradle", "include 'app'"),
            ("web/package.json", r#"{"workspaces": ["x"]}"#),
        ]);
        let mut found = modules(folder.path());
        assert_eq!(
            describe(&found),
            "Maven (workspace), Gradle (workspace), Node (workspace) in web"
        );
        assert_eq!(unknown_kind(&found), None);
        found[0].kind = "ant".into();
        assert_eq!(unknown_kind(&found), Some("ant"));
        let commands = commands(folder.path(), &found[2..]);
        assert_eq!(commands[0].name, "npm install (web)");
    }

    fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = folder.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        folder
    }

    fn names(files: &[(&str, &str)]) -> Vec<String> {
        let folder = folder(files);
        let found = project(folder.path()).into_iter();
        found.map(|configuration| configuration.name).collect()
    }

    fn command(files: &[(&str, &str)], name: &str) -> Option<(String, String)> {
        let folder = folder(files);
        let found = file(folder.path(), &folder.path().join(name))?;
        Some((found.command, found.directory))
    }

    #[test]
    fn scripts_use_the_package_manager_and_unsafe_names_are_skipped() {
        let package = r#"{"scripts": {"build": "x", "dev": "vite", "x; rm -rf .": "male"}}"#;
        assert_eq!(
            names(&[("Cargo.toml", ""), ("package.json", package)]),
            [
                "cargo run",
                "cargo test",
                "npm run dev",
                "npm run build",
                "npm install"
            ]
        );
        for (lock, manager) in [
            ("pnpm-lock.yaml", "pnpm"),
            ("yarn.lock", "yarn"),
            ("bun.lock", "bun"),
        ] {
            let found = names(&[("package.json", package), (lock, "")]);
            assert_eq!(found[0], format!("{manager} run dev"));
            assert_eq!(found[2], format!("{manager} install"));
        }
        let declared = r#"{"packageManager": "pnpm@9.1.0"}"#;
        assert_eq!(
            names(&[("package.json", declared), ("yarn.lock", "")]),
            ["pnpm install"]
        );
    }

    #[test]
    fn angular_and_typescript() {
        let package = r#"{"scripts": {"ng": "ng", "start": "ng serve"},
            "devDependencies": {"typescript": "5"}}"#;
        assert_eq!(
            names(&[
                ("package.json", package),
                ("angular.json", "{}"),
                ("tsconfig.json", "{}")
            ]),
            [
                "npm run start",
                "npx ng build",
                "npx ng test",
                "npx tsc --noEmit",
                "npm install"
            ]
        );
    }

    /// Gli indirizzi proposti per il debug nel browser, con questo script e questo `serve`.
    fn page(script: &str, serve: &str) -> Vec<(String, String)> {
        let folder = tempfile::tempdir().unwrap();
        let package = json!({"scripts": {"start": script, "build": "ng build"}});
        let serve: Value = serde_json::from_str(serve).unwrap();
        let workspace = json!({"projects": {
            "libreria": {"architect": {"build": {}}},
            "web": {"architect": {"serve": serve}},
            "altro": {"targets": {"serve": {"options": {"port": 4400}}}},
        }});
        for (name, value) in [("package.json", package), ("angular.json", workspace)] {
            fs::write(folder.path().join(name), value.to_string()).unwrap();
        }
        let found = commands(folder.path(), &modules(folder.path()));
        let found = found.into_iter().filter_map(|found| {
            let debug = found.debug?;
            assert_eq!(debug.adapter, run::BROWSER);
            Some((found.command, debug.program))
        });
        found.collect()
    }

    #[test]
    fn angular_is_debugged_in_the_browser() {
        let start = |address: &str| vec![("npm run start".to_owned(), address.to_owned())];
        let served = r#"{"options": {"port": 5000}, "defaultConfiguration": "sviluppo",
            "configurations": {"sviluppo": {"ssl": true}}}"#;
        for (script, serve, address) in [
            ("ng serve web", "{}", ""),
            ("ng serve web", served, "https://localhost:5000"),
            ("ng serve altro", "{}", "http://localhost:4400"),
            (
                "ng serve web --port=4300 --open",
                served,
                "https://localhost:4300",
            ),
            (
                "ng serve web --ssl false --port 1 && echo --port 2",
                served,
                "http://localhost:1",
            ),
        ] {
            assert_eq!(page(script, serve), start(address), "{script}");
        }
        // Senza uno script che lo avvia si propone già `ng serve`.
        let found = page("vite", "{}");
        assert_eq!(found[0].0, "npx ng serve");
    }

    #[test]
    fn maven_and_gradle_start_the_application() {
        let wrapper = if cfg!(windows) { "mvnw.cmd" } else { "./mvnw" };
        let found = names(&[
            (
                "pom.xml",
                "<artifactId>spring-boot-maven-plugin</artifactId>",
            ),
            ("mvnw", ""),
            ("mvnw.cmd", ""),
            ("modulo/pom.xml", ""),
        ]);
        assert_eq!(found[0], format!("{wrapper} spring-boot:run"));
        assert_eq!(found.len(), 4, "il modulo non va ripetuto");
        assert_eq!(names(&[("pom.xml", "")])[0], "mvn test");
        assert_eq!(
            names(&[
                ("settings.gradle.kts", ""),
                ("app/build.gradle.kts", "plugins {\n    application\n}")
            ])[0],
            "gradle run"
        );
        assert_eq!(names(&[("build.gradle", "")])[0], "gradle test");
    }

    #[test]
    fn plain_java_is_found_only_without_a_build_tool() {
        let main = "class A { public static void main(String[] a) {} }";
        let files = [("src/A.java", main), ("B.java", "class B {}")];
        let source = Path::new("src").join("A.java");
        assert_eq!(names(&files), [format!("java {}", source.display())]);
        let with_maven = [files[0], ("pom.xml", "")];
        assert!(
            !names(&with_maven)
                .iter()
                .any(|name| name.starts_with("java"))
        );
    }

    #[test]
    fn python_tools() {
        for (file, text, run, install) in [
            ("uv.lock", "", "uv run python main.py", "uv sync"),
            (
                "poetry.lock",
                "",
                "poetry run python main.py",
                "poetry install",
            ),
            ("pdm.lock", "", "pdm run python main.py", "pdm install"),
            (
                "Pipfile",
                "",
                "pipenv run python main.py",
                "pipenv install --dev",
            ),
            (
                "environment.yml",
                "name: prova\n",
                "conda run --no-capture-output -n prova python main.py",
                "conda env update -f environment.yml",
            ),
        ] {
            assert_eq!(names(&[("main.py", ""), (file, text)]), [run, install]);
        }
        assert_eq!(
            names(&[
                ("main.py", ""),
                ("pyproject.toml", "[tool.hatch.envs.default]")
            ]),
            ["hatch run python main.py"]
        );
    }

    #[test]
    fn pip_never_installs_in_the_system_python() {
        let requirements = ("requirements.txt", "pytest\n");
        let (system, python) = (system_python(), virtual_python(".venv"));
        assert_eq!(
            names(&[requirements]),
            [
                format!("{system} -m pytest"),
                format!("{system} -m venv .venv && {python} -m pip install -r requirements.txt")
            ]
        );
        assert_eq!(
            names(&[requirements, (&python.replace('\\', "/"), "")]),
            [
                format!("{python} -m pytest"),
                format!("{python} -m pip install -r requirements.txt")
            ]
        );
    }

    #[test]
    fn subfolders_are_searched_and_named() {
        let folder = folder(&[
            ("backend/pom.xml", ""),
            ("frontend/package.json", "{}"),
            ("node_modules/x/package.json", "{}"),
            ("node_modules/package.json", "{}"),
        ]);
        let found = project(folder.path());
        assert_eq!(found[0].name, "mvn test (backend)");
        let last = found.last().unwrap();
        assert_eq!(last.name, "npm install (frontend)");
        assert_eq!(last.command, "npm install");
        assert_eq!(last.directory, "frontend");
        assert_eq!(found.len(), 4);
    }

    #[test]
    fn single_files() {
        let run = |files: &[(&str, &str)], name| command(files, name);
        let some = |command: &str, directory: &str| Some((command.into(), directory.into()));
        assert_eq!(run(&[("a.js", "")], "a.js"), some("node a.js", ""));
        assert_eq!(
            run(&[("web/package.json", "{}"), ("web/a.ts", "")], "web/a.ts"),
            some("node a.ts", "web")
        );
        assert_eq!(
            run(
                &[("package.json", "{}"), ("node_modules/.bin/tsx", "")],
                "a.ts"
            ),
            some("npx tsx a.ts", "")
        );
        assert_eq!(
            run(&[("uv.lock", ""), ("pyproject.toml", "")], "a.py"),
            some("uv run python a.py", "")
        );
        let main = "package it.prova;\nclass A { public static void main(String[] a) {} }";
        assert_eq!(run(&[("A.java", main)], "A.java"), some("java A.java", ""));
        assert_eq!(
            run(&[("pom.xml", ""), ("A.java", main)], "A.java"),
            some("mvn compile exec:java -Dexec.mainClass=it.prova.A", "")
        );
        assert_eq!(
            run(&[("build.gradle", ""), ("A.java", main)], "A.java"),
            None
        );
        assert_eq!(run(&[("A.java", "class A {}")], "A.java"), None);
        assert_eq!(run(&[("a.txt", "")], "a.txt"), None);
    }

    #[test]
    fn a_java_file_can_be_debugged_alone() {
        let folder = folder(&[("app/pom.xml", ""), ("app/src/A.java", JAVA_MAIN)]);
        let path = folder.path().join("app/src/A.java");
        let found = file(folder.path(), &path).unwrap();
        let debug = found.debug.unwrap();
        assert_eq!(
            (found.directory.as_str(), debug.adapter.as_str()),
            ("app", run::JAVA)
        );
        let program = Path::new("src").join("A.java");
        assert_eq!(Path::new(&debug.program), program);
    }

    const JAVA_MAIN: &str = "class A { public static void main(String[] a) {} }";

    #[cfg(unix)]
    #[test]
    fn paths_cannot_escape_the_quotes() {
        assert_eq!(quote("src/a.py"), "src/a.py");
        assert_eq!(quote("a b; rm 'x'.py"), r"'a b; rm '\''x'\''.py'");
    }
}
