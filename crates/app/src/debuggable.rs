//! Come esaminare con il debugger ciò che avviano i comandi riconosciuti nel progetto. Dove i
//! file non dicono con certezza quale programma parte, non si propone nulla.

use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
};

use crate::{
    detect::{read, read_json},
    run::{self, DebugConfiguration},
};

/// Quanti file guardare in cerca della classe principale: di solito è tra i primi.
const MOST_FILES: usize = 100;
const GRADLE_BUILD: [&str; 2] = ["build.gradle", "build.gradle.kts"];
/// L'indirizzo di `vite`, se il progetto non ne sceglie un altro.
const VITE_PORT: u16 = 5173;

pub fn find(kind: &str, folder: &Path, command: &str) -> Option<DebugConfiguration> {
    let new = |adapter: &str, program: String| DebugConfiguration {
        adapter: adapter.into(),
        program,
        ..DebugConfiguration::default()
    };
    match kind {
        "maven" => maven(folder, command).map(|class| new(run::JAVA, class)),
        "gradle" => gradle(folder, command).map(|class| new(run::JAVA, class)),
        "java" => {
            // Un percorso con spazi è tra virgolette: meglio lasciarlo a "File corrente".
            let file = command.strip_prefix("java ")?;
            (!file.contains(['\'', '"', ' '])).then(|| new(run::JAVA, file.into()))
        }
        "python" => {
            let (_, file) = command.rsplit_once(' ')?;
            let known = ["main.py", "app.py"].contains(&file) && !command.contains(" -m ");
            known.then(|| new(run::PYTHON, file.into()))
        }
        "node" => {
            let (_, name) = command.split_once(" run ")?;
            let package = read_json(&folder.join("package.json"));
            let script = package["scripts"][name].as_str()?;
            let words: Vec<_> = script.split_whitespace().collect();
            match words.as_slice() {
                ["node", file] if is_script(file) => Some(new(run::NODE, (*file).into())),
                ["vite", options @ ..] => {
                    let port = vite_port(folder, options)?;
                    Some(new(run::BROWSER, format!("http://localhost:{port}")))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn is_script(file: &str) -> bool {
    let plain = |ch: char| ch.is_ascii_alphanumeric() || "-_./".contains(ch);
    let extension = file.rsplit('.').next().unwrap_or_default();
    file.chars().all(plain)
        && !file.starts_with('-')
        && ["js", "mjs", "cjs", "ts", "mts", "cts"].contains(&extension)
}

// --- Vite ---

/// La porta del server di sviluppo. `None` se il comando fa altro.
fn vite_port(folder: &Path, options: &[&str]) -> Option<u16> {
    // `vite build` e simili, o altri comandi in fila.
    let first = options.first().is_none_or(|word| word.starts_with("--"));
    if !first || options.iter().any(|word| word.contains(['&', '|', ';'])) {
        return None;
    }
    let mut words = options.iter();
    while let Some(word) = words.next() {
        let value = match word.strip_prefix("--port") {
            Some("") => words.next().copied(),
            Some(rest) => rest.strip_prefix('='),
            None => continue,
        };
        return value?.parse().ok();
    }
    let configuration = ["ts", "js", "mts", "mjs"]
        .map(|extension| read(folder.join(format!("vite.config.{extension}"))))
        .concat();
    let port = configuration.split("port:").nth(1);
    let digits = port.map(|rest| {
        let rest = rest.trim_start();
        let end = rest.find(|ch: char| !ch.is_ascii_digit());
        &rest[..end.unwrap_or(rest.len())]
    });
    match digits {
        Some(digits) => digits.parse().ok(),
        None => Some(VITE_PORT),
    }
}

// --- Java ---

fn is_class(name: &str) -> bool {
    let word = |part: &str| {
        !part.is_empty() && (part.chars()).all(|ch| ch.is_alphanumeric() || "_$".contains(ch))
    };
    name.split('.').all(word)
}

fn maven(folder: &Path, command: &str) -> Option<String> {
    if command.ends_with(" spring-boot:run") {
        return spring_class(folder);
    }
    if !command.ends_with(" compile exec:java") {
        return None;
    }
    let pom = read(folder.join("pom.xml"));
    let class = ["mainClass", "exec.mainClass"].iter().find_map(|tag| {
        let (_, rest) = pom.split_once(&format!("<{tag}>"))?;
        Some(rest.split('<').next()?.trim().to_owned())
    });
    class.filter(|class| is_class(class))
}

fn gradle(folder: &Path, command: &str) -> Option<String> {
    let builds = GRADLE_BUILD.map(|name| read(folder.join(name)));
    if command.ends_with(" bootRun") {
        // Se il plugin è solo in una sottocartella, è lei il modulo da avviare.
        let here = (builds.iter()).any(|build| build.contains("org.springframework.boot"));
        return here.then(|| spring_class(folder))?;
    }
    if !command.ends_with(" run") {
        return None;
    }
    // `mainClass = "it.prova.Main"`, `mainClass.set("…")` o il vecchio `mainClassName`.
    let mut lines = builds.iter().flat_map(|build| build.lines());
    let line = lines.find(|line| line.trim_start().starts_with("mainClass"))?;
    let class = line.split(['"', '\'']).nth(1)?;
    is_class(class).then(|| class.to_owned())
}

/// Il sorgente e la classe che avviano un'applicazione Spring Boot, in Java, Kotlin o Groovy.
pub fn spring_main(folder: &Path) -> Option<(PathBuf, String)> {
    let mut folders: VecDeque<_> = ["java", "kotlin", "groovy"]
        .map(|language| folder.join("src/main").join(language))
        .into();
    let mut left = MOST_FILES;
    while let Some(folder) = folders.pop_front() {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        let mut paths: Vec<_> = entries.map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                folders.push_back(path);
                continue;
            }
            left = left.checked_sub(1)?;
            let source = read(path.clone());
            let marked = (source.lines()).any(|line| line.starts_with("@SpringBootApplication"));
            if marked {
                let package = source.lines().find_map(|line| {
                    let name = line.trim().strip_prefix("package ")?;
                    Some(name.trim_end_matches(';').trim().to_owned())
                });
                let class = path.file_stem()?.to_str()?;
                let class = match package {
                    Some(package) => format!("{package}.{class}"),
                    None => class.to_owned(),
                };
                return is_class(&class).then_some((path, class));
            }
        }
    }
    None
}

/// Solo in Java: degli altri linguaggi il debugger non conosce i sorgenti.
fn spring_class(folder: &Path) -> Option<String> {
    let (path, class) = spring_main(folder)?;
    let java = path
        .extension()
        .is_some_and(|extension| extension == "java");
    java.then_some(class)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn debug(kind: &str, files: &[(&str, &str)], command: &str) -> Option<(String, String)> {
        let folder = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = folder.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let found = find(kind, folder.path(), command)?;
        Some((found.adapter, found.program))
    }

    fn some(adapter: &str, program: &str) -> Option<(String, String)> {
        Some((adapter.into(), program.into()))
    }

    #[test]
    fn spring_applications_are_found_in_the_sources() {
        let main = "package it.prova;\n\n@SpringBootApplication\npublic class Avvio {}\n";
        let other = "package it.prova;\nclass Altro {}\n";
        let files = [
            ("build.gradle", "id 'org.springframework.boot' version '4'"),
            ("src/main/java/it/prova/Altro.java", other),
            ("src/main/java/it/prova/Avvio.java", main),
        ];
        let expected = some(run::JAVA, "it.prova.Avvio");
        assert_eq!(debug("maven", &files, "./mvnw spring-boot:run"), expected);
        assert_eq!(debug("gradle", &files, "./gradlew bootRun"), expected);
        assert_eq!(debug("gradle", &files[1..], "./gradlew bootRun"), None);
        assert_eq!(debug("maven", &files, "./mvnw test"), None);
        assert_eq!(debug("maven", &files[..2], "./mvnw spring-boot:run"), None);
        let kotlin = [("src/main/kotlin/it/prova/Avvio.kt", main)];
        assert_eq!(debug("maven", &kotlin, "./mvnw spring-boot:run"), None);
    }

    #[test]
    fn the_main_class_comes_from_the_build() {
        let pom = "<configuration><mainClass> a.Main </mainClass></configuration>";
        let run = |build: &str| debug("gradle", &[("build.gradle", build)], "gradle run");
        assert_eq!(
            debug("maven", &[("pom.xml", pom)], "mvn compile exec:java"),
            some(run::JAVA, "a.Main")
        );
        assert_eq!(run("  mainClass = \"a.Main\""), some(run::JAVA, "a.Main"));
        assert_eq!(run("mainClassName = 'a.Main'"), some(run::JAVA, "a.Main"));
        assert_eq!(run("mainClass = nome"), None);
        assert_eq!(
            debug("java", &[], "java src/A.java"),
            some(run::JAVA, "src/A.java")
        );
        assert_eq!(debug("java", &[], "java 'a b/A.java'"), None);
    }

    #[test]
    fn scripts_and_pages() {
        let start = |script: &str, more: (&str, &str)| {
            let package = serde_json::json!({"scripts": {"dev": script}}).to_string();
            debug("node", &[("package.json", &package), more], "npm run dev")
        };
        let nothing = ("a", "");
        let page = |port: u16| some(run::BROWSER, &format!("http://localhost:{port}"));
        assert_eq!(
            start("node src/index.ts", nothing),
            some(run::NODE, "src/index.ts")
        );
        assert_eq!(start("node --watch a.js", nothing), None);
        assert_eq!(start("vite", nothing), page(5173));
        assert_eq!(start("vite --host --port 3000", nothing), page(3000));
        assert_eq!(start("vite --port=3000", nothing), page(3000));
        let configured = ("vite.config.ts", "server: { port: 8080 }");
        assert_eq!(start("vite", configured), page(8080));
        for other in ["vite build", "vite && x", "tsc -b && vite build", "x"] {
            assert_eq!(start(other, nothing), None, "{other}");
        }
    }

    #[test]
    fn python_files() {
        let found = |command| debug("python", &[], command);
        assert_eq!(found("uv run python main.py"), some(run::PYTHON, "main.py"));
        assert_eq!(found("python3 -m pytest"), None);
        assert_eq!(found("python3 manage.py runserver"), None);
    }
}
