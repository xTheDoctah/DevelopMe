//! Formattatori di codice: programmi già installati, che ricevono il testo dall'ingresso
//! standard e non toccano il file. Non si scarica e non si installa nulla.

use std::{
    env, fs,
    ops::Range,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use developme_core::TextEdit;
use developme_plugin_api::Process;
use similar::{ChangeTag, TextDiff};

use crate::{
    process::{self, Limited},
    sdk::Sdks,
};

/// Oltre, il confronto diventa meno preciso ma resta giusto.
const DIFF_LIMIT: Duration = Duration::from_millis(500);

pub struct Request {
    pub path: PathBuf,
    /// La cartella del progetto o, se il file è altrove, la sua.
    pub root: PathBuf,
    pub text: String,
    /// Formatta solo questa parte.
    pub selection: Option<Range<usize>>,
    pub sdks: Sdks,
    /// Dove cercare i programmi, dopo il progetto.
    pub folders: Vec<PathBuf>,
    /// Oltre, il programma si ferma.
    pub time_limit: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// Per questo tipo di file non c'è un formattatore.
    Unsupported,
    Failed(String),
}

impl From<String> for Failure {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tool {
    Rustfmt,
    Prettier,
    Ruff,
    Black,
    Gofmt,
    ClangFormat,
    GoogleJavaFormat,
    Shfmt,
}

impl Tool {
    fn program(self) -> &'static str {
        match self {
            Self::Rustfmt => "rustfmt",
            Self::Prettier => "prettier",
            Self::Ruff => "ruff",
            Self::Black => "black",
            Self::Gofmt => "gofmt",
            Self::ClangFormat => "clang-format",
            Self::GoogleJavaFormat => "google-java-format",
            Self::Shfmt => "shfmt",
        }
    }
}

fn extension(path: &Path) -> String {
    let extension = path.extension().unwrap_or_default();
    extension.to_string_lossy().to_lowercase()
}

/// I formattatori adatti a un file, in ordine di preferenza.
fn tools(path: &Path, root: &Path) -> Vec<Tool> {
    match extension(path).as_str() {
        "rs" => vec![Tool::Rustfmt],
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" | "html" | "htm" | "vue"
        | "css" | "scss" | "less" | "yaml" | "yml" | "md" | "markdown" | "json" | "jsonc"
        | "json5" => {
            vec![Tool::Prettier]
        }
        "py" | "pyi" => python(path, root),
        "go" => vec![Tool::Gofmt],
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => vec![Tool::ClangFormat],
        "java" => vec![Tool::GoogleJavaFormat],
        "sh" | "bash" => vec![Tool::Shfmt],
        _ => Vec::new(),
    }
}

/// Le cartelle dal file alla radice del progetto.
fn folders<'a>(path: &'a Path, root: &'a Path) -> impl Iterator<Item = &'a Path> {
    let parents = path.ancestors().skip(1);
    parents.take_while(move |folder| folder.starts_with(root))
}

/// Quello configurato dal progetto; se non ne sceglie uno, il primo installato.
fn python(path: &Path, root: &Path) -> Vec<Tool> {
    for folder in folders(path, root) {
        if folder.join("ruff.toml").exists() || folder.join(".ruff.toml").exists() {
            return vec![Tool::Ruff];
        }
        let project = fs::read_to_string(folder.join("pyproject.toml")).unwrap_or_default();
        let has = |section: &str| project.lines().any(|line| line.trim().starts_with(section));
        // Molti usano ruff solo per i controlli e black per la forma.
        if has("[tool.black]") {
            return vec![Tool::Black];
        }
        if has("[tool.ruff") {
            return vec![Tool::Ruff];
        }
    }
    vec![Tool::Ruff, Tool::Black]
}

/// Dove stanno i programmi. Un'app avviata dal menu non vede il `PATH` della shell.
pub fn system_folders() -> Vec<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let mut folders: Vec<_> = env::split_paths(&path).collect();
    if let Some(home) = env::home_dir() {
        let usual = [
            ".cargo/bin",
            ".local/bin",
            "go/bin",
            ".local/go/bin",
            ".npm-global/bin",
        ];
        folders.extend(usual.map(|at| home.join(at)));
    }
    if let Some(roaming) = env::var_os("APPDATA") {
        folders.push(PathBuf::from(roaming).join("npm"));
    }
    if cfg!(unix) {
        let usual = ["/usr/local/bin", "/usr/local/go/bin", "/opt/homebrew/bin"];
        folders.extend(usual.map(PathBuf::from));
    }
    folders
}

