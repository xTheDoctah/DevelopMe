//! Come si crea un progetto con ciascun generatore: i file inclusi, Spring Initializr, i
//! programmi ufficiali di Angular e Vite, i modelli dell'utente.
//!
//! Angular e Vite si creano con i loro programmi, che `npx` scarica nella versione attuale: le
//! scelte da offrire e i file cambiano a ogni versione, e una copia qui invecchierebbe. Per chi
//! non ha la rete resta il modello di Angular incluso.

use std::{
    env,
    path::{Path, PathBuf},
    time::Duration,
};

use developme_plugin_api::Process;

use crate::{
    archive,
    clone_project::find_program,
    creation::{self, Control, lines},
    debuggable, initializr,
    java_template::JavaProject,
    project::ProjectFile,
    sdk::{Kind, Sdks, major},
    templates::{Template, package_name},
    user_templates::UserTemplate,
};

/// Il primo avvio scarica il programma.
const NPX_LIMIT: Duration = Duration::from_secs(5 * 60);
const GIT_LIMIT: Duration = Duration::from_secs(30);

/// Le scelte di un'app Angular.
#[derive(Debug, Clone, PartialEq)]
pub struct Angular {
    pub style: String,
    pub routing: bool,
    pub ssr: bool,
    pub tests: bool,
}

