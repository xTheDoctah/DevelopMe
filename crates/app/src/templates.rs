//! I progetti di partenza scritti in Fucina, che si creano senza rete.

use std::{fs, io, path::Path};

use developme_core::write_file;

pub struct Template {
    pub id: &'static str,
    pub title: &'static str,
    pub detail: &'static str,
    /// Il file da aprire dopo la creazione.
    pub main: &'static str,
    /// Percorso e testo. `NOME` diventa il nome del progetto, adattato.
    files: &'static [(&'static str, &'static str)],
    /// Se ha dipendenze da installare, e se proporre di farlo subito.
    pub installs: Option<bool>,
}

const JAVA_MAIN: &str = r#"package com.example;

public class Main {
    public static void main(String[] args) {
        System.out.println("Ciao!");
    }
}
"#;
const PYTHON_MAIN: &str = r#"def main():
    print("Ciao!")


if __name__ == "__main__":
    main()
"#;
const PYTHON_IGNORE: &str = ".venv/\n__pycache__/\n";

pub const TEMPLATES: [Template; 16] = [
    Template {
        id: "empty",
        title: "Vuoto",
        detail: "Solo la cartella",
        main: "",
        files: &[],
        installs: None,
    },
    Template {
        id: "java",
        title: "Java",
        detail: "Serve Java. Con più classi, Java 22 o successivo",
        main: "src/Main.java",
        files: &[
            (
                "src/Main.java",
                r#"public class Main {
    public static void main(String[] args) {
        System.out.println("Ciao!");
    }
}
"#,
            ),
            (".gitignore", "out/\n*.class\n"),
        ],
        installs: None,
    },
    Template {
        id: "java-maven",
        title: "Java, Maven",
        detail: "Servono Java 17 e Maven",
        main: "src/main/java/com/example/Main.java",
        files: &[
            (
                "pom.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
<project xmlns="http://maven.apache.org/POM/4.0.0"
         xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
         xsi:schemaLocation="http://maven.apache.org/POM/4.0.0 http://maven.apache.org/xsd/maven-4.0.0.xsd">
    <modelVersion>4.0.0</modelVersion>

    <groupId>com.example</groupId>
    <artifactId>NOME</artifactId>
    <version>0.1.0</version>

    <properties>
        <maven.compiler.release>17</maven.compiler.release>
        <project.build.sourceEncoding>UTF-8</project.build.sourceEncoding>
    </properties>

    <build>
        <plugins>
            <plugin>
                <groupId>org.codehaus.mojo</groupId>
                <artifactId>exec-maven-plugin</artifactId>
                <version>3.5.0</version>
                <configuration>
                    <mainClass>com.example.Main</mainClass>
                </configuration>
            </plugin>
        </plugins>
    </build>
</project>
"#,
            ),
            ("src/main/java/com/example/Main.java", JAVA_MAIN),
            (".gitignore", "target/\n"),
        ],
        installs: None,
    },
    Template {
        id: "java-gradle",
        title: "Java, Gradle",
        detail: "Servono Java e Gradle",
        main: "src/main/java/com/example/Main.java",
        files: &[
            ("settings.gradle.kts", "rootProject.name = \"NOME\"\n"),
            (
                "build.gradle.kts",
                r#"plugins {
    application
}

repositories {
    mavenCentral()
}

application {
    mainClass = "com.example.Main"
}
"#,
            ),
            ("src/main/java/com/example/Main.java", JAVA_MAIN),
            (".gitignore", ".gradle/\nbuild/\n"),
        ],
        installs: None,
    },
    Template {
        id: "javascript",
        title: "JavaScript, Node",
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
        title: "TypeScript, Node",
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
        title: "Angular, senza rete",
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
        title: "Python, pip",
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
        title: "Python, FastAPI",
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
        title: "Python, uv",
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
        title: "Python, Poetry",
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
        title: "Python, Pipenv",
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
        title: "Python, PDM",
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
        title: "Python, Hatch",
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
        title: "Python, conda",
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
        title: "Rust, Cargo",
        detail: "Serve Rust",
        main: "src/main.rs",
        files: &[
            (
                "Cargo.toml",
                r#"[package]
name = "NOME"
version = "0.1.0"
edition = "2024"

[dependencies]
"#,
            ),
            ("src/main.rs", "fn main() {\n    println!(\"Ciao!\");\n}\n"),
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
        project::ProjectFile,
        run,
        sdk::Sdks,
    };

    #[test]
    fn every_template_is_recognized_and_runs() {
        let folder = tempfile::tempdir().unwrap();
        for (id, kind, command) in [
            ("empty", None, None),
            ("java-maven", Some("maven"), Some("mvn compile exec:java")),
            ("java-gradle", Some("gradle"), Some("gradle run")),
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
        ] {
            let template = TEMPLATES.iter().find(|template| template.id == id);
            let template = template.unwrap();
            let root = folder.path().join(id);
            let order = Order {
                recipe: Recipe::Bundled(template),
                name: "Mio Progetto".into(),
                root: root.clone(),
                git: false,
                sdks: Sdks::system(),
                programs: Vec::new(),
            };
            let control = Control::detached();
            let created = generators::make(&control, &order).unwrap();
            assert!(
                generators::make(&control, &order).is_err(),
                "non si sovrascrive"
            );
            let main = (!template.main.is_empty()).then(|| root.join(template.main));
            assert_eq!(created.main, main);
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
                "empty" | "rust" => None,
                "java" => Some((run::JAVA, "src/Main.java")),
                "java-maven" | "java-gradle" => Some((run::JAVA, "com.example.Main")),
                "javascript" => Some((run::NODE, "index.js")),
                "typescript" => Some((run::NODE, "src/index.ts")),
                "angular" => Some((run::BROWSER, "")),
                _ => Some((run::PYTHON, "main.py")),
            };
            let expected = expected.map(|(adapter, program)| (adapter, program.to_owned()));
            assert_eq!(debug, expected, "{id}");
            let install = detect::install(&root, &file.modules);
            assert!(install.is_some() || template.installs.is_none(), "{id}");
        }
    }

    #[test]
    fn package_names_are_plain() {
        assert_eq!(package_name("Mio Progetto è 2!"), "mio-progetto-2");
        assert_eq!(package_name("3d"), "app-3d");
        assert_eq!(package_name("…"), "app");
    }
}