/// Prima la versione del progetto, poi quella di sistema.
fn find(tool: Tool, request: &Request, path: Option<&str>) -> Option<PathBuf> {
    let inside: &[&str] = match tool {
        Tool::Prettier => &["node_modules/.bin"],
        Tool::Ruff | Tool::Black if cfg!(windows) => &[".venv/Scripts", "venv/Scripts"],
        Tool::Ruff | Tool::Black => &[".venv/bin", "venv/bin"],
        _ => &[],
    };
    let project = folders(&request.path, &request.root)
        .flat_map(|folder| inside.iter().map(move |inside| folder.join(inside)));
    let node = path.map(|path| env::split_paths(path).collect::<Vec<_>>());
    let system = node.unwrap_or_default().into_iter();
    let suffixes: &[&str] = match cfg!(windows) {
        true => &[".exe", ".cmd", ".bat"],
        false => &[""],
    };
    project
        .chain(system)
        .chain(request.folders.iter().cloned())
        .flat_map(|folder| {
            let names = suffixes
                .iter()
                .map(|suffix| format!("{}{suffix}", tool.program()));
            names.map(move |name| folder.join(name))
        })
        .find(|program| program.is_absolute() && program.is_file())
}

/// Va chiamata in background.
pub fn format(request: &Request) -> Result<String, Failure> {
    let tools = tools(&request.path, &request.root);
    if tools.is_empty() {
        return Err(Failure::Unsupported);
    }
    if request.text.trim().is_empty() {
        return Ok(request.text.clone());
    }
    // I formattatori danno a tutto il file un solo tipo di fine riga.
    if request.selection.is_some() && request.text.contains("\r\n") {
        return Err(not_a_part("con fine riga di tipi diversi l'editor"));
    }
    let directory = request.path.parent().unwrap_or(&request.root);
    for tool in &tools {
        // Prettier e google-java-format girano sulla versione di Node o Java del progetto.
        let needs = match tool {
            Tool::Prettier => Some("node"),
            Tool::GoogleJavaFormat => Some("java"),
            _ => None,
        };
        let environment = needs.map_or(Ok(Vec::new()), |needs| {
            (request.sdks).environment(&request.root, directory, needs)
        });
        let path = (environment.iter().flatten()).find(|(name, _)| name == "PATH");
        let Some(program) = find(*tool, request, path.map(|(_, path)| path.as_str())) else {
            continue;
        };
        let environment = environment.map_err(|missing| {
            format!(
                "{} chiede {} {}, che non è installato",
                missing.file,
                missing.kind.title(),
                missing.version
            )
        })?;
        return run(*tool, &program, environment, request);
    }
    if extension(&request.path) == "json" {
        if request.selection.is_some() {
            return Err(not_a_part("senza Prettier l'editor"));
        }
        return json(&request.text);
    }
    let names: Vec<_> = tools.iter().map(|tool| tool.program()).collect();
    Err(Failure::Failed(format!(
        "serve {}, che non è installato",
        names.join(" o ")
    )))
}

fn not_a_part(who: &str) -> Failure {
    Failure::Failed(format!(
        "{who} non può formattare solo la selezione: toglila per formattare tutto il file"
    ))
}

/// Riga e colonna a partire da 1, in caratteri.
fn position(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset];
    let start = before.rfind('\n').map_or(0, |at| at + 1);
    (
        before.matches('\n').count() + 1,
        before[start..].chars().count() + 1,
    )
}

/// La prima e l'ultima riga toccate dalla selezione, a partire da 1.
fn selected_lines(text: &str, range: &Range<usize>) -> (usize, usize) {
    let first = position(text, range.start).0;
    let last = match position(text, range.end) {
        (line, 1) if line > first => line - 1,
        (line, _) => line,
    };
    (first, last)
}

