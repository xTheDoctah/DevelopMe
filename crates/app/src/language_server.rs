//! Trova il server che analizza TypeScript e JavaScript: quello incluso in TypeScript dalla
//! versione 7, o `typescript-language-server` per le precedenti.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use developme_plugin_api::Process;
use serde_json::Value;

use crate::{
    clone_project::find_program,
    sdk::{self, Sdks},
};

const SERVER: &str = "typescript-language-server";
/// Dalla 7 `tsc` sa fare anche da server.
const FIRST_WITH_SERVER: u64 = 7;

pub struct Found {
    pub title: String,
    pub process: Process,
}

#[derive(Debug, PartialEq)]
pub enum Absent {
    /// Il progetto non usa TypeScript.
    NoTypeScript,
    /// Lo usa, ma manca il programma che lo analizza.
    NoServer,
    Failed(String),
}

/// Il nome del linguaggio per il server. `None` se non lo analizza.
pub fn language_id(path: &Path) -> Option<&'static str> {
    Some(match path.extension()?.to_str()? {
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        _ => return None,
    })
}

/// Dalla più vicina, fino a `root` compresa.
fn folders<'a>(from: &'a Path, root: &'a Path) -> impl Iterator<Item = &'a Path> {
    (from.ancestors()).take_while(move |folder| folder.starts_with(root))
}

/// La cartella in cui far lavorare il server per questo file.
pub fn base(path: &Path, root: &Path) -> PathBuf {
    let above = || folders(path, root).skip(1);
    let installed = |folder: &&Path| {
        let package = folder.join("node_modules/typescript/package.json");
        package.is_file()
    };
    let configured = |folder: &&Path| {
        let names = ["tsconfig.json", "jsconfig.json", "package.json"];
        names.iter().any(|name| folder.join(name).is_file())
    };
    let found = above().find(installed).or_else(|| above().find(configured));
    found.unwrap_or(root).to_owned()
}

/// La versione di un pacchetto di Node installato, se è TypeScript con il server.
fn has_server(package: &Path) -> bool {
    let text = fs::read_to_string(package.join("package.json")).unwrap_or_default();
    let json: Value = serde_json::from_str(&text).unwrap_or_default();
    let version = json["version"].as_str().and_then(sdk::major);
    version.is_some_and(|version| version >= FIRST_WITH_SERVER) && package.join("bin/tsc").is_file()
}

/// Dove npm mette i pacchetti globali, dalla cartella dei loro programmi.
fn global(programs: &Path, package: &str) -> PathBuf {
    let modules = match cfg!(windows) {
        true => programs.join("node_modules"),
        false => (programs.parent().unwrap_or(programs)).join("lib/node_modules"),
    };
    modules.join(package)
}