pub enum Recipe {
    Bundled(&'static Template),
    Java(JavaProject),
    Spring {
        site: String,
        /// Quelli da mandare, già controllati.
        parameters: Vec<(&'static str, String)>,
    },
    /// Gli argomenti di `npx`.
    Npx(Vec<String>),
    User(UserTemplate),
}

pub struct Order {
    pub recipe: Recipe,
    pub name: String,
    pub root: PathBuf,
    pub git: bool,
    pub sdks: Sdks,
    /// Le versioni scelte per il progetto, da scrivere in `.devme`.
    pub java: Option<String>,
    pub node: Option<String>,
    /// Dove cercare i programmi, oltre alle versioni di Node di nvm.
    pub programs: Vec<PathBuf>,
}

#[derive(Debug, PartialEq)]
pub struct Created {
    /// Il file da aprire.
    pub main: Option<PathBuf>,
    /// Il progetto c'è, ma `git init` non è riuscito.
    pub warning: Option<String>,
}

/// Gli argomenti di `npx` per un'app Angular. Ogni domanda ha già una risposta: il programma non
/// ha una tastiera da cui riceverla.
pub fn angular(name: &str, options: &Angular) -> Vec<String> {
    let Angular {
        style,
        routing,
        ssr,
        tests,
    } = options;
    vec![
        "--yes".into(),
        "@angular/cli@latest".into(),
        "new".into(),
        package_name(name),
        "--defaults".into(),
        "--interactive=false".into(),
        format!("--style={style}"),
        format!("--routing={routing}"),
        format!("--ssr={ssr}"),
        format!("--skip-tests={}", !tests),
        "--ai-config=none".into(),
        "--package-manager=npm".into(),
        "--skip-git".into(),
        "--skip-install".into(),
    ]
}

/// Le scelte di un progetto di Vite.
#[derive(Debug, Clone, PartialEq)]
pub struct Vite {
    /// Il nome del suo modello, senza il linguaggio: `react`, o `vanilla` se non c'è.
    pub framework: &'static str,
    pub typescript: bool,
    /// Solo per React: ESLint invece di Oxlint.
    pub eslint: bool,
}

/// Gli argomenti di `npx` per un progetto di Vite.
pub fn vite(name: &str, options: &Vite) -> Vec<String> {
    let Vite {
        framework,
        typescript,
        eslint,
    } = options;
    let suffix = if *typescript { "-ts" } else { "" };
    let mut arguments: Vec<String> = vec![
        "--yes".into(),
        "create-vite@latest".into(),
        package_name(name),
        "--template".into(),
        format!("{framework}{suffix}"),
        "--no-interactive".into(),
    ];
    if *eslint {
        arguments.push("--eslint".into());
    }
    arguments
}

pub fn make(control: &Control, order: &Order) -> Result<Created, String> {
    let (main, warning) = creation::build(control, &order.root, |work| {
        let ready = fill(control, order, work)?;
        let main = main_file(&order.recipe, &ready);
        let main = main.and_then(|main| Some(main.strip_prefix(&ready).ok()?.to_owned()));
        describe(order, &ready)?;
        let warning = order.git.then(|| init_git(control, &ready).err()).flatten();
        Ok((ready, (main, warning)))
    })?;
    Ok(Created {
        main: main.map(|main| order.root.join(main)),
        warning,
    })
}

/// Crea i file dentro `work` e restituisce la cartella del progetto.
fn fill(control: &Control, order: &Order, work: &Path) -> Result<PathBuf, String> {
    let ready = work.join("progetto");
    let explain = |error: std::io::Error| error.to_string();
    let name = &order.name;
    match &order.recipe {
        Recipe::Bundled(template) => {
            std::fs::create_dir(&ready).map_err(explain)?;
            template.write(&ready, name).map_err(explain)?;
        }
        Recipe::Java(project) => {
            std::fs::create_dir(&ready).map_err(explain)?;
            project.write(&ready).map_err(explain)?;
        }
        Recipe::User(template) => template.write(control, &ready, name)?,
        Recipe::Spring { site, parameters } => {
            control.say("Chiedo il progetto a Spring Initializr…");
            let file = work.join("progetto.tgz");
            let entries = initializr::project(control, site, parameters, &file)?;
            std::fs::create_dir(&ready).map_err(explain)?;
            archive::write(&entries, &ready).map_err(explain)?;
        }
        Recipe::Npx(arguments) => {
            control.say("Avvio npx…");
            npx(control, order, arguments, work)?;
            // Il programma crea una cartella con il nome del progetto adattato.
            let made = work.join(package_name(name));
            if !made.join("package.json").is_file() {
                return Err("il generatore è finito senza creare il progetto".into());
            }
            return Ok(made);
        }
    }
    Ok(ready)
}

fn npx(control: &Control, order: &Order, arguments: &[String], work: &Path) -> Result<(), String> {
    // Il progetto non c'è ancora: la versione è quella scelta nella finestra.
    let chosen = ProjectFile {
        node: order.node.clone(),
        ..ProjectFile::default()
    };
    let tools = (order.sdks).environment_for(&chosen, work, work, "npx");
    let tools = tools.map_err(|missing| {
        format!(
            "serve {} {}, che non è installato",
            missing.kind.title(),
            missing.version
        )
    })?;
    let chosen = tools.iter().find(|(name, _)| name == "PATH");
    let mut folders: Vec<_> = chosen
        .map(|(_, path)| env::split_paths(path).collect())
        .unwrap_or_default();
    folders.extend(order.programs.iter().cloned());
    folders.retain(|folder| folder.is_absolute());
    let program = match cfg!(windows) {
        true => folders
            .iter()
            .map(|folder| folder.join("npx.cmd"))
            .find(|path| path.is_file()),
        false => find_program("npx", &folders),
    };
    let program = program.filter(|_| find_program("node", &folders).is_some());
    let program = program.ok_or(
        "serve Node, che non è installato: scegli «Scarica Node…» tra le versioni. Senza Node e \
         senza rete puoi creare Angular scegliendo «Minimo, senza rete», o gli altri linguaggi",
    )?;
    let path = env::join_paths(&folders).map_err(|error| error.to_string())?;
    let process = Process {
        program: program.display().to_string(),
        arguments: arguments.to_vec(),
        directory: work.to_owned(),
        environment: [
            ("PATH", &*path.to_string_lossy()),
            ("NG_CLI_ANALYTICS", "false"),
            ("npm_config_update_notifier", "false"),
            ("NO_COLOR", "1"),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .into(),
        ..Process::default()
    };
    match control.run(&process, NPX_LIMIT)? {
        (true, _) => Ok(()),
        (false, log) => Err(failure(&log)),
    }
}

/// Le righe che spiegano perché il generatore non è riuscito.
fn failure(log: &str) -> String {
    let useful = |line: &&str| {
        !line.starts_with("npm notice")
            && !line.contains("A complete log of this run")
            && !line.starts_with("npm warn")
    };
    let mut last: Vec<_> = lines(log).filter(useful).rev().take(5).collect();
    last.reverse();
    match last.is_empty() {
        true => "il generatore non è riuscito, senza dire perché".into(),
        false => last.join(" "),
    }
}

/// Il file da mostrare per primo.
fn main_file(recipe: &Recipe, ready: &Path) -> Option<PathBuf> {
    const NODE: [&str; 9] = [
        "src/app/app.ts",
        "src/App.tsx",
        "src/App.jsx",
        "src/App.vue",
        "src/App.svelte",
        "src/main.ts",
        "src/main.js",
        "README.md",
        "package.json",
    ];
    let found = match recipe {
        Recipe::Bundled(template) => Some(ready.join(template.main)),
        Recipe::Java(project) => project.main().map(|main| ready.join(main)),
        Recipe::Spring { .. } => debuggable::spring_main(ready).map(|(path, _)| path),
        Recipe::Npx(_) => (NODE.iter().map(|name| ready.join(name))).find(|path| path.is_file()),
        Recipe::User(_) => Some(ready.join("README.md")),
    };
    found.filter(|path| path.is_file())
}

/// Scrive `.devme`. Un modello dell'utente può averne già uno, con le sue configurazioni.
fn describe(order: &Order, ready: &Path) -> Result<(), String> {
    let mut file = ProjectFile::load(ready)?;
    file.name = order.name.clone();
    file.detect(ready);
    file.java = order.java.clone().or(file.java);
    file.node = order.node.clone().or(file.node);
    if let Recipe::Spring { parameters, .. } = &order.recipe {
        let value = |wanted: &str| {
            let found = parameters.iter().find(|(name, _)| *name == wanted);
            found.map_or("", |(_, value)| value.as_str())
        };
        let gradle = value("type").starts_with("gradle");
        let installed = order.sdks.installed(Kind::Java);
        let installed: Vec<_> = (installed.iter())
            .filter_map(|jdk| major(&jdk.version))
            .collect();
        let has_other = find_program("java", &order.programs).is_some();
        file.java = java(value(initializr::JAVA), &installed, gradle, has_other);
    }
    file.save(ready)
}

/// Il JDK con cui aprire un progetto che compila per `wanted`. Se non ce n'è uno adatto si chiede
/// proprio quello, e al primo avvio Fucina propone di scaricarlo.
fn java(wanted: &str, installed: &[u64], gradle: bool, has_other: bool) -> Option<String> {
    let version = major(wanted)?;
    if installed.is_empty() && has_other {
        // Installato chissà dove: si usa e basta.
        return None;
    }
    // Gradle vuole quella esatta, a Maven ne basta una più recente.
    let newer = installed.iter().filter(|found| **found >= version).min();
    let newer = newer.filter(|found| !gradle || **found == version);
    Some(newer.unwrap_or(&version).to_string())
}

fn init_git(control: &Control, folder: &Path) -> Result<(), String> {
    let init = Process {
        program: "git".into(),
        arguments: vec!["init".into(), "--quiet".into()],
        directory: folder.to_owned(),
        ..Process::default()
    };
    match control.run(&init, GIT_LIMIT) {
        Ok((true, _)) => Ok(()),
        Ok((false, log)) => Err(format!("Repository git non creato: {}", log.trim())),
        Err(error) => Err(format!("Repository git non creato: {error}")),
    }
}

/// La riga di comando da mostrare prima di eseguirla.
pub fn command_line(arguments: &[String]) -> String {
    format!("npx {}", arguments.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_never_ask_and_names_are_plain() {
        let options = Angular {
            style: "scss".into(),
            routing: true,
            ssr: false,
            tests: false,
        };
        let line = command_line(&angular("Mio Progetto; rm -rf", &options));
        assert!(
            line.starts_with("npx --yes @angular/cli@latest new mio-progetto-rm-rf --defaults")
        );
        for wanted in [
            "--style=scss",
            "--ssr=false",
            "--skip-tests=true",
            "--interactive=false",
        ] {
            assert!(line.contains(wanted), "{line}");
        }
        let react = Vite {
            framework: "react",
            typescript: true,
            eslint: true,
        };
        assert_eq!(
            command_line(&vite("a", &react)),
            "npx --yes create-vite@latest a --template react-ts --no-interactive --eslint"
        );
    }

    #[test]
    fn the_jdk_is_one_that_can_compile_the_project() {
        let chosen = |wanted, installed: &[u64], gradle| java(wanted, installed, gradle, false);
        assert_eq!(chosen("21", &[25, 21, 17], true).as_deref(), Some("21"));
        assert_eq!(chosen("17", &[25, 21], false).as_deref(), Some("21"));
        assert_eq!(chosen("17", &[25, 21], true).as_deref(), Some("17"));
        assert_eq!(chosen("27", &[25], false).as_deref(), Some("27"));
        assert_eq!(java("27", &[], false, true), None);
        assert_eq!(java("27", &[], false, false).as_deref(), Some("27"));
    }

    #[test]
    fn failures_say_what_went_wrong() {
        let log = "npm warn EBADENGINE x\nThe Angular CLI requires Node 22.\n\n\
                   npm notice nuova versione\nnpm error A complete log of this run can be found in: x";
        assert_eq!(failure(log), "The Angular CLI requires Node 22.");
        assert!(failure("").contains("senza dire perché"));
    }

    #[test]
    fn a_missing_node_is_explained() {
        let folder = tempfile::tempdir().unwrap();
        let mut sdks = Sdks::system();
        sdks.nvm = folder.path().join("nvm");
        let order = Order {
            recipe: Recipe::Npx(vec!["--yes".into(), "x".into()]),
            name: "a".into(),
            root: folder.path().join("a"),
            git: false,
            java: None,
            node: None,
            sdks,
            programs: Vec::new(),
        };
        // Con Node nel `PATH` di chi esegue i test, `environment` non aggiunge nulla.
        let error = make(&Control::detached(), &order).unwrap_err();
        assert!(error.contains("Scarica Node"), "{error}");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    }
}