/// Gli argomenti di ogni programma per leggere dall'ingresso e scrivere sull'uscita.
fn arguments(tool: Tool, request: &Request) -> Result<Vec<String>, Failure> {
    let path = request.path.display().to_string();
    let text = &request.text;
    let selection = request.selection.as_ref();
    let lines = selection.map(|range| selected_lines(text, range));
    let mut arguments: Vec<String> = Vec::new();
    match tool {
        Tool::Rustfmt => {
            let edition = edition(&request.path);
            arguments.extend(edition.map(|edition| format!("--edition={edition}")));
        }
        Tool::Prettier => {
            arguments.extend(["--stdin-filepath".into(), path]);
            // Per gli altri linguaggi Prettier ignora l'intervallo in silenzio.
            let ranges = [
                "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "json", "jsonc", "json5",
            ];
            if let Some(range) = selection
                && ranges.contains(&extension(&request.path).as_str())
            {
                let units = |offset: usize| text[..offset].encode_utf16().count();
                arguments.push(format!("--range-start={}", units(range.start)));
                arguments.push(format!("--range-end={}", units(range.end)));
                return Ok(arguments);
            }
        }
        Tool::Ruff => {
            arguments.extend(["format".into(), "--stdin-filename".into(), path]);
            if let Some(range) = selection {
                let ((from, column), (to, end)) =
                    (position(text, range.start), position(text, range.end));
                arguments.push(format!("--range={from}:{column}-{to}:{end}"));
            }
            arguments.push("-".into());
            return Ok(arguments);
        }
        Tool::Black => {
            arguments.extend(["--quiet".into(), "--stdin-filename".into(), path]);
            if let Some((first, last)) = lines {
                arguments.push(format!("--line-ranges={first}-{last}"));
            }
            arguments.push("-".into());
            return Ok(arguments);
        }
        Tool::Gofmt => {}
        Tool::ClangFormat => {
            arguments.push(format!("--assume-filename={path}"));
            arguments.extend(lines.map(|(first, last)| format!("--lines={first}:{last}")));
            return Ok(arguments);
        }
        Tool::GoogleJavaFormat => {
            if let Some((first, last)) = lines {
                arguments.extend(["--lines".into(), format!("{first}:{last}")]);
                // Questi ritocchi varrebbero anche fuori dalla selezione.
                let skipped = [
                    "sorting-imports",
                    "removing-unused-imports",
                    "reflowing-long-strings",
                ];
                arguments.extend(skipped.map(|what| format!("--skip-{what}")));
            }
            arguments.push("-".into());
            return Ok(arguments);
        }
        Tool::Shfmt => arguments.extend(["--filename".into(), path]),
    }
    match selection {
        Some(_) => Err(not_a_part(tool.program())),
        None => Ok(arguments),
    }
}

fn run(
    tool: Tool,
    program: &Path,
    mut environment: Vec<(String, String)>,
    request: &Request,
) -> Result<String, Failure> {
    if tool == Tool::Rustfmt {
        // Quello di rustup, altrimenti, scaricherebbe la versione chiesta dal progetto.
        environment.push(("RUSTUP_AUTO_INSTALL".into(), "0".into()));
    }
    // Prettier è uno script che cerca `node`, google-java-format `java`.
    let path = match environment.iter().position(|(name, _)| name == "PATH") {
        Some(at) => environment.remove(at).1.into(),
        None => env::var_os("PATH").unwrap_or_default(),
    };
    let path = env::split_paths(&path).chain(request.folders.iter().cloned());
    if let Ok(path) = env::join_paths(path) {
        environment.push(("PATH".into(), path.to_string_lossy().into_owned()));
    }
    let process = Process {
        program: program.display().to_string(),
        arguments: arguments(tool, request)?,
        // Prettier cerca `.prettierignore` nella cartella da cui parte; gli altri cercano la
        // configurazione da quella del file in su.
        directory: match tool {
            Tool::Prettier => folders(&request.path, &request.root)
                .find(|folder| folder.join(".prettierignore").exists())
                .unwrap_or(&request.root)
                .to_owned(),
            _ => (request.path.parent()).map_or_else(|| request.root.clone(), Path::to_owned),
        },
        environment,
        input: request.text.clone(),
        ..Process::default()
    };
    let name = tool.program();
    match process::run_for(&process, request.time_limit) {
        Err(error) => Err(Failure::Failed(format!("{name}: {error}"))),
        Ok(Limited::TimedOut) => Err(Failure::Failed(format!(
            "{name} non ha finito in {} secondi",
            request.time_limit.as_secs()
        ))),
        Ok(Limited::Finished {
            success: false,
            stderr,
            ..
        }) => Err(Failure::Failed(format!("{name}: {}", summary(&stderr)))),
        Ok(Limited::Finished { stdout, .. }) => {
            let text = String::from_utf8(stdout)
                .map_err(|_| format!("{name} non ha restituito testo UTF-8"))?;
            if text.trim().is_empty() && !request.text.trim().is_empty() {
                return Err(Failure::Failed(format!(
                    "{name} ha restituito un testo vuoto"
                )));
            }
            // Il tipo di fine riga lo conserva il documento.
            Ok(text.replace("\r\n", "\n"))
        }
    }
}

