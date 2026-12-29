//! I progetti di partenza scritti in Fucina, che si creano senza rete.

use std::{fs, io, path::Path};

use developme_core::write_file;

pub struct Template {
    pub id: &'static str,
    pub detail: &'static str,
    /// Il file da aprire dopo la creazione.
    pub main: &'static str,
    /// Percorso e testo. `NOME` diventa il nome del progetto, adattato.
    files: &'static [(&'static str, &'static str)],
    /// Se ha dipendenze da installare, e se proporre di farlo subito.
    pub installs: Option<bool>,
}

const PYTHON_MAIN: &str = r#"def main():
    print("Ciao!")


if __name__ == "__main__":
    main()
"#;
const CARGO: &str = r#"[package]
name = "NOME"
version = "0.1.0"
edition = "2024"

[dependencies]
"#;
const PYTHON_IGNORE: &str = ".venv/\n__pycache__/\n";

pub const TEMPLATES: [Template; 14] = [
    Template {
        id: "empty",
        detail: "Solo la cartella",
        main: "",
        files: &[],
        installs: None,
    },
    Template {
        id: "javascript",
        detail: "Serve Node",
        main: "index.js",
        files: &[
            (
                "package.json",
                r#"{
  "name": "NOME",
  "version": "0.1.0",
  "private": true,
  "type": "module",
  "scripts": {
    "start": "node index.js"
  }
}
"#,
            ),
            ("index.js", "console.log(\"Ciao!\");\n"),
            (".gitignore", "node_modules/\n"),
        ],
        installs: None,
    },
    Template {
        id: "typescript",
        detail: "Serve Node 22.18 o successivo",
        main: "src/index.ts",
        files: &[
            (
                "package.json",
                r#"{
  "name": "NOME",
  "version": "0.1.0",
  "private": true,
  "type": "module",
  "scripts": {
    "start": "node src/index.ts"
  },
  "devDependencies": {
    "typescript": "^5.8.0"
  }
}
"#,
            ),
            (
                "tsconfig.json",
                r#"{
  "compilerOptions": {
    "target": "ES2023",
    "module": "NodeNext",
    "strict": true,
    "noEmit": true,
    "erasableSyntaxOnly": true,
    "allowImportingTsExtensions": true
  },
  "include": ["src"]
}
"#,
            ),
            (
                "src/index.ts",
                "const saluto: string = \"Ciao!\";\nconsole.log(saluto);\n",
            ),
            (".gitignore", "node_modules/\n"),
        ],
        installs: Some(false),
    },
    Template {
        id: "angular",
        detail: "Un'app minima di Angular 22, creata senza Angular CLI. Serve Node 22.22, 24.15 o \
                 26. Prima di avviarla vanno installate le dipendenze",
        main: "src/app/app.ts",
        // Generati da `ng new --minimal` di Angular 22.
        files: &[
            (
                "package.json",
                include_str!("../assets/angular/package.json"),
            ),
            (
                "angular.json",
                include_str!("../assets/angular/angular.json"),
            ),
            (
                "tsconfig.json",
                include_str!("../assets/angular/tsconfig.json"),
            ),
            (
                "tsconfig.app.json",
                include_str!("../assets/angular/tsconfig.app.json"),
            ),
            (
                "src/index.html",
                include_str!("../assets/angular/index.html"),
            ),
            ("src/main.ts", include_str!("../assets/angular/main.ts")),
            ("src/app/app.ts", include_str!("../assets/angular/app.ts")),
            (
                "src/app/app.config.ts",
                include_str!("../assets/angular/app.config.ts"),
            ),
            (
                "src/app/app.routes.ts",
                include_str!("../assets/angular/app.routes.ts"),
            ),
            ("src/styles.css", ""),
            (".gitignore", "node_modules/\ndist/\n.angular/\n"),
        ],
        installs: Some(false),
    },
    Template {
        id: "python-pip",
        detail: "Le dipendenze vanno in .venv",
        main: "main.py",
        files: &[
            ("main.py", PYTHON_MAIN),
            ("requirements.txt", ""),
            (".gitignore", PYTHON_IGNORE),
        ],
        installs: None,
    },
    Template {
        id: "python-fastapi",
        detail: "Un servizio web su http://127.0.0.1:8000. Serve Python; le dipendenze vanno in .venv",
        main: "main.py",
        files: &[
            (
                "main.py",
                r#"import uvicorn
from fastapi import FastAPI

app = FastAPI()


@app.get("/")
def home():
    return {"messaggio": "Ciao!"}


if __name__ == "__main__":
    uvicorn.run(app, host="127.0.0.1", port=8000)
"#,
            ),
            ("requirements.txt", "fastapi\nuvicorn\n"),
            (".gitignore", PYTHON_IGNORE),
        ],
        installs: Some(true),
    },
    Template {
        id: "python-uv",
        detail: "Serve uv",
        main: "main.py",
        files: &[
            ("main.py", PYTHON_MAIN),
            (
                "pyproject.toml",
                r#"[project]
name = "NOME"
version = "0.1.0"
requires-python = ">=3.10"
dependencies = []

[tool.uv]
package = false
"#,
            ),
            (".gitignore", PYTHON_IGNORE),
        ],
        installs: None,
    },
    Template {
        id: "python-poetry",
        detail: "Serve Poetry 2",
        main: "main.py",
        files: &[
            ("main.py", PYTHON_MAIN),
            (
                "pyproject.toml",
                r#"[project]
name = "NOME"
version = "0.1.0"
requires-python = ">=3.10"
dependencies = []

[tool.poetry]
package-mode = false
"#,
            ),
            (".gitignore", PYTHON_IGNORE),
        ],
        installs: None,
    },
    Template {
        id: "python-pipenv",
        detail: "Serve Pipenv",
        main: "main.py",
        files: &[
            ("main.py", PYTHON_MAIN),
            (
                "Pipfile",
                r#"[[source]]
url = "https://pypi.org/simple"
verify_ssl = true
name = "pypi"

[packages]

[dev-packages]
"#,
            ),
            (".gitignore", PYTHON_IGNORE),
        ],
        installs: None,
    },
    Template {
        id: "python-pdm",
        detail: "Serve PDM",
        main: "main.py",
        files: &[
            ("main.py", PYTHON_MAIN),
            (
                "pyproject.toml",
                r#"[project]
name = "NOME"
version = "0.1.0"
requires-python = ">=3.10"
dependencies = []

[tool.pdm]
distribution = false
"#,
            ),
            (".gitignore", PYTHON_IGNORE),
        ],
        installs: None,
    },
    Template {
        id: "python-hatch",
        detail: "Serve Hatch",
        main: "main.py",
        files: &[
            ("main.py", PYTHON_MAIN),
            (
                "pyproject.toml",
                r#"[project]
name = "NOME"
version = "0.1.0"
requires-python = ">=3.10"
dependencies = []

[tool.hatch.envs.default]
skip-install = true
"#,
            ),
            (".gitignore", PYTHON_IGNORE),
        ],
        installs: None,
    },
    Template {
        id: "python-conda",
        detail: "Serve conda. Prima di avviarlo crea l'ambiente con \"conda env update\"",
        main: "main.py",
        files: &[
            ("main.py", PYTHON_MAIN),
            (
                "environment.yml",
                r#"name: NOME
channels:
  - conda-forge
dependencies:
  - python
  - pip
"#,
            ),
            (".gitignore", PYTHON_IGNORE),
        ],
        installs: None,
    },
    Template {
        id: "rust",
        detail: "Serve Rust",
        main: "src/main.rs",
        files: &[
            ("Cargo.toml", CARGO),
            ("src/main.rs", "fn main() {\n    println!(\"Ciao!\");\n}\n"),
            (".gitignore", "/target\n"),
        ],
        installs: None,
    },
    Template {
        id: "rust-lib",
        detail: "Una libreria, con un test. Serve Rust",
        main: "src/lib.rs",
        files: &[
            ("Cargo.toml", CARGO),
            (
                "src/lib.rs",
                r#"pub fn saluto(nome: &str) -> String {
    format!("Ciao, {nome}!")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saluta_per_nome() {
        assert_eq!(saluto("Ada"), "Ciao, Ada!");
    }
}
"#,
            ),
            (".gitignore", "/target\n"),
        ],
        installs: None,
    },
];

