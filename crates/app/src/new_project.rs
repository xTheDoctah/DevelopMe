//! Finestra per creare un progetto, con i file per cominciare.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use developme_core::write_file;
use developme_plugin_api::Process;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    PathPromptOptions, Window, div, prelude::*, px, relative,
};

use crate::{
    commands::{Indent, Newline, Outdent},
    editor::Editor,
    process,
    project::ProjectFile,
    settings::Settings,
    theme,
    widgets::{button, checkbox, field, popup, primary_button},
};

struct Template {
    id: &'static str,
    title: &'static str,
    detail: &'static str,
    /// Il file da aprire dopo la creazione.
    main: &'static str,
    /// Percorso e testo. `NOME` diventa il nome del progetto, adattato.
    files: &'static [(&'static str, &'static str)],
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

const TEMPLATES: [Template; 15] = [
    Template {
        id: "empty",
        title: "Vuoto",
        detail: "Solo la cartella",
        main: "",
        files: &[],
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
    },
    Template {
        id: "angular",
        title: "Angular",
        detail: "Serve Node 22.22, 24.15 o 26. Prima di avviarlo esegui \"npm install\" dal \
                 selettore in alto",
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
    },
];

/// Un nome accettato da tutti gli strumenti: minuscole, cifre e trattini.
fn package_name(name: &str) -> String {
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

/// Crea la cartella e i file. Una cartella che contiene già qualcosa non si tocca.
fn create(template: &Template, root: &Path, name: &str) -> io::Result<()> {
    fs::create_dir_all(root)?;
    if fs::read_dir(root)?.next().is_some() {
        let message = "la cartella esiste già e non è vuota";
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, message));
    }
    for (path, text) in template.files {
        let path = root.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        write_file(&path, &text.replace("NOME", &package_name(name)))?;
    }
    let mut file = ProjectFile {
        name: name.to_owned(),
        ..ProjectFile::default()
    };
    file.detect(root);
    file.save(root).map_err(io::Error::other)
}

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

pub enum NewProjectEvent {
    Closed,
    Created {
        root: PathBuf,
        main: Option<PathBuf>,
        /// Il progetto c'è, ma `git init` non è riuscito.
        warning: Option<String>,
    },
}

pub struct NewProject {
    /// Nome e posizione.
    fields: [Entity<Editor>; 2],
    template: usize,
    git: bool,
    creating: bool,
    error: Option<String>,
}

impl EventEmitter<NewProjectEvent> for NewProject {}

impl NewProject {
    /// `near` è il progetto aperto: il nuovo va di fianco.
    pub fn new(near: Option<&Path>, cx: &mut Context<Self>) -> Self {
        let place = default_place(near);
        Self {
            fields: [
                cx.new(|cx| Editor::field("", cx)),
                cx.new(|cx| Editor::field(&place, cx)),
            ],
            template: 0,
            git: true,
            creating: false,
            error: None,
        }
    }

    fn text(&self, field: usize, cx: &App) -> String {
        let text = self.fields[field].read(cx).document.text();
        text.trim().to_owned()
    }

    fn root(&self, cx: &App) -> Result<PathBuf, String> {
        let (name, place) = (self.text(0, cx), self.text(1, cx));
        if name.is_empty() {
            return Err("Scrivi il nome del progetto".into());
        }
        if name.contains(['/', '\\']) || name == "." || name == ".." {
            return Err("Il nome non può contenere barre".into());
        }
        Ok(absolute_place(&place)?.join(name))
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.creating {
            return;
        }
        let template = &TEMPLATES[self.template];
        let created = self.root(cx).and_then(|root| {
            create(template, &root, &self.text(0, cx))
                .map(|()| root)
                .map_err(|error| format!("Progetto non creato: {error}"))
        });
        let root = match created {
            Ok(root) => root,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let main = (!template.main.is_empty()).then(|| root.join(template.main));
        if !self.git {
            cx.emit(NewProjectEvent::Created {
                root,
                main,
                warning: None,
            });
            return;
        }
        self.creating = true;
        let init = Process {
            program: "git".into(),
            arguments: vec!["init".into(), "--quiet".into()],
            directory: root.clone(),
            ..Process::default()
        };
        let running = cx
            .background_executor()
            .spawn(async move { process::run(&init) });
        cx.spawn_in(window, async move |this, cx| {
            let output = running.await;
            let warning = (!output.success)
                .then(|| format!("Repository git non creato: {}", output.stderr.trim()));
            this.update(cx, |_, cx| {
                cx.emit(NewProjectEvent::Created {
                    root,
                    main,
                    warning,
                })
            })
            .ok();
        })
        .detach();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = paths.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        let place = paths.first().map(|path| path.display().to_string());
                        this.fields[1] = cx.new(|cx| Editor::field(&place.unwrap_or_default(), cx));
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

    fn move_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let on_name = self.fields[0].focus_handle(cx).is_focused(window);
        window.focus(&self.fields[usize::from(on_name)].focus_handle(cx), cx);
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            cx.emit(NewProjectEvent::Closed);
        }
    }
}