/// L'inizio di un errore, su una riga sola.
fn summary(stderr: &str) -> String {
    const LONGEST: usize = 300;
    let lines = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let mut text = lines.take(3).collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return "è uscito con un errore senza spiegarlo".into();
    }
    if text.len() > LONGEST {
        text.truncate(text.floor_char_boundary(LONGEST));
        text.push('…');
    }
    text
}

/// L'edizione del pacchetto a cui appartiene il file, come la capisce Cargo. `None` se
/// conviene lasciarla decidere a `rustfmt.toml`.
fn edition(path: &Path) -> Option<String> {
    /// Il valore di `edition` in una sezione, e se rimanda al workspace.
    fn read(toml: &str, wanted: &str) -> Option<(String, bool)> {
        let mut section = "";
        for line in toml.lines().map(str::trim) {
            if line.starts_with('[') {
                section = line;
            } else if section == wanted
                && let Some((key, value)) = line.split_once('=')
            {
                let value = value.split('#').next().unwrap_or("").trim();
                match key.trim() {
                    "edition" if value.starts_with('{') => return Some((String::new(), true)),
                    "edition" => return Some((value.trim_matches(['"', '\'']).into(), false)),
                    "edition.workspace" => return Some((String::new(), true)),
                    _ => {}
                }
            }
        }
        None
    }
    let mut inherited = false;
    for folder in path.ancestors().skip(1) {
        let Ok(toml) = fs::read_to_string(folder.join("Cargo.toml")) else {
            continue;
        };
        if !inherited {
            match read(&toml, "[package]") {
                Some((_, true)) => inherited = true,
                Some((edition, false)) => return Some(edition),
                // Per Cargo un pacchetto che non la dice è del 2015.
                None if toml.lines().any(|line| line.trim() == "[package]") => {
                    return Some("2015".into());
                }
                None => {}
            }
        }
        if inherited && let Some((edition, _)) = read(&toml, "[workspace.package]") {
            return Some(edition);
        }
    }
    let configured = path.ancestors().skip(1).find_map(|folder| {
        let names = ["rustfmt.toml", ".rustfmt.toml"];
        names
            .iter()
            .find_map(|name| fs::read_to_string(folder.join(name)).ok())
    });
    let decides = |toml: String| toml.lines().any(|line| line.trim().starts_with("edition"));
    (!configured.is_some_and(decides)).then(|| "2024".into())
}

/// Rientra un JSON senza interpretarne i valori: ordine delle chiavi, numeri e testi restano
/// scritti come sono.
fn json(text: &str) -> Result<String, Failure> {
    serde_json::from_str::<serde::de::IgnoredAny>(text)
        .map_err(|error| format!("JSON non valido: {error}"))?;
    let indented = text
        .lines()
        .find(|line| line.starts_with([' ', '\t']) && !line.trim().is_empty());
    let indent = indented.map_or("  ", |line| &line[..line.len() - line.trim_start().len()]);
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0;
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.push_str(&indent.repeat(depth));
    };
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                out.push(ch);
                while let Some(ch) = chars.next() {
                    out.push(ch);
                    match ch {
                        '"' => break,
                        '\\' => out.extend(chars.next()),
                        _ => {}
                    }
                }
            }
            '{' | '[' => {
                out.push(ch);
                while chars.next_if(|ch| ch.is_ascii_whitespace()).is_some() {}
                if let Some(end) = chars.next_if(|ch| matches!(ch, '}' | ']')) {
                    out.push(end);
                } else {
                    depth += 1;
                    newline(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth -= 1;
                newline(&mut out, depth);
                out.push(ch);
            }
            ',' => {
                out.push(ch);
                newline(&mut out, depth);
            }
            ':' => out.push_str(": "),
            ch if ch.is_ascii_whitespace() => {}
            ch => out.push(ch),
        }
    }
    out.push('\n');
    Ok(out)
}

