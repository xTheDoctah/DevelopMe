//! Trova il debug adapter di una configurazione: debugpy per Python, js-debug per Node e per il
//! browser, gdb o lldb-dap per i programmi nativi, quello interno per Java.

use std::{
    env,
    ffi::OsString,
    fs,
    net::{TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use developme_plugin_api::Process;
use serde_json::{Map, Value, json};

use crate::{
    attach,
    browser::{self, Profile},
    clone_project::find_program,
    debug_terminal::{Console, VARIABLES},
    detect::{self, Interpreter, PythonProject},
    dev_server::Address,
    java_launch, js_debug,
    process::{self, Limited},
    run::{self, DebugConfiguration, RunConfiguration},
    sdk::{self, Sdks},
};

/// Dalla 14 gdb parla DAP.
const FIRST_GDB: u64 = 14;
/// Da qui js-debug funziona, e Node ha `--import`.
const FIRST_NODE: [u64; 2] = [20, 6];
/// Quanto può metterci un programma a dire la versione o dove si trova.
const PATIENCE: Duration = Duration::from_secs(20);
/// Quanto può metterci a rispondere un computer in rete.
const NETWORK_PATIENCE: Duration = Duration::from_secs(5);
/// Dice se `python -m` può avviare il modulo: un pacchetto deve contenere `__main__`.
const FIND_MODULE: &str = "\
import importlib.util as u, sys
def find(name):
    try: return u.find_spec(name)
    except (ImportError, AttributeError, ValueError): return None
name = sys.argv[1]
found = find(name)
if found and found.submodule_search_locations is not None:
    found = 'package' if find(name + '.__main__') is None else found
print('\\n' + ('missing' if found is None else 'package' if found == 'package' else 'ok'))
";

/// Come si dialoga con l'adapter.
#[derive(Debug)]
pub enum Link {
    /// Un programma da avviare, su stdin e stdout.
    Program(Process),
    /// Un server da avviare, che scrive su quale porta ascolta.
    /// Il profilo del browser, se ne avvia uno, si cancella con lui.
    Server(Process, Option<Arc<Profile>>),
    /// Quello di [`crate::java_debug`], che gira dentro Fucina.
    Java,
    /// Un adapter già in ascolto, avviato dal programma sotto esame.
    Socket(TcpStream),
}

/// La richiesta che dà inizio alla sessione.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Start {
    /// L'adapter avvia il programma, che finisce con la sessione.
    Launch,
    /// Il programma c'è già, e continua dopo la sessione. Contiene il suo numero, se è su
    /// questo computer.
    Attach(Option<u32>),
}

#[derive(Debug)]
pub struct Found {
    /// Il nome per la richiesta `initialize`.
    pub adapter: &'static str,
    pub link: Link,
    pub start: Start,
    pub console: Console,
    /// Gli argomenti della richiesta `launch` o `attach`.
    pub launch: Value,
}

#[cfg(all(test, unix))]
impl Found {
    fn process(&self) -> &Process {
        match &self.link {
            Link::Program(process) | Link::Server(process, _) => process,
            Link::Java | Link::Socket(_) => panic!("non è un programma"),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Absent {
    /// La configurazione non ha una parte di debug.
    NotConfigured,
    /// Cosa manca e come rimediare, da mostrare all'utente.
    Failed(String),
}

impl From<String> for Absent {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

/// `folders` si aggiunge al `PATH`, che un'app avviata dal menu vede solo in parte.
/// Avvia alcuni programmi per interrogarli: va chiamata in background.
pub fn find(
    root: &Path,
    configuration: &RunConfiguration,
    sdks: &Sdks,
    folders: &[PathBuf],
) -> Result<Found, Absent> {
    let directory = root.join(&configuration.directory);
    let adapter = configuration
        .debug
        .as_ref()
        .map(|debug| debug.adapter.as_str());
    let (tools, programs) = programs(root, &directory, adapter, sdks, folders)?;
    find_in(root, configuration, tools, programs, &sdks.js_debug)
}

/// Come [`find`], ma per collegarsi al processo `pid`, con un debugger di tipo `adapter`.
pub fn find_process(
    root: &Path,
    adapter: &str,
    pid: u32,
    sdks: &Sdks,
    folders: &[PathBuf],
) -> Result<Found, String> {
    // Il Python giusto è quello del modulo in cui lavora il programma.
    let directory = attach::directory(pid).filter(|directory| directory.starts_with(root));
    let directory = directory.unwrap_or_else(|| root.to_owned());
    let (tools, mut programs) = programs(root, &directory, Some(adapter), sdks, folders)?;
    programs.retain(|folder| folder.is_absolute());
    let target = Target {
        root,
        directory,
        debug: &DebugConfiguration::default(),
        environment: tools,
        programs,
        js_debug: &sdks.js_debug,
    };
    let (adapter, link, key) = match adapter {
        run::PYTHON => ("debugpy", target.debugpy()?.1, "processId"),
        _ => match target.debugger()? {
            Debugger::Gdb(gdb) => ("gdb", target.gdb_link(&gdb, &[]), "pid"),
            Debugger::Lldb(lldb) => ("lldb-dap", target.lldb_link(&lldb), "pid"),
        },
    };
    let mut launch = json!({ key: pid });
    if adapter == "debugpy" {
        launch["subProcess"] = false.into();
    }
    Ok(Found {
        adapter,
        link,
        start: Start::Attach(Some(pid)),
        console: Console::Panel,
        launch,
    })
}

type Variables = Vec<(String, String)>;

/// Le variabili che scelgono le versioni, e dove cercare i programmi.
fn programs(
    root: &Path,
    directory: &Path,
    adapter: Option<&str>,
    sdks: &Sdks,
    folders: &[PathBuf],
) -> Result<(Variables, Vec<PathBuf>), String> {
    // Con un comando senza versioni proprie contano solo quelle scelte dal progetto.
    // Java e Node si cercano come farebbe Esegui, anche se non sono nel `PATH`.
    let command = match adapter {
        Some(run::JAVA) => "java",
        Some(adapter) if run::needs_js_debug(adapter) => "node",
        _ => "",
    };
    let tools = sdks.environment(root, directory, command);
    let tools = tools.map_err(|missing| {
        format!(
            "il progetto chiede {} {} ({}), che non è installato",
            missing.kind.title(),
            missing.version,
            missing.file
        )
    })?;
    let chosen = tools.iter().find(|(name, _)| name == "PATH");
    let chosen = chosen.map(|(_, path)| OsString::from(path));
    let path = chosen.or_else(|| env::var_os("PATH")).unwrap_or_default();
    let mut programs: Vec<_> = env::split_paths(&path).collect();
    programs.extend(folders.iter().cloned());
    Ok((tools, programs))
}

/// Come [`find`], ma cerca solo in `programs`.
fn find_in(
    root: &Path,
    configuration: &RunConfiguration,
    tools: Vec<(String, String)>,
    mut programs: Vec<PathBuf>,
    js_debug: &Path,
) -> Result<Found, Absent> {
    let debug = configuration.debug.as_ref().ok_or(Absent::NotConfigured)?;
    // Un percorso relativo dipenderebbe da dove è partito l'editor.
    programs.retain(|folder| folder.is_absolute());
    // Senza la barra finale che `join` aggiunge per una cartella vuota.
    let directory: PathBuf = root.join(&configuration.directory).components().collect();
    if !directory.is_dir() {
        return Err(format!("la cartella {} non esiste", directory.display()).into());
    }
    if debug.program.is_empty() && debug.adapter != run::BROWSER {
        return Err("la configurazione di debug non indica il programma"
            .to_owned()
            .into());
    }
    if debug.adapter != run::PYTHON && (debug.module || debug.attach.is_some()) {
        let what = "solo il debug di Python può avviare un modulo o collegarsi a un indirizzo";
        return Err(what.to_owned().into());
    }
    if debug.terminal && !run::has_terminal(&debug.adapter) {
        let what = "questo tipo di debug non può usare il terminale: togli la scelta";
        return Err(what.to_owned().into());
    }

    // Le stesse variabili di Esegui, e un `PATH` completo.
    let mut environment = vec![("PYTHONUNBUFFERED".to_owned(), "1".to_owned())];
    let has_path = tools.iter().any(|(name, _)| name == "PATH");
    environment.extend(tools);
    if !has_path && let Ok(path) = env::join_paths(&programs) {
        environment.push(("PATH".into(), path.to_string_lossy().into_owned()));
    }
    environment.extend(configuration.environment.clone());
    let target = Target {
        root,
        directory,
        debug,
        environment,
        programs,
        js_debug,
    };
    match debug.adapter.as_str() {
        run::PYTHON if debug.attach.is_some() => target.listening(),
        run::PYTHON => target.python(),
        run::NATIVE => target.native(),
        run::NODE => target.node(),
        run::BROWSER => target.browser(),
        run::JAVA => target.java(),
        other => Err(format!(
            "tipo di debug sconosciuto: «{other}», usa {}, {}, {}, {} o {}",
            run::PYTHON,
            run::NODE,
            run::BROWSER,
            run::NATIVE,
            run::JAVA
        )),
    }
    .map_err(Absent::Failed)
}

enum Debugger {
    Gdb(PathBuf),
    Lldb(PathBuf),
}

struct Target<'a> {
    root: &'a Path,
    directory: PathBuf,
    debug: &'a DebugConfiguration,
    /// Le variabili da aggiungere a quelle dell'editor per il programma sotto esame.
    environment: Vec<(String, String)>,
    /// Dove cercare i programmi.
    programs: Vec<PathBuf>,
    /// La cartella di js-debug.
    js_debug: &'a Path,
}

impl Target<'_> {
    fn process(&self, program: &Path, arguments: &[&str], directory: &Path) -> Process {
        Process {
            program: program.display().to_string(),
            arguments: arguments.iter().map(|&argument| argument.into()).collect(),
            directory: directory.to_owned(),
            ..Process::default()
        }
    }

    /// Ciò che scrive un programma breve.
    fn ask(&self, program: &Path, arguments: &[&str], directory: &Path) -> Result<String, String> {
        let mut process = self.process(program, arguments, directory);
        if let Ok(path) = env::join_paths(&self.programs) {
            let path = path.to_string_lossy().into_owned();
            process.environment.push(("PATH".into(), path));
        }
        self.answer(&process)
    }

    fn answer(&self, process: &Process) -> Result<String, String> {
        let explain = |reason: &str| format!("{}: {reason}", process.program);
        match process::run_for(process, PATIENCE) {
            Ok(Limited::Finished {
                success: true,
                stdout,
                ..
            }) => Ok(String::from_utf8_lossy(&stdout).into_owned()),
            Ok(Limited::Finished { stderr, .. }) => Err(explain(match stderr.trim() {
                "" => "è terminato con un errore",
                reason => reason,
            })),
            Ok(Limited::TimedOut) => Err(explain("non risponde")),
            Err(error) => Err(explain(&error.to_string())),
        }
    }

    /// Il percorso completo del programma da esaminare.
    fn program(&self) -> Option<PathBuf> {
        let path = self.directory.join(&self.debug.program);
        // Su Windows si può omettere l'estensione, come nella shell.
        let mut complete = path.clone().into_os_string();
        complete.push(env::consts::EXE_SUFFIX);
        [path, complete.into()]
            .into_iter()
            .find(|path| path.is_file())
    }

    // --- Python ---

    fn python(&self) -> Result<Found, String> {
        let name = &self.debug.program;
        let program =
            match self.debug.module {
                true => json!(module_name(name)?),
                false => json!(self.program().ok_or_else(|| {
                    format!("{name} non esiste in {}", self.directory.display())
                })?),
            };
        let (python, link) = self.debugpy()?;
        if self.debug.module {
            self.check_module(&python, name)?;
        }
        let environment: Map<_, _> = (self.environment.iter().cloned())
            .map(|(name, value)| (name, value.into()))
            .collect();
        let (console, place) = match self.debug.terminal {
            true => (Console::Requested, "integratedTerminal"),
            false => (Console::Panel, "internalConsole"),
        };
        let what = if self.debug.module {
            "module"
        } else {
            "program"
        };
        Ok(Found {
            adapter: "debugpy",
            link,
            start: Start::Launch,
            console,
            launch: json!({
                what: program,
                "args": self.debug.arguments,
                "cwd": self.directory,
                "env": environment,
                "python": [python],
                "console": place,
                "subProcess": true,
            }),
        })
    }

    /// Il Python del progetto, e l'adapter che contiene.
    fn debugpy(&self) -> Result<(PathBuf, Link), String> {
        let project = detect::python_project(self.root, &self.directory);
        let python = self.interpreter(&project)?;
        // `-m` cerca i moduli anche nella cartella di lavoro: in quella del progetto un file
        // come `json.py` prenderebbe il posto di quello che serve a debugpy.
        let home = python.parent().unwrap_or(&self.directory);
        let script = "import importlib.util as u; print(u.find_spec('debugpy') is not None)";
        let answer = self.ask(&python, &["-c", script], home)?;
        if answer.trim() != "True" {
            return Err(format!(
                "{} non ha debugpy, che serve per il debug: in {} aggiungi {}",
                python.display(),
                project.folder.display(),
                project.install_debugpy
            ));
        }
        let process = self.process(&python, &["-m", "debugpy.adapter"], home);
        Ok((python, Link::Program(process)))
    }

    /// Spiega perché `python -m` non potrebbe avviare il modulo.
    fn check_module(&self, python: &Path, name: &str) -> Result<(), String> {
        let mut process = self.process(python, &["-c", FIND_MODULE, name], &self.directory);
        // `PYTHONPATH` può essere tra le variabili della configurazione.
        process.environment = self.environment.clone();
        let answer = self.answer(&process)?;
        match answer.lines().map(str::trim).rfind(|line| !line.is_empty()) {
            Some("ok") => Ok(()),
            Some("package") => Err(format!(
                "«{name}» è un pacchetto senza `__main__`, che `python -m` non può avviare: \
                 indica un modulo al suo interno, come {name}.cli"
            )),
            _ => Err(format!(
                "il modulo «{name}» non c'è: installalo nell'ambiente di {}, oppure, se è del \
                 progetto, controlla la cartella della configurazione, ora {}",
                python.display(),
                self.directory.display()
            )),
        }
    }

    /// Un programma che ha già debugpy in ascolto, anche su un altro computer.
    fn listening(&self) -> Result<Found, String> {
        let (host, port) = run::parse_address(&self.debug.program)?;
        let address = &self.debug.program;
        let mut problem = "indirizzo sconosciuto".to_owned();
        let mut stream = None;
        let addresses = (host.as_str(), port).to_socket_addrs();
        for found in addresses.map_err(|error| format!("{address}: {error}"))? {
            match TcpStream::connect_timeout(&found, NETWORK_PATIENCE) {
                Ok(connected) => {
                    stream = Some(connected);
                    break;
                }
                Err(error) => problem = error.to_string(),
            }
        }
        let stream = stream.ok_or_else(|| {
            format!(
                "nessuno risponde a {address} ({problem}): avvia prima il programma con \
                 `python -m debugpy --listen {port} main.py`"
            )
        })?;
        let mut launch = json!({
            "connect": { "host": host, "port": port },
            "subProcess": false,
        });
        let attach = self.debug.attach.clone().unwrap_or_default();
        if !attach.remote.is_empty() {
            // Senza la barra finale di una cartella vuota.
            let local: PathBuf = self.directory.join(&attach.local).components().collect();
            if !local.is_dir() {
                return Err(format!("la cartella {} non esiste", local.display()));
            }
            launch["pathMappings"] = json!([{ "localRoot": local, "remoteRoot": attach.remote }]);
        }
        Ok(Found {
            adapter: "debugpy",
            link: Link::Socket(stream),
            start: Start::Attach(None),
            console: Console::Panel,
            launch,
        })
    }

    fn interpreter(&self, project: &PythonProject) -> Result<PathBuf, String> {
        let folder = project.folder.display();
        let missing = |create: &str| {
            format!("l'ambiente Python del progetto non è pronto: in {folder} esegui `{create}`")
        };
        match &project.interpreter {
            Interpreter::Local(python) => Ok(python.clone()),
            Interpreter::System(name) => find_program(name, &self.programs).ok_or_else(|| {
                "Python non è installato: installalo dal sistema o da python.org".to_owned()
            }),
            Interpreter::Missing(create) => Err(missing(create)),
            Interpreter::Managed {
                tool,
                arguments,
                is_folder,
                create,
            } => {
                let program = find_program(tool, &self.programs).ok_or_else(|| {
                    format!("il progetto usa {tool}, che non è installato o non è nel PATH")
                })?;
                let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
                let answer = self
                    .ask(&program, &arguments, &project.folder)
                    .map_err(|error| format!("{} ({error})", missing(create)))?;
                let last = answer.lines().map(str::trim).rfind(|line| !line.is_empty());
                let found = last.map(PathBuf::from).unwrap_or_default();
                let python = match is_folder {
                    true => detect::python_in(&found),
                    false => found,
                };
                match python.is_absolute() && python.is_file() {
                    true => Ok(python),
                    false => Err(missing(create)),
                }
            }
        }
    }

    // --- Node ---

    /// Node, la sua versione e il server di js-debug, da avviare con lui.
    fn js_debug(&self) -> Result<(PathBuf, String, Process), String> {
        let node = find_program("node", &self.programs)
            .ok_or("Node non è installato: scaricalo da Esegui, Versione di Node")?;
        let server = js_debug::server(self.js_debug)
            .ok_or("manca js-debug, che serve per il debug: avvia di nuovo Debug per scaricarlo")?;
        let version = self.ask(&node, &["--version"], &self.directory)?;
        let version = version.trim();
        if sdk::numbers(version) < FIRST_NODE.to_vec() {
            return Err(format!(
                "js-debug funziona da Node {} in poi, e il progetto usa {version}",
                FIRST_NODE[0]
            ));
        }
        // Il server resta fuori dal progetto, che potrebbe cambiarne il comportamento.
        let home = server.parent().unwrap_or(&self.directory);
        let arguments = [
            "-e",
            js_debug::START,
            &server.display().to_string(),
            "0",
            "127.0.0.1",
        ];
        let process = self.process(&node, &arguments, home);
        Ok((node, version.to_owned(), process))
    }

    /// Una pagina nel browser installato, con un profilo temporaneo.
    fn browser(&self) -> Result<Found, String> {
        let address = Address::parse(&self.debug.program)?;
        let web_root = self.directory.join(&self.debug.web_root);
        let web_root: PathBuf = web_root.components().collect();
        if !web_root.is_dir() {
            return Err(format!("la cartella web {} non esiste", web_root.display()));
        }
        let (_, _, server) = self.js_debug()?;
        let own = self
            .environment
            .iter()
            .rfind(|(name, _)| name == browser::VARIABLE);
        let inherited = env::var(browser::VARIABLE).ok();
        let chosen = own
            .map(|(_, value)| value.as_str())
            .or(inherited.as_deref());
        let browser = browser::find(chosen, &self.programs)?;
        let profile = Profile::new().map_err(|error| format!("profilo del browser: {error}"))?;
        let adapter = browser.adapter();
        let launch = json!({
            "type": adapter,
            "request": "launch",
            "name": address.url,
            "url": address.url,
            "webRoot": web_root,
            "runtimeExecutable": browser.program,
            "runtimeArgs": self.debug.arguments,
            "userDataDir": profile.path(),
            // Con «entra nella funzione» interessa il codice del progetto.
            "skipFiles": ["**/node_modules/**"],
            "__workspaceFolder": self.root,
        });
        Ok(Found {
            adapter,
            link: Link::Server(server, Some(Arc::new(profile))),
            start: Start::Launch,
            console: Console::Panel,
            launch,
        })
    }

    fn node(&self) -> Result<Found, String> {
        let program = self.program().ok_or_else(|| {
            let program = &self.debug.program;
            format!(
                "{program} non esiste in {}: se è il risultato di una compilazione, compila prima \
                 il progetto",
                self.directory.display()
            )
        })?;
        let (node, version, server) = self.js_debug()?;
        let numbers = sdk::numbers(&version);
        let extension = program.extension().unwrap_or_default().to_string_lossy();
        let runtime: &[&str] = match extension.as_ref() {
            "ts" | "mts" | "cts" | "tsx" => {
                // Le stesse regole di "File corrente".
                let mut above =
                    (self.directory.ancestors()).take_while(|folder| folder.starts_with(self.root));
                if above.any(|folder| folder.join("node_modules/tsx/package.json").is_file()) {
                    &["--import", "tsx"]
                } else if extension != "tsx" && strips_types(&numbers) {
                    &[]
                } else {
                    return Err(format!(
                        "Node {version} non esegue {}: serve Node 22.18 o successivo, oppure tsx \
                         tra le dipendenze del progetto. Se il progetto si compila, indica il file \
                         .js prodotto",
                        self.debug.program
                    ));
                }
            }
            _ => &[],
        };
        let environment: Map<_, _> = (self.environment.iter().cloned())
            .map(|(name, value)| (name, value.into()))
            .collect();
        let (console, place) = match self.debug.terminal {
            true => (Console::Requested, "integratedTerminal"),
            false => (Console::Panel, "internalConsole"),
        };
        Ok(Found {
            adapter: "pwa-node",
            link: Link::Server(server, None),
            start: Start::Launch,
            console,
            launch: json!({
                "type": "pwa-node",
                "request": "launch",
                "name": self.debug.program,
                "program": program,
                "args": self.debug.arguments,
                "cwd": self.directory,
                "env": environment,
                "runtimeExecutable": node,
                "runtimeArgs": runtime,
                "console": place,
                // Ciò che il programma scrive davvero, e non solo i messaggi di `console`.
                "outputCapture": "std",
                "skipFiles": ["<node_internals>/**"],
                // Senza, js-debug non cerca le source map prima dell'avvio e perde i
                // breakpoint nelle prime righe del codice compilato.
                "__workspaceFolder": self.root,
            }),
        })
    }

    // --- Java ---

    fn java(&self) -> Result<Found, String> {
        let launch = java_launch::find(&java_launch::Wanted {
            root: self.root,
            directory: &self.directory,
            program: &self.debug.program,
            arguments: &self.debug.arguments,
            classpath: &self.debug.classpath,
            environment: &self.environment,
            programs: &self.programs,
        })?;
        Ok(Found {
            adapter: "java",
            link: Link::Java,
            start: Start::Launch,
            console: Console::Panel,
            launch: serde_json::to_value(launch).map_err(|error| error.to_string())?,
        })
    }

    // --- Programmi nativi ---

    fn native(&self) -> Result<Found, String> {
        let program = self.program().ok_or_else(|| {
            let program = self.directory.join(&self.debug.program);
            format!(
                "{} non esiste: compila prima il progetto",
                program.display()
            )
        })?;
        match self.debugger()? {
            Debugger::Gdb(gdb) => self.with_gdb(&gdb, &program),
            Debugger::Lldb(lldb) => Ok(self.with_lldb(&lldb, &program)),
        }
    }

    fn debugger(&self) -> Result<Debugger, String> {
        // gdb è di casa solo su Linux: altrove di solito manca o non può avviare programmi.
        let mut rejected = None;
        for gdb in [cfg!(target_os = "linux"), !cfg!(target_os = "linux")] {
            if gdb {
                match self.gdb() {
                    Some(Ok(gdb)) => return Ok(Debugger::Gdb(gdb)),
                    Some(Err(reason)) => rejected = Some(reason),
                    None => {}
                }
            } else if let Some(lldb) = self.lldb() {
                return Ok(Debugger::Lldb(lldb));
            }
        }
        let reason = rejected.unwrap_or_else(|| "manca un debugger".into());
        let install = if cfg!(target_os = "macos") {
            "installa lldb-dap con gli strumenti di Xcode: `xcode-select --install`"
        } else if cfg!(windows) {
            "installa lldb-dap, incluso in LLVM: `winget install LLVM.LLVM`"
        } else {
            "installa gdb 14 o successivo (pacchetto `gdb`) oppure lldb-dap 18 o successivo \
             (pacchetto `lldb`), per esempio con `sudo dnf install gdb` o `sudo apt install gdb`"
        };
        Err(format!("{reason}: {install}"))
    }

    /// `None` se non c'è, un errore se non sa fare da adapter.
    fn gdb(&self) -> Option<Result<PathBuf, String>> {
        let gdb = find_program("gdb", &self.programs)?;
        // DAP è scritto in Python, che in gdb è facoltativo.
        let arguments = [
            "-nx",
            "-batch",
            "-ex",
            "show version",
            "-ex",
            "python print('con python')",
        ];
        let answer = match self.ask(&gdb, &arguments, &self.directory) {
            Ok(answer) => answer,
            // Senza Python finisce con un errore: la versione si chiede da sola.
            Err(error) => match self.ask(&gdb, &["--version"], &self.directory) {
                Ok(answer) => answer,
                Err(_) => return Some(Err(error)),
            },
        };
        // Per esempio `GNU gdb (Fedora Linux) 18.1-1.fc45`.
        let first = answer.lines().next().unwrap_or_default();
        let version = first.split_whitespace().last().unwrap_or_default();
        Some(match sdk::major(version) {
            Some(major) if major < FIRST_GDB => Err(format!("gdb {version} è troppo vecchio")),
            None => Err(format!("{} non dice la sua versione", gdb.display())),
            _ if !answer.lines().any(|line| line.trim() == "con python") => {
                Err(format!("gdb {version} è compilato senza Python"))
            }
            _ => Ok(gdb),
        })
    }

    /// `more` si aggiunge agli argomenti.
    fn gdb_link(&self, gdb: &Path, more: &[&str]) -> Link {
        let arguments = [&["-nx", "-q", "--interpreter=dap"], more].concat();
        Link::Program(self.process(gdb, &arguments, &self.directory))
    }

    fn with_gdb(&self, gdb: &Path, program: &Path) -> Result<Found, String> {
        // `env` sostituisce tutte le variabili, non le aggiunge.
        let mut environment = Map::new();
        let inherited = env::vars_os().filter_map(|(name, value)| {
            Some((name.into_string().ok()?, value.into_string().ok()?))
        });
        // Quelle del terminale, che gdb non può ricevere da chi lo apre.
        let of_terminal = VARIABLES.iter().filter(|_| self.debug.terminal);
        let of_terminal = of_terminal.map(|&(name, value)| (name.to_owned(), value.to_owned()));
        let own = self.environment.iter().cloned();
        for (name, value) in inherited.chain(of_terminal).chain(own) {
            if cfg!(windows) {
                // `Path` e `PATH` sono la stessa variabile.
                environment.retain(|known, _| !known.eq_ignore_ascii_case(&name));
            }
            environment.insert(name, value.into());
        }
        // gdb non chiede un terminale all'editor: gli si indica quale usare.
        let (console, more) = match self.debug.terminal {
            true => Console::open_tty().map_err(|error| format!("terminale: {error}"))?,
            false => (Console::Panel, String::new()),
        };
        let more = ["-iex", &more];
        Ok(Found {
            adapter: "gdb",
            link: self.gdb_link(gdb, if self.debug.terminal { &more } else { &[] }),
            start: Start::Launch,
            console,
            launch: json!({
                "program": program,
                "args": self.debug.arguments,
                "cwd": self.directory,
                "env": environment,
            }),
        })
    }

    fn lldb(&self) -> Option<PathBuf> {
        let mut folders = self.programs.clone();
        if cfg!(target_os = "macos") {
            // Nel `PATH` di macOS non c'è: lo troverebbe `xcrun`, che però, senza gli
            // strumenti di Xcode, apre una finestra.
            folders.extend(
                [
                    "/Applications/Xcode.app/Contents/Developer/usr/bin",
                    "/Library/Developer/CommandLineTools/usr/bin",
                    "/opt/homebrew/opt/llvm/bin",
                    "/usr/local/opt/llvm/bin",
                ]
                .map(PathBuf::from),
            );
        } else if cfg!(windows)
            && let Some(programs) = env::var_os("ProgramFiles")
        {
            folders.push(PathBuf::from(programs).join("LLVM/bin"));
        }
        newest_lldb(&folders)
    }

    fn lldb_link(&self, lldb: &Path) -> Link {
        Link::Program(self.process(lldb, &[], &self.directory))
    }

    fn with_lldb(&self, lldb: &Path, program: &Path) -> Found {
        // Fino alla 19 capisce solo un elenco, che va bene anche alle successive.
        let environment: Vec<_> = (self.environment.iter())
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let mut launch = json!({
            "program": program,
            "args": self.debug.arguments,
            "cwd": self.directory,
            "env": environment,
        });
        let mut console = Console::Panel;
        if self.debug.terminal {
            // Le versioni nuove preferiscono `console`, ma lo capiscono ancora.
            launch["runInTerminal"] = true.into();
            console = Console::Requested;
        }
        Found {
            adapter: "lldb-dap",
            link: self.lldb_link(lldb),
            start: Start::Launch,
            console,
            launch,
        }
    }
}

/// Node esegue TypeScript da solo dalla 22.18 e, nella generazione dopo, dalla 23.6.
fn strips_types(version: &[u64]) -> bool {
    match version {
        [22, minor, ..] => *minor >= 18,
        [23, minor, ..] => *minor >= 6,
        [major, ..] => *major >= 24,
        [] => false,
    }
}

/// Il nome di un modulo, senza `-m` né argomenti.
fn module_name(name: &str) -> Result<&str, String> {
    let valid = name.split('.').all(|part| {
        !part.is_empty()
            && !part.starts_with('-')
            && part
                .chars()
                .all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '-')
    });
    valid.then_some(name).ok_or_else(|| {
        format!(
            "«{name}» non è il nome di un modulo: scrivi solo quello, come pytest o \
             pacchetto.modulo, e il resto tra gli argomenti"
        )
    })
}

/// Debian e Ubuntu mettono la versione nel nome, come `lldb-dap-18`.
fn newest_lldb(folders: &[PathBuf]) -> Option<PathBuf> {
    find_program("lldb-dap", folders).or_else(|| {
        let entries = folders
            .iter()
            .filter_map(|folder| fs::read_dir(folder).ok());
        let versions = entries.flatten().filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            let version: u64 = name.strip_prefix("lldb-dap-")?.parse().ok()?;
            Some((version, entry.path()))
        });
        let newest = versions.max_by_key(|(version, _)| *version);
        newest.map(|(_, path)| path)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn configuration(adapter: &str, program: &str) -> RunConfiguration {
        RunConfiguration {
            environment: [("NOME".to_owned(), "mondo".to_owned())].into(),
            debug: Some(DebugConfiguration {
                adapter: adapter.into(),
                program: program.into(),
                arguments: vec!["due parole".into(), "$x".into()],
                ..DebugConfiguration::default()
            }),
            ..RunConfiguration::default()
        }
    }

    fn failure(root: &Path, configuration: &RunConfiguration, programs: &Path) -> String {
        match find_in(
            root,
            configuration,
            Vec::new(),
            vec![programs.to_owned()],
            &root.join("js"),
        ) {
            Err(Absent::Failed(error)) => error,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn incomplete_configurations_are_explained() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let empty = RunConfiguration::default();
        let absent = find(root, &empty, &Sdks::system(), &[]).unwrap_err();
        assert_eq!(absent, Absent::NotConfigured);

        let error = |configuration| failure(root, &configuration, root);
        assert!(error(configuration("cobol", "x")).contains("«cobol»"));
        assert!(error(configuration(run::PYTHON, "")).contains("non indica il programma"));
        assert!(error(configuration(run::PYTHON, "main.py")).contains("main.py non esiste"));
        assert!(error(configuration(run::NATIVE, "app")).contains("compila prima"));
        let mut elsewhere = configuration(run::PYTHON, "main.py");
        elsewhere.directory = "manca".into();
        assert!(error(elsewhere).contains("manca non esiste"));

        write(root.join("main.py"), "");
        assert!(error(configuration(run::PYTHON, "main.py")).contains("python.org"));
        write(root.join("uv.lock"), "");
        assert!(error(configuration(run::PYTHON, "main.py")).contains("`uv sync`"));
    }

    #[test]
    fn node_strips_types_from_a_certain_version() {
        for (version, expected) in [
            ("v20.19.0", false),
            ("v22.17.9", false),
            ("v22.18.0", true),
            ("v23.5.0", false),
            ("v23.6.0", true),
            ("v24.0.0", true),
        ] {
            assert_eq!(strips_types(&sdk::numbers(version)), expected, "{version}");
        }
    }

    #[test]
    fn a_missing_version_of_java_is_not_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        write(root.join("Main.java"), "class Main {}");
        write(root.join(".java-version"), "99");
        let sdks = Sdks {
            nvm: root.join("nvm"),
            jdks: Vec::new(),
            js_debug: root.join("js"),
            ..Sdks::system()
        };
        let error = find(root, &configuration(run::JAVA, "Main.java"), &sdks, &[]);
        let Err(Absent::Failed(error)) = error else {
            panic!("{error:?}");
        };
        assert!(error.contains("Java 99 (.java-version)"), "{error}");
    }

    #[test]
    fn lldb_can_have_a_version_in_its_name() {
        let folder = tempfile::tempdir().unwrap();
        let folders = [folder.path().join("manca"), folder.path().to_owned()];
        assert_eq!(newest_lldb(&folders), None);
        for name in ["lldb-dap-9", "lldb-dap-18", "lldb-dap-x"] {
            write(folder.path().join(name), "");
        }
        let found = newest_lldb(&folders).unwrap();
        assert_eq!(found, folder.path().join("lldb-dap-18"));
        let plain = format!("lldb-dap{}", env::consts::EXE_SUFFIX);
        write(folder.path().join(&plain), "");
        assert_eq!(newest_lldb(&folders).unwrap(), folder.path().join(plain));
    }

    #[cfg(unix)]
    mod programs {
        use super::*;

        /// Un programma finto. Lo scrive un altro processo: se il file fosse aperto qui
        /// mentre un altro test avvia un programma, non si potrebbe eseguire.
        fn script(path: PathBuf, text: &str) {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut shell = std::process::Command::new("/bin/sh");
            shell.args([
                "-c",
                r#"printf '#!/bin/sh\n%s\n' "$2" > "$1" && chmod +x "$1""#,
            ]);
            let status = shell.arg("sh").arg(path).arg(text).status().unwrap();
            assert!(status.success());
        }

        /// Un Python che ha debugpy, o no.
        fn python(path: PathBuf, debugpy: bool) {
            script(path, if debugpy { "echo True" } else { "echo False" });
        }

        #[test]
        fn python_comes_from_the_project() {
            let folder = tempfile::tempdir().unwrap();
            let (root, programs) = (folder.path().join("a b"), folder.path().join("bin"));
            write(root.join("api/main.py"), "");
            write(root.join("api/requirements.txt"), "");
            let mut configuration = configuration(run::PYTHON, "main.py");
            configuration.directory = "api".into();
            let found = || {
                let programs = vec![programs.clone()];
                find_in(
                    &root,
                    &configuration,
                    Vec::new(),
                    programs,
                    &root.join("js"),
                )
            };

            python(programs.join("python3"), false);
            let error = failure(&root, &configuration, &programs);
            assert!(error.contains("`python3 -m venv .venv`"), "{error}");
            // Quello della radice vale anche per le sottocartelle, il più vicino vince.
            for venv in [root.join(".venv"), root.join("api/venv")] {
                let local = venv.join("bin/python");
                python(local.clone(), false);
                let error = failure(&root, &configuration, &programs);
                assert!(error.contains("-m pip install debugpy"), "{error}");
                python(local.clone(), true);
                let found = found().unwrap();
                assert_eq!(found.adapter, "debugpy");
                assert_eq!(Path::new(&found.process().program), local);
                assert_eq!(found.process().arguments, ["-m", "debugpy.adapter"]);
                assert_eq!(found.process().directory, venv.join("bin"));
                let launch = found.launch;
                assert_eq!(launch["program"], json!(root.join("api/main.py")));
                assert_eq!(launch["cwd"], json!(root.join("api")));
                assert_eq!(launch["args"], json!(["due parole", "$x"]));
                assert_eq!(launch["env"]["NOME"], "mondo");
                assert_eq!(launch["env"]["PATH"], json!(programs));
                assert_eq!(launch["python"], json!([local]));
                assert_eq!(launch["console"], "internalConsole");
            }
            script(root.join("api/venv/bin/python"), "echo rotto >&2; exit 1");
            assert!(failure(&root, &configuration, &programs).contains("rotto"));
        }

        #[test]
        fn environments_are_asked_to_their_tool() {
            let folder = tempfile::tempdir().unwrap();
            let (root, programs) = (folder.path().join("a"), folder.path().join("bin"));
            write(root.join("main.py"), "");
            let real = folder.path().join("altrove/bin/python");
            python(real.clone(), true);
            let configuration = configuration(run::PYTHON, "main.py");
            let cases = [
                ("poetry.lock", "poetry", "env info --executable", &real),
                ("pdm.lock", "pdm", "info --python", &real),
                ("Pipfile", "pipenv", "--py", &real),
                (
                    "hatch.toml",
                    "hatch",
                    "env find",
                    &folder.path().join("altrove"),
                ),
            ];
            for (marker, tool, arguments, answer) in cases {
                write(root.join(marker), "");
                let error = failure(&root, &configuration, &programs);
                assert!(error.contains(&format!("usa {tool}")), "{error}");
                script(programs.join(tool), "echo nessuno >&2; exit 1");
                let error = failure(&root, &configuration, &programs);
                assert!(error.contains("non è pronto"), "{error}");
                assert!(error.contains("nessuno"), "{error}");
                let answer = answer.display();
                script(
                    programs.join(tool),
                    &format!("[ \"$*\" = '{arguments}' ] && echo 'avviso\n{answer}'"),
                );
                let programs = vec![programs.clone()];
                let found = find_in(
                    &root,
                    &configuration,
                    Vec::new(),
                    programs,
                    &root.join("js"),
                );
                assert_eq!(Path::new(&found.unwrap().process().program), real);
                fs::remove_file(root.join(marker)).unwrap();
            }
        }

        #[test]
        fn node_needs_js_debug_and_can_run_typescript() {
            let folder = tempfile::tempdir().unwrap();
            let (root, programs) = (folder.path().join("a b"), folder.path().join("bin"));
            write(root.join("web/main.js"), "");
            write(root.join("web/main.ts"), "");
            let mut configuration = configuration(run::NODE, "main.js");
            configuration.directory = "web".into();
            let error = |configuration: &RunConfiguration| failure(&root, configuration, &programs);
            assert!(error(&configuration).contains("Node non è installato"));
            let node = |version: &str| script(programs.join("node"), &format!("echo {version}"));
            node("v18.20.1");
            assert!(error(&configuration).contains("manca js-debug"));
            let server = root.join("js/js-debug-1.151.0/src/dapDebugServer.js");
            write(server.clone(), "");
            assert!(error(&configuration).contains("il progetto usa v18.20.1"));

            node("v22.17.0");
            let find = |configuration: &RunConfiguration| {
                let programs = vec![programs.clone()];
                find_in(&root, configuration, Vec::new(), programs, &root.join("js")).unwrap()
            };
            let found = find(&configuration);
            assert!(matches!(found.link, Link::Server(_, None)));
            assert_eq!(Path::new(&found.process().program), programs.join("node"));
            let last = &found.process().arguments[2..];
            assert_eq!(last, [&server.display().to_string(), "0", "127.0.0.1"]);
            let launch = found.launch;
            assert_eq!(launch["program"], json!(root.join("web/main.js")));
            assert_eq!(launch["args"], json!(["due parole", "$x"]));
            assert_eq!(launch["env"]["NOME"], "mondo");
            assert_eq!(launch["runtimeArgs"], json!([]));
            assert_eq!(launch["__workspaceFolder"], json!(root));

            configuration.debug.as_mut().unwrap().program = "main.ts".into();
            assert!(error(&configuration).contains("serve Node 22.18"));
            node("v22.18.0");
            assert_eq!(find(&configuration).launch["runtimeArgs"], json!([]));
            write(root.join("node_modules/tsx/package.json"), "{}");
            let launch = find(&configuration).launch;
            assert_eq!(launch["runtimeArgs"], json!(["--import", "tsx"]));
        }

        fn gdb(programs: &Path, version: &str, python: bool) {
            let last = if python { "echo con python" } else { "exit 1" };
            let text =
                format!("echo 'GNU gdb (Prova 1.0) {version}'\n[ \"$1\" = --version ] || {last}");
            script(programs.join("gdb"), &text);
        }

        #[test]
        fn native_programs_use_what_is_installed() {
            let folder = tempfile::tempdir().unwrap();
            let (root, programs) = (folder.path().join("a"), folder.path().join("bin"));
            write(root.join("build/app"), "");
            let configuration = configuration(run::NATIVE, "build/app");
            let found = || {
                let programs = vec![programs.clone()];
                find_in(
                    &root,
                    &configuration,
                    Vec::new(),
                    programs,
                    &root.join("js"),
                )
                .unwrap()
            };
            // Su macOS lldb-dap può esserci davvero.
            if cfg!(target_os = "linux") {
                let error = || failure(&root, &configuration, &programs);
                assert!(error().contains("manca un debugger: installa gdb 14"));
                gdb(&programs, "13.2-1.fc39", true);
                assert!(error().contains("gdb 13.2-1.fc39 è troppo vecchio"));
                gdb(&programs, "15.0.50.20240403-git", false);
                assert!(error().contains("senza Python"), "{}", error());
                gdb(&programs, "15.0.50.20240403-git", true);
                let found = found();
                assert_eq!(found.adapter, "gdb");
                assert_eq!(
                    found.process().arguments,
                    ["-nx", "-q", "--interpreter=dap"]
                );
                assert_eq!(found.process().directory, root);
                let launch = found.launch;
                assert_eq!(launch["program"], json!(root.join("build/app")));
                assert_eq!(launch["args"], json!(["due parole", "$x"]));
                assert_eq!(launch["env"]["NOME"], "mondo");
                // gdb sostituisce l'ambiente: deve esserci anche quello dell'editor.
                for name in ["HOME", "USER"] {
                    assert_eq!(launch["env"][name].as_str(), env::var(name).ok().as_deref());
                }
                gdb(&programs, "13.2", true);
            }
            script(programs.join("lldb-dap"), "");
            let found = found();
            assert_eq!(found.adapter, "lldb-dap");
            assert_eq!(
                Path::new(&found.process().program),
                programs.join("lldb-dap")
            );
            let variables = found.launch["env"].as_array().unwrap();
            assert!(variables.contains(&json!("NOME=mondo")));
        }

        /// Avvia davvero, fino alla fine, e restituisce ciò che il programma ha scritto.
        fn output(found: &Found) -> String {
            use crate::dap::{Client, Incoming, Received};
            use std::{thread, time::Instant};
            let (mut client, incoming) = Client::open(&found.link).unwrap();
            let initialized = client.initialize(found.adapter);
            let mut launched = None;
            let mut text = String::new();
            let start = Instant::now();
            let mut ended = None;
            loop {
                assert!(start.elapsed() < Duration::from_secs(30), "{text}");
                // L'ultimo output di gdb può arrivare dopo la fine.
                if ended.is_some_and(|ended: Instant| ended.elapsed() > Duration::from_millis(500))
                {
                    return text;
                }
                if launched.is_none() && initialized.try_recv().is_ok_and(|answer| answer.is_ok()) {
                    launched = Some(client.request("launch", found.launch.clone()));
                }
                if let Some(Ok(Err(error))) = launched.as_ref().map(|answer| answer.try_recv()) {
                    panic!("{error}");
                }
                let message = match incoming.try_recv() {
                    Ok(Incoming::Message(message)) => message,
                    Ok(Incoming::Closed(_)) if ended.is_some() => return text,
                    Ok(Incoming::Closed(reason)) => panic!("chiuso: {reason}"),
                    Err(_) => {
                        thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                };
                match client.received(message) {
                    Some(Received::Event { name, body }) => match name.as_str() {
                        "initialized" => {
                            client.request("configurationDone", Value::Null);
                        }
                        "output" => text += body["output"].as_str().unwrap_or_default(),
                        "terminated" => ended = Some(Instant::now()),
                        _ => {}
                    },
                    // Un figlio non seguito deve finire lo stesso.
                    Some(Received::Request { seq, command, .. }) => {
                        client.respond(seq, &command, Err("non qui".into()));
                    }
                    None => {}
                }
            }
        }

        #[test]
        #[ignore = "serve gdb 14 o successivo, oppure lldb-dap, e un compilatore C"]
        fn a_real_native_adapter_launches() {
            let folder = tempfile::tempdir().unwrap();
            let root = folder.path().join("a b");
            let code = "#include <stdio.h>\n#include <stdlib.h>\n#include <unistd.h>\n\
                int main(int n, char **a) { char d[999]; \
                printf(\"%s|%s|%s|%s|%d\\n\", a[1], a[2], getenv(\"NOME\"), \
                getcwd(d, 999), getenv(\"HOME\") != 0); }\n";
            write(root.join("prova.c"), code);
            let mut compiler = std::process::Command::new("cc");
            compiler
                .current_dir(&root)
                .args(["-g", "-o", "prova", "prova.c"]);
            assert!(compiler.status().unwrap().success());
            let configuration = configuration(run::NATIVE, "prova");
            let found = find(&root, &configuration, &Sdks::system(), &[]).unwrap();
            let expected = format!("due parole|$x|mondo|{}|1", root.display());
            let output = output(&found);
            assert!(output.contains(&expected), "{output}");
        }

        /// `FUCINA_DEBUGPY` è la cartella di un ambiente virtuale con debugpy.
        #[test]
        #[ignore = "serve un ambiente virtuale con debugpy"]
        fn a_real_debugpy_launches() {
            let folder = tempfile::tempdir().unwrap();
            let root = folder.path().join("a b");
            let code = "import os, subprocess, sys\n\
                print(*sys.argv[1:], os.environ['NOME'], os.getcwd(), sys.prefix, sep='|')\n\
                subprocess.run([sys.executable, '-c', 'print(6 * 7)'], cwd='/')\n";
            write(root.join("main.py"), code);
            // Non deve confondere l'adapter.
            write(
                root.join("json.py"),
                "raise SystemExit('quello sbagliato')\n",
            );
            let environment = PathBuf::from(env::var_os("FUCINA_DEBUGPY").unwrap());
            std::os::unix::fs::symlink(&environment, root.join(".venv")).unwrap();
            let configuration = configuration(run::PYTHON, "main.py");
            let found = find(&root, &configuration, &Sdks::system(), &[]).unwrap();
            let output = output(&found);
            let expected = format!("due parole|$x|mondo|{}|", root.display());
            assert!(output.contains(&expected), "{output}");
            assert!(
                output.contains("/.venv\n") && output.contains("42"),
                "{output}"
            );
        }
    }
}