impl Focusable for NewProject {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.fields[0].focus_handle(cx)
    }
}

impl Render for NewProject {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme::colors(cx);
        let line_height = cx.global::<Settings>().preferences().editor_line_height();
        let templates = TEMPLATES.iter().enumerate().map(|(index, template)| {
            div()
                .id(template.id)
                .debug_selector(|| format!("template-{}", template.id))
                .px_3()
                .py(px(6.))
                .rounded(px(4.))
                .cursor_pointer()
                .map(|row| match index == self.template {
                    true => row.bg(colors.selection),
                    false => row.hover(move |row| row.bg(colors.hover)),
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.template = index;
                    cx.notify();
                }))
                .child(template.title)
        });
        let templates: Vec<_> = templates.collect();
        let input = |index: usize| {
            field(&self.fields[index], colors, window, cx)
                .debug_selector(|| format!("project-field-{index}"))
                .flex_1()
                .min_w_0()
                .h(line_height + px(6.))
        };
        let label = |text: &'static str| div().text_color(colors.muted).child(text);
        let target = self.root(cx).ok();
        let target = target.map(|root| format!("Verrà creato in {}", root.display()));
        let form =
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_3()
                .p_4()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(label("Nome"))
                        .child(div().flex().child(input(0))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(label("Posizione"))
                        .child(div().flex().items_center().gap_2().child(input(1)).child(
                            button("browse", "Sfoglia…", colors).on_click(
                                cx.listener(|this, _, window, cx| this.browse(window, cx)),
                            ),
                        )),
                )
                .child(
                    div()
                        .id("git-row")
                        .debug_selector(|| "project-git".into())
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git = !this.git;
                            cx.notify();
                        }))
                        .child(checkbox("git", self.git, colors))
                        .child("Crea un repository git"),
                )
                .child(label(TEMPLATES[self.template].detail))
                .child(div().text_color(colors.muted).children(target));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(
                popup(colors)
                    .flex()
                    .flex_col()
                    .w(px(720.))
                    .max_w(relative(0.94))
                    .max_h(relative(0.94))
                    .on_key_down(cx.listener(Self::key_down))
                    .capture_action(cx.listener(|this, _: &Newline, window, cx| {
                        cx.stop_propagation();
                        this.create(window, cx);
                    }))
                    .capture_action(cx.listener(|this, _: &Indent, window, cx| {
                        cx.stop_propagation();
                        this.move_focus(window, cx);
                    }))
                    .capture_action(cx.listener(|this, _: &Outdent, window, cx| {
                        cx.stop_propagation();
                        this.move_focus(window, cx);
                    }))
                    .child(
                        div()
                            .px_4()
                            .py_2()
                            .border_b_1()
                            .border_color(colors.outline())
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Nuovo progetto"),
                    )
                    .child(
                        div()
                            .flex()
                            .min_h_0()
                            .child(
                                div()
                                    .id("templates")
                                    .flex_none()
                                    .w(px(200.))
                                    .p_2()
                                    .border_r_1()
                                    .border_color(colors.outline())
                                    .overflow_y_scroll()
                                    .children(templates),
                            )
                            .child(form),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_4()
                            .py_2()
                            .border_t_1()
                            .border_color(colors.outline())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(colors.error)
                                    .children(self.error.clone()),
                            )
                            .child(button("project-cancel", "Annulla", colors).on_click(
                                cx.listener(|_, _, _, cx| cx.emit(NewProjectEvent::Closed)),
                            ))
                            .child(
                                primary_button("project-create", "Crea", colors)
                                    .debug_selector(|| "project-create".into())
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.create(window, cx)),
                                    ),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect;

    #[test]
    fn every_template_is_recognized_and_runs() {
        let folder = tempfile::tempdir().unwrap();
        for (id, kind, run) in [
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
            create(template, &root, "Mio Progetto").unwrap();
            assert!(create(template, &root, "x").is_err(), "non si sovrascrive");
            assert!(template.main.is_empty() || root.join(template.main).is_file());
            let file = ProjectFile::load(&root).unwrap();
            assert_eq!(file.name, "Mio Progetto");
            let found = file.modules.first().map(|module| module.kind.as_str());
            assert_eq!(found, kind);
            let commands = detect::commands(&root, &file.modules);
            let first = commands
                .first()
                .map(|first| first.command.replace('\\', "/"));
            assert_eq!(first.as_deref(), run);
        }
    }

    #[test]
    fn package_names_are_plain() {
        assert_eq!(package_name("Mio Progetto è 2!"), "mio-progetto-2");
        assert_eq!(package_name("3d"), "app-3d");
        assert_eq!(package_name("…"), "app");
    }
}