/// Le parti diverse di due testi, in byte.
fn differences(diff: &TextDiff<'_, '_, str>) -> Vec<(Range<usize>, Range<usize>)> {
    let mut found: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    let (mut old, mut new) = (0, 0);
    for change in diff.iter_all_changes() {
        let start = (old, new);
        let length = change.value().len();
        if change.tag() != ChangeTag::Insert {
            old += length;
        }
        if change.tag() != ChangeTag::Delete {
            new += length;
        }
        if change.tag() == ChangeTag::Equal {
            continue;
        }
        match found.last_mut() {
            Some(last) if (last.0.end, last.1.end) == start => {
                last.0.end = old;
                last.1.end = new;
            }
            _ => found.push((start.0..old, start.1..new)),
        }
    }
    found
}

/// Le modifiche per passare da `old` a `new`. Lasciano stare tutto il resto, anche dentro
/// una riga: il cursore resta attaccato al suo testo.
pub fn edits(old: &str, new: &str) -> Vec<TextEdit> {
    let mut diff = TextDiff::configure();
    diff.deadline(Instant::now() + DIFF_LIMIT);
    let mut edits = Vec::new();
    for (before, after) in differences(&diff.diff_lines(old, new)) {
        let words = diff.diff_unicode_words(&old[before.clone()], &new[after.clone()]);
        for (removed, added) in differences(&words) {
            edits.push(TextEdit {
                range: before.start + removed.start..before.start + removed.end,
                text: new[after.start + added.start..after.start + added.end].to_owned(),
            });
        }
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;
    use developme_core::Document;

    fn request(path: PathBuf, text: &str) -> Request {
        Request {
            root: path.parent().unwrap().to_owned(),
            path,
            text: text.into(),
            selection: None,
            sdks: Sdks::system(),
            folders: Vec::new(),
            time_limit: Duration::from_secs(20),
        }
    }

    #[test]
    fn edits_rebuild_the_new_text() {
        let texts = [
            "",
            "\n",
            "a",
            "a\n",
            "a\nb\nc",
            "  a\nb\n\nc\n",
            "b\nc\n",
            "è\n\tà\nfine",
            "a\nx\ny\nc\nd",
            "\n\na",
        ];
        for old in texts {
            for new in texts {
                let mut document = Document::new(old);
                document.apply_edits(edits(old, new)).unwrap();
                assert_eq!(document.text(), new, "{old:?} -> {new:?}");
            }
        }
        // Una riga spezzata in più righe: cambiano solo gli spazi.
        let changed = edits(
            "fn a() { uno(); due(); }\n",
            "fn a() {\n    uno();\n    due();\n}\n",
        );
        assert_eq!(changed.len(), 3);
        // Cambia solo il rientro.
        let changed = edits("f\nlet a = 1;\n", "f\n    let a = 1;\n");
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].range, 2..2);
        assert_eq!(changed[0].text, "    ");
    }

    #[test]
    fn json_keeps_order_numbers_and_text() {
        let source = r#"{"z":1.0e+5,"a":[],"a":[1, {"x" : {} }],"t":"\u00e8 {,:\" \\"}"#;
        let expected = r#"{
  "z": 1.0e+5,
  "a": [],
  "a": [
    1,
    {
      "x": {}
    }
  ],
  "t": "\u00e8 {,:\" \\"
}
"#;
        let formatted = json(source).unwrap();
        assert_eq!(formatted, expected);
        assert_eq!(json(&formatted).unwrap(), formatted);
        // Resta il rientro già in uso.
        assert_eq!(json("[\n\t1]").unwrap(), "[\n\t1\n]\n");
        assert!(json("{\"a\": 1, // nota\n}").is_err());
    }

    #[test]
    fn edition_comes_from_the_package_or_the_workspace() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let file = root.join("crates/a/src/lib.rs");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let write = |path: &str, text: &str| fs::write(root.join(path), text).unwrap();
        write(
            "Cargo.toml",
            "[workspace.package]\nedition = \"2021\" # nota\n",
        );
        write(
            "crates/a/Cargo.toml",
            "[package]\nedition.workspace = true\n",
        );
        assert_eq!(edition(&file).unwrap(), "2021");
        write("crates/a/Cargo.toml", "[package]\nedition = '2018'\n");
        assert_eq!(edition(&file).unwrap(), "2018");
        write(
            "crates/a/Cargo.toml",
            "[package]\nname = \"a\"\n[lib]\nedition = \"2024\"\n",
        );
        assert_eq!(edition(&file).unwrap(), "2015");

        let alone = root.join("solo/a.rs");
        fs::create_dir(root.join("solo")).unwrap();
        assert_eq!(edition(&alone).unwrap(), "2024");
        write("solo/rustfmt.toml", "edition = \"2018\"\n");
        assert_eq!(edition(&alone), None);
    }

    #[test]
    fn selections_are_passed_only_to_who_understands_them() {
        let with = |name: &str, tool| {
            let mut request = request(PathBuf::from("/p").join(name), "uno\nè due\ntre\n");
            // "due" e l'a capo.
            request.selection = Some(7..11);
            arguments(tool, &request).map(|arguments| arguments.join(" "))
        };
        for (name, tool, expected) in [
            ("a.ts", Tool::Prettier, "--range-start=6 --range-end=10"),
            ("a.py", Tool::Black, "--line-ranges=2-2"),
            ("a.py", Tool::Ruff, "--range=2:3-3:1"),
            ("a.c", Tool::ClangFormat, "--lines=2:2"),
            ("A.java", Tool::GoogleJavaFormat, "--lines 2:2"),
        ] {
            assert!(with(name, tool).unwrap().contains(expected), "{name}");
        }
        for (name, tool) in [
            ("a.rs", Tool::Rustfmt),
            ("a.css", Tool::Prettier),
            ("a.go", Tool::Gofmt),
            ("a.sh", Tool::Shfmt),
        ] {
            let Err(Failure::Failed(error)) = with(name, tool) else {
                panic!("{name}");
            };
            assert!(error.contains("solo la selezione"));
        }
    }

    #[test]
    fn the_project_chooses_the_python_formatter() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.py");
        assert_eq!(python(&file, folder.path()), [Tool::Ruff, Tool::Black]);
        let toml = folder.path().join("pyproject.toml");
        fs::write(&toml, "[tool.ruff.lint]\n").unwrap();
        assert_eq!(python(&file, folder.path()), [Tool::Ruff]);
        fs::write(&toml, "[tool.ruff.lint]\n[tool.black]\n").unwrap();
        assert_eq!(python(&file, folder.path()), [Tool::Black]);
    }

    #[test]
    fn missing_programs_are_named() {
        let folder = tempfile::tempdir().unwrap();
        let ask = |name: &str| format(&request(folder.path().join(name), "x"));
        assert_eq!(ask("a.xyz"), Err(Failure::Unsupported));
        let missing = Failure::Failed("serve ruff o black, che non è installato".into());
        assert_eq!(ask("a.py"), Err(missing));
    }

    /// Con quelli veri, dove ci sono.
    #[test]
    fn installed_formatters_read_from_standard_input() {
        let folder = tempfile::tempdir().unwrap();
        for (tool, name, text, expected) in [
            (
                Tool::Rustfmt,
                "a.rs",
                "async fn a( ){}",
                "async fn a() {}\n",
            ),
            (
                Tool::Gofmt,
                "a.go",
                "package a\nvar  x=1\n",
                "package a\n\nvar x = 1\n",
            ),
        ] {
            let request = Request {
                folders: system_folders(),
                ..request(folder.path().join(name), text)
            };
            match find(tool, &request, None) {
                Some(_) => assert_eq!(format(&request).as_deref(), Ok(expected), "{name}"),
                None => eprintln!("{name}: programma assente, non provato"),
            }
        }
    }
}