/// Un nome accettato da tutti gli strumenti: minuscole, cifre e trattini.
pub fn package_name(name: &str) -> String {
    let mut found = String::new();
    for ch in name.to_lowercase().chars() {
        match ch {
            'a'..='z' | '0'..='9' => found.push(ch),
            _ if found.is_empty() || found.ends_with('-') => {}
            _ => found.push('-'),
        }
    }
    let found = found.trim_end_matches('-');
    match found.chars().next() {
        Some('a'..='z') => found.to_owned(),
        Some(_) => format!("app-{found}"),
        None => "app".into(),
    }
}

impl Template {
    pub fn find(id: &str) -> Option<&'static Self> {
        TEMPLATES.iter().find(|template| template.id == id)
    }

    /// Scrive i file in `folder`, che deve essere vuota.
    pub fn write(&self, folder: &Path, name: &str) -> io::Result<()> {
        for (path, text) in self.files {
            let path = folder.join(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            write_file(&path, &text.replace("NOME", &package_name(name)))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        creation::Control,
        detect,
        generators::{self, Order, Recipe},
        java_template::{Build, DEFAULT_GROUP, JavaProject},
        project::ProjectFile,
        run,
        sdk::Sdks,
    };

    /// Le scelte che danno ognuno dei progetti, con il nome che avevano da soli.
    fn recipe(id: &str) -> Recipe {
        let build = match id {
            "java" => Build::None,
            "java-maven" => Build::Maven,
            "java-gradle" => Build::Gradle { kotlin: true },
            "java-gradle-groovy" => Build::Gradle { kotlin: false },
            _ => return Recipe::Bundled(Template::find(id).unwrap()),
        };
        Recipe::Java(JavaProject {
            build,
            group: DEFAULT_GROUP.into(),
            artifact: package_name("Mio Progetto"),
            jdk: None,
            sample: true,
        })
    }

    #[test]
    fn every_template_is_recognized_and_runs() {
        let folder = tempfile::tempdir().unwrap();
        for (id, kind, command) in [
            ("empty", None, None),
            ("java-maven", Some("maven"), Some("mvn compile exec:java")),
            ("java-gradle", Some("gradle"), Some("gradle run")),
            ("java-gradle-groovy", Some("gradle"), Some("gradle run")),
            ("javascript", Some("node"), Some("npm run start")),
            ("typescript", Some("node"), Some("npm run start")),
            ("angular", Some("node"), Some("npm run start")),
            ("python-uv", Some("python"), Some("uv run python main.py")),
            (
                "python-poetry",
                Some("python"),
                Some("poetry run python main.py"),
            ),
            (
                "python-pipenv",
                Some("python"),
                Some("pipenv run python main.py"),
            ),
            ("python-pdm", Some("python"), Some("pdm run python main.py")),
            (
                "python-hatch",
                Some("python"),
                Some("hatch run python main.py"),
            ),
            (
                "python-conda",
                Some("python"),
                Some("conda run --no-capture-output -n mio-progetto python main.py"),
            ),
            ("java", Some("java"), Some("java src/Main.java")),
            ("rust", Some("cargo"), Some("cargo run")),
            ("rust-lib", Some("cargo"), Some("cargo test")),
        ] {
            let root = folder.path().join(id);
            let order = Order {
                recipe: recipe(id),
                name: "Mio Progetto".into(),
                root: root.clone(),
                git: false,
                sdks: Sdks::system(),
                java: None,
                node: None,
                programs: Vec::new(),
            };
            let control = Control::detached();
            let created = generators::make(&control, &order).unwrap();
            assert!(
                generators::make(&control, &order).is_err(),
                "non si sovrascrive"
            );
            assert_eq!(created.main.is_some(), id != "empty");
            assert!(created.main.is_none_or(|main| main.is_file()));
            let file = ProjectFile::load(&root).unwrap();
            assert_eq!(file.name, "Mio Progetto");
            let found = file.modules.first().map(|module| module.kind.as_str());
            assert_eq!(found, kind);
            let commands = detect::commands(&root, &file.modules);
            let first = commands
                .first()
                .map(|first| first.command.replace('\\', "/"));
            assert_eq!(first.as_deref(), command);
            let debug = commands.first().and_then(|first| first.debug.as_ref());
            let debug =
                debug.map(|debug| (debug.adapter.as_str(), debug.program.replace('\\', "/")));
            let expected = match id {
                "empty" | "rust" | "rust-lib" => None,
                "java" => Some((run::JAVA, "src/Main.java")),
                "java-maven" | "java-gradle" | "java-gradle-groovy" => {
                    Some((run::JAVA, "com.example.Main"))
                }
                "javascript" => Some((run::NODE, "index.js")),
                "typescript" => Some((run::NODE, "src/index.ts")),
                "angular" => Some((run::BROWSER, "")),
                _ => Some((run::PYTHON, "main.py")),
            };
            let expected = expected.map(|(adapter, program)| (adapter, program.to_owned()));
            assert_eq!(debug, expected, "{id}");
            let install = detect::install(&root, &file.modules);
            let installs = Template::find(id).and_then(|template| template.installs);
            assert!(install.is_some() || installs.is_none(), "{id}");
        }
    }

    /// L'impronta di percorsi e testi, uguale su ogni sistema.
    fn digest(root: &Path) -> String {
        use sha2::{Digest, Sha256};
        let mut files = Vec::new();
        let mut folders = vec![root.to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let name = path.strip_prefix(root).unwrap().display().to_string();
                let text = fs::read_to_string(&path).unwrap().replace('\r', "");
                files.push((name.replace('\\', "/"), text));
            }
        }
        files.sort();
        let mut hasher = Sha256::new();
        for (name, text) in files.iter().filter(|(name, _)| name != ".devme") {
            hasher.update(format!("{name}\0{text}\0"));
        }
        let bytes = hasher.finalize();
        bytes[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Con le opzioni predefinite i file restano quelli di sempre.
    #[test]
    fn default_files_do_not_change() {
        for (id, expected) in [
            ("empty", "e3b0c44298fc1c14"),
            ("java", "5375547bdfb9123d"),
            ("java-maven", "a8fe49d77b5052fb"),
            ("java-gradle", "9f378d5baa2a00b4"),
            ("javascript", "654828d8723415b8"),
            ("typescript", "86c02246c5950687"),
            ("angular", "7fa7cb66d903619a"),
            ("python-pip", "053864fd72660090"),
            ("python-fastapi", "661313c5f45a21c4"),
            ("python-uv", "80739e030c3f5264"),
            ("python-poetry", "11dc6060c1f56f18"),
            ("python-pipenv", "32832b43a6ce3c3b"),
            ("python-pdm", "95f9596ab120ceb2"),
            ("python-hatch", "a023aed2edbe6663"),
            ("python-conda", "bb3bb2624264d5f8"),
            ("rust", "4e50a6d0d94a14e9"),
        ] {
            let folder = tempfile::tempdir().unwrap();
            match recipe(id) {
                Recipe::Java(project) => project.write(folder.path()).unwrap(),
                Recipe::Bundled(template) => template.write(folder.path(), "Mio Progetto").unwrap(),
                _ => unreachable!(),
            }
            assert_eq!(digest(folder.path()), expected, "{id}");
        }
    }

    #[test]
    fn package_names_are_plain() {
        assert_eq!(package_name("Mio Progetto è 2!"), "mio-progetto-2");
        assert_eq!(package_name("3d"), "app-3d");
        assert_eq!(package_name("…"), "app");
    }
}