/// `folders` si aggiunge al `PATH`, che un'app avviata dal menu vede solo in parte.
pub fn find(root: &Path, base: &Path, sdks: &Sdks, folders: &[PathBuf]) -> Result<Found, Absent> {
    let environment = sdks.environment(root, base, "node");
    let chosen = (environment.iter().flatten()).find(|(name, _)| name == "PATH");
    let chosen = chosen.map(|(_, path)| path.into());
    let path = chosen.or_else(|| env::var_os("PATH")).unwrap_or_default();
    let mut programs: Vec<_> = env::split_paths(&path).collect();
    programs.extend(folders.iter().cloned());
    // Un percorso relativo dipenderebbe da dove è partito l'editor.
    programs.retain(|folder| folder.is_absolute());

    let local = base.join("node_modules/typescript");
    let is_typescript = local.join("package.json").is_file()
        || self::folders(base, root).any(|folder| folder.join("tsconfig.json").is_file());
    let from_compiler = |package: PathBuf| {
        let script = package.join("bin/tsc");
        has_server(&package).then_some((script, "TypeScript", vec!["--lsp", "--stdio"]))
    };
    let from_server = |package: PathBuf| {
        let script = package.join("lib/cli.mjs");
        script
            .is_file()
            .then_some((script, SERVER, vec!["--stdio"]))
    };
    let script = from_compiler(local)
        .or_else(|| {
            let mut above = self::folders(base, root);
            above.find_map(|folder| from_server(folder.join("node_modules").join(SERVER)))
        })
        .or_else(|| {
            let mut all = programs.iter();
            all.find_map(|folder| from_server(global(folder, SERVER)))
        });
    // Installato in un altro modo: da eseguire com'è.
    let direct = match script {
        None if !cfg!(windows) => find_program(SERVER, &programs),
        _ => None,
    };
    let script = script.or_else(|| {
        let mut all = programs.iter().filter(|_| direct.is_none());
        all.find_map(|folder| from_compiler(global(folder, "typescript")))
    });
    if script.is_none() && direct.is_none() {
        return Err(match is_typescript {
            true => Absent::NoServer,
            false => Absent::NoTypeScript,
        });
    }

    let environment = environment.as_ref().map_err(|missing| {
        Absent::Failed(format!(
            "{} chiede {} {}, che non è installato",
            missing.file,
            missing.kind.title(),
            missing.version
        ))
    })?;
    let (program, arguments, title) = match (script, direct) {
        (Some((script, title, options)), _) => {
            let node = find_program("node", &programs)
                .ok_or_else(|| Absent::Failed("serve Node, che non è installato".into()))?;
            let mut arguments = vec![script.display().to_string()];
            arguments.extend(options.into_iter().map(str::to_owned));
            (node, arguments, title)
        }
        (None, direct) => (
            direct.unwrap_or_default(),
            vec!["--stdio".to_owned()],
            SERVER,
        ),
    };
    let mut environment = environment.clone();
    // Anche i programmi avviati dal server devono trovare Node.
    if !environment.iter().any(|(name, _)| name == "PATH")
        && let Ok(path) = env::join_paths(&programs)
    {
        environment.push(("PATH".into(), path.to_string_lossy().into_owned()));
    }
    Ok(Found {
        title: title.into(),
        process: Process {
            program: program.display().to_string(),
            arguments,
            directory: base.to_owned(),
            environment,
            ..Process::default()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn typescript(modules: PathBuf, version: &str) {
        let package = modules.join("typescript");
        write(
            package.join("package.json"),
            &format!(r#"{{"version": "{version}"}}"#),
        );
        write(package.join("bin/tsc"), "");
    }

    #[test]
    fn files_have_a_language_and_a_folder() {
        let id = |name: &str| language_id(Path::new(name));
        assert_eq!(id("a.mts"), Some("typescript"));
        assert_eq!(id("a.jsx"), Some("javascriptreact"));
        assert_eq!(id("a.html"), None);

        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let file = root.join("web/src/a.ts");
        assert_eq!(base(&file, root), root);
        write(root.join("web/tsconfig.json"), "{}");
        assert_eq!(base(&file, root), root.join("web"));
        typescript(root.join("node_modules"), "6.0.0");
        assert_eq!(base(&file, root), root);
        typescript(root.join("web/node_modules"), "6.0.0");
        assert_eq!(base(&file, root), root.join("web"));
        assert_eq!(base(&file, &root.join("web/src")), root.join("web/src"));
    }

    #[test]
    fn the_server_depends_on_the_version() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("progetto");
        let base = root.join("web");
        fs::create_dir_all(&base).unwrap();
        // Al posto di Node un file vuoto: qui non si avvia nulla.
        let programs = folder.path().join("node/bin");
        let node = programs.join(format!("node{}", env::consts::EXE_SUFFIX));
        write(node, "");
        let sdks = Sdks::system();
        let found = || {
            let folders = std::slice::from_ref(&programs);
            find(&root, &base, &sdks, folders)
        };
        let script = || found().map(|found| found.process.arguments[0].replace('\\', "/"));

        typescript(base.join("node_modules"), "6.0.3");
        // Nel sistema di chi prova può esserci un server: conta solo che non sia quello locale.
        match script() {
            Ok(script) => assert!(!script.contains("web/node_modules")),
            Err(absent) => assert_eq!(absent, Absent::NoServer),
        }
        write(global(&programs, SERVER).join("lib/cli.mjs"), "");
        assert!(
            script()
                .unwrap()
                .ends_with("typescript-language-server/lib/cli.mjs")
        );
        write(
            root.join("node_modules").join(SERVER).join("lib/cli.mjs"),
            "",
        );
        assert!(
            script()
                .unwrap()
                .contains("progetto/node_modules/typescript-language-server")
        );
        typescript(base.join("node_modules"), "7.1.2");
        let process = found().unwrap().process;
        assert_eq!(process.arguments[1..], ["--lsp", "--stdio"]);
        assert!(process.arguments[0].ends_with("tsc"));
        assert_eq!(process.directory, base);
        assert!(Path::new(&process.program).is_absolute());

        write(root.join(".nvmrc"), "1.2.3");
        let Err(Absent::Failed(error)) = found() else {
            panic!("Node 1.2.3 non esiste");
        };
        assert!(error.contains(".nvmrc chiede Node 1.2.3"), "{error}");
    }

    /// Con un server vero: `FUCINA_TS_PROJECT` è un progetto con un errore in `src/main.ts`.
    #[test]
    #[ignore = "serve un progetto con TypeScript installato"]
    fn a_real_server_answers() {
        use crate::lsp::{Client, Incoming, uri_of};
        use serde_json::json;
        let root = PathBuf::from(env::var_os("FUCINA_TS_PROJECT").unwrap());
        let file = root.join("src/main.ts");
        let base = base(&file, &root);
        let found = find(&root, &base, &Sdks::system(), &[]);
        let found = found.unwrap_or_else(|absent| panic!("{absent:?}"));
        println!("{}: {:?}", found.title, found.process.arguments);
        let (mut client, incoming) = Client::start(&found.process).unwrap();
        let wait = |client: &mut Client, method: &str, params: Value| {
            let answer = client.request(method, params);
            loop {
                if let Ok(answer) = answer.try_recv() {
                    return answer.unwrap();
                }
                match incoming.recv_blocking().unwrap() {
                    Incoming::Message(message) if message.get("method").is_none() => {
                        client.answered(&message)
                    }
                    Incoming::Message(message) => {
                        if let Some(id) = message.get("id") {
                            client.respond(id.clone(), Ok(Value::Null));
                        }
                    }
                    Incoming::Closed(reason) => panic!("chiuso: {reason}"),
                }
            }
        };
        let uri = uri_of(&root);
        let folder = json!([{"uri": uri, "name": "prova"}]);
        let options = json!({"processId": null, "rootUri": uri, "workspaceFolders": folder,
            "capabilities": {}});
        let answer = wait(&mut client, "initialize", options);
        assert!(answer["capabilities"]["completionProvider"].is_object());
        client.notify("initialized", json!({}));
        let text = fs::read_to_string(&file).unwrap();
        let document = json!({"uri": uri_of(&file), "languageId": "typescript", "version": 1,
            "text": text});
        client.notify("textDocument/didOpen", json!({"textDocument": document}));
        let hover = json!({"textDocument": {"uri": uri_of(&file)},
            "position": {"line": 1, "character": 6}});
        let answer = wait(&mut client, "textDocument/hover", hover);
        assert!(answer.to_string().contains("mio"), "{answer}");
    }
}
