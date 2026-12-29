//! Spring Initializr, il servizio che crea i progetti Spring Boot.
//!
//! Versioni, scelte e dipendenze vengono dai suoi metadati, nel formato descritto in
//! https://docs.spring.io/initializr/docs/current/reference/html/#metadata-format. Gli arrivano
//! solo i valori che si vedono nella finestra.

use std::{cmp::Ordering, fs, path::Path, time::Duration};

use developme_plugin_api::Process;
use serde_json::Value;

use crate::{
    archive::{self, Entry},
    creation::Control,
};

pub const SITE: &str = "https://start.spring.io";
const FORMAT: &str = "Accept: application/vnd.initializr.v2.3+json";
const LIMIT: Duration = Duration::from_secs(60);
const MOST_BYTES: u64 = 20 * 1024 * 1024;

/// Una delle scelte con un elenco di valori.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// Il nome del parametro.
    pub id: &'static str,
    /// Identificatore e nome da mostrare.
    pub values: Vec<(String, String)>,
    pub default: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Dependency {
    pub id: String,
    pub name: String,
    pub description: String,
    pub group: String,
    /// Le versioni di Spring Boot con cui funziona. Assente se vanno bene tutte.
    pub range: Option<Range>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Metadata {
    pub choices: Vec<Options>,
    /// Il gruppo proposto.
    pub group: String,
    pub dependencies: Vec<Dependency>,
}

/// I parametri con un elenco di valori, nell'ordine in cui si mostrano.
const CHOICES: [&str; 6] = [
    "type",
    "language",
    "bootVersion",
    "packaging",
    "javaVersion",
    "configurationFileFormat",
];
pub const BOOT: &str = "bootVersion";
pub const JAVA: &str = "javaVersion";

/// Un valore che può finire in un parametro o in un percorso.
fn is_plain(text: &str) -> bool {
    let plain = |ch: char| ch.is_ascii_alphanumeric() || "._-+:".contains(ch);
    !text.is_empty() && text.chars().all(plain)
}

impl Metadata {
    pub fn parse(json: &[u8]) -> Result<Self, String> {
        let wrong = || "la risposta non è quella attesa".to_owned();
        let answer: Value = serde_json::from_slice(json).map_err(|_| wrong())?;
        let list = |value: &Value| value["values"].as_array().cloned().unwrap_or_default();
        let text = |value: &Value| value.as_str().unwrap_or_default().trim().to_owned();
        let mut choices = Vec::new();
        for id in CHOICES {
            let mut values = Vec::new();
            for value in list(&answer[id]) {
                // Un tipo può produrre anche il solo file di compilazione.
                let is_file = id == "type" && value["tags"]["format"] != "project";
                let (key, name) = (text(&value["id"]), text(&value["name"]));
                if !is_file && is_plain(&key) {
                    values.push((key, name));
                }
            }
            if values.is_empty() {
                match id {
                    // Il formato della configurazione è nato dopo: un servizio può non averlo.
                    "configurationFileFormat" => continue,
                    _ => return Err(wrong()),
                }
            }
            let default = text(&answer[id]["default"]);
            choices.push(Options {
                id,
                default: (values.iter().position(|(id, _)| *id == default)).unwrap_or(0),
                values,
            });
        }
        let mut dependencies = Vec::new();
        for group in list(&answer["dependencies"]) {
            for value in list(&group) {
                let id = text(&value["id"]);
                if !is_plain(&id) {
                    continue;
                }
                let range = value["versionRange"].as_str();
                dependencies.push(Dependency {
                    id,
                    name: text(&value["name"]),
                    description: text(&value["description"]),
                    group: text(&group["name"]),
                    range: range.map(Range::parse),
                });
            }
        }
        Ok(Self {
            choices,
            group: Some(text(&answer["groupId"]["default"]))
                .filter(|group| is_plain(group))
                .unwrap_or_else(|| "com.example".into()),
            dependencies,
        })
    }
}

// --- Versioni ---

/// Numeri e qualificatore, come `4.2.0-RC1` o il vecchio `2.1.0.RELEASE`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Version {
    numbers: [u32; 3],
    /// Prova, candidata, istantanea, definitiva.
    stage: u8,
    step: u32,
}

impl Version {
    fn parse(text: &str) -> Self {
        let mut parts = text.trim().splitn(3, '.');
        let mut numbers = [0; 3];
        // `4.1.x` è l'ultima di quella serie.
        let number = |text: &str| text.parse().unwrap_or(u32::MAX);
        for place in &mut numbers[..2] {
            *place = parts.next().map_or(0, number);
        }
        let rest = parts.next().unwrap_or("0");
        let (patch, qualifier) = rest.split_once(['-', '.']).unwrap_or((rest, ""));
        numbers[2] = number(patch);
        let (stage, prefix) = match qualifier {
            "" | "RELEASE" => (3, qualifier),
            _ if qualifier.ends_with("SNAPSHOT") => (2, qualifier),
            _ if qualifier.starts_with("RC") => (1, "RC"),
            _ => (0, "M"),
        };
        let step = qualifier.strip_prefix(prefix).unwrap_or_default();
        Self {
            numbers,
            stage,
            step: step.parse().unwrap_or(0),
        }
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let key = |version: &Self| (version.numbers, version.stage, version.step);
        key(self).cmp(&key(other))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Un intervallo come `[4.0.0,4.2.0-M1)`: una parentesi quadra comprende l'estremo, una tonda lo
/// esclude. Una versione sola vale da lì in poi.
#[derive(Debug, Clone, PartialEq)]
pub struct Range {
    from: (String, bool),
    to: Option<(String, bool)>,
}

impl Range {
    fn parse(text: &str) -> Self {
        let text = text.trim();
        let inside = text.trim_matches(['[', ']', '(', ')']);
        let trimmed = |text: &str| text.trim().to_owned();
        match inside.split_once(',') {
            Some((from, to)) => Self {
                from: (trimmed(from), !text.starts_with('(')),
                to: Some((trimmed(to), text.ends_with(']'))),
            },
            None => Self {
                from: (trimmed(inside), true),
                to: None,
            },
        }
    }

    pub fn contains(&self, version: &str) -> bool {
        let version = Version::parse(version);
        let above = match (version.cmp(&Version::parse(&self.from.0)), self.from.1) {
            (Ordering::Equal, included) => included,
            (order, _) => order == Ordering::Greater,
        };
        let below = self.to.as_ref().is_none_or(|(to, included)| {
            match (version.cmp(&Version::parse(to)), included) {
                (Ordering::Equal, included) => *included,
                (order, _) => order == Ordering::Less,
            }
        });
        above && below
    }

    /// Per esempio "da 4.0.0 a prima di 4.2.0-M1".
    pub fn describe(&self) -> String {
        let (from, included) = &self.from;
        let from = match included {
            true => format!("da {from}"),
            false => format!("dopo {from}"),
        };
        match &self.to {
            None => format!("{from} in poi"),
            Some((to, true)) => format!("{from} a {to}"),
            Some((to, false)) => format!("{from} a prima di {to}"),
        }
    }
}

impl Dependency {
    pub fn is_compatible(&self, boot: &str) -> bool {
        self.range.as_ref().is_none_or(|range| range.contains(boot))
    }
}

// --- Nomi ---

const JAVA_WORDS: &str = " abstract assert boolean break byte case catch char class const continue \
    default do double else enum extends false final finally float for goto if implements import \
    instanceof int interface long native new null package private protected public return short \
    static strictfp super switch synchronized this throw throws transient true try void volatile \
    while ";

fn is_word(text: &str) -> bool {
    JAVA_WORDS.contains(&format!(" {text} "))
}

/// Il package che risulta da gruppo e artefatto.
pub fn package_of(group: &str, artifact: &str) -> String {
    let whole = format!("{group}.{artifact}");
    let parts = whole.split('.').filter(|part| !part.is_empty());
    let parts = parts.map(|part| {
        let allowed = |ch: char| ch.is_ascii_alphanumeric() || ch == '_';
        let part = part.replace(|ch| !allowed(ch), "_");
        match part.starts_with(|ch: char| ch.is_ascii_digit()) || is_word(&part) {
            true => format!("_{part}"),
            false => part,
        }
    });
    parts.collect::<Vec<_>>().join(".")
}

/// Il servizio, davanti a un nome sbagliato, ne userebbe un altro senza dirlo.
pub fn check_names(group: &str, artifact: &str, package: &str) -> Result<(), String> {
    let plain = |ch: char| ch.is_ascii_alphanumeric() || "_-".contains(ch);
    let coordinate = |text: &str| {
        let mut parts = text.split('.');
        parts.all(|part| !part.is_empty() && part.chars().all(plain))
    };
    if !coordinate(group) {
        return Err(
            "Il gruppo può contenere lettere, cifre, punti, - e _, come com.example".into(),
        );
    }
    if !coordinate(artifact) {
        return Err("L'artefatto può contenere lettere, cifre, punti, - e _, come demo".into());
    }
    let identifier = |part: &str| {
        !part.is_empty()
            && !part.starts_with(|ch: char| ch.is_ascii_digit())
            && part
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            && !is_word(part)
            && part != "_"
    };
    match package.split('.').all(identifier) {
        true => Ok(()),
        false => Err(format!(
            "«{package}» non è un package di Java valido, come com.example.demo"
        )),
    }
}

// --- Richieste ---

fn curl(output: &Path, arguments: &[&str], url: &str) -> Process {
    let agent = concat!("fucina/", env!("CARGO_PKG_VERSION"));
    let limit = MOST_BYTES.to_string();
    let output = output.display().to_string();
    // Nei test il servizio è un programma su questo computer.
    let schemes = if cfg!(test) { "=http,https" } else { "=https" };
    let common = [
        "--silent",
        "--show-error",
        "--location",
        "--max-redirs",
        "5",
        "--proto",
        schemes,
        "--connect-timeout",
        "15",
        "--max-time",
        "55",
        "--max-filesize",
        &limit,
        "--user-agent",
        agent,
        "--output",
        &output,
        "--write-out",
        "%{http_code}",
    ];
    let all = common.iter().chain(arguments).chain([&url]);
    Process {
        program: "curl".into(),
        arguments: all.map(|&text| text.to_owned()).collect(),
        directory: std::env::temp_dir(),
        ..Process::default()
    }
}

/// Chiede `path` al servizio e ne restituisce la risposta. `file` è un nome libero.
fn ask(
    control: &Control,
    site: &str,
    path: &str,
    arguments: &[&str],
    file: &Path,
) -> Result<Vec<u8>, String> {
    let name = site.split("://").last().unwrap_or(site);
    let process = curl(file, arguments, &format!("{site}{path}"));
    let (success, log) = control.run(&process, LIMIT)?;
    if !success {
        let reason = log.trim().trim_start_matches("000").trim();
        return Err(format!(
            "{name} non risponde. Controlla la rete e riprova ({reason})"
        ));
    }
    let size = fs::metadata(file).map(|found| found.len()).unwrap_or(0);
    if size > MOST_BYTES {
        return Err(format!("la risposta di {name} è troppo grande"));
    }
    let answer = fs::read(file).unwrap_or_default();
    // Prima possono esserci degli avvisi.
    let code = log.trim();
    let code = &code[code.len() - code.len().min(3)..];
    if code == "200" {
        return Ok(answer);
    }
    // Quando rifiuta una richiesta ne spiega il motivo.
    let answer: Value = serde_json::from_slice(&answer).unwrap_or_default();
    let reason = answer["message"].as_str().unwrap_or_default();
    let reason: String = reason
        .chars()
        .filter(|ch| !ch.is_control())
        .take(300)
        .collect();
    Err(match reason.is_empty() {
        true => format!("{name} ha risposto con l'errore {code}. Riprova più tardi"),
        false => format!("{name} ha rifiutato la richiesta: {reason}"),
    })
}

pub fn metadata(control: &Control, site: &str) -> Result<Metadata, String> {
    let work = control
        .folder(&std::env::temp_dir())
        .map_err(|error| error.to_string())?;
    let file = work.path.join("metadati.json");
    let answer = ask(control, site, "/", &["--header", FORMAT], &file)?;
    let name = site.split("://").last().unwrap_or(site);
    Metadata::parse(&answer).map_err(|error| format!("{name}: {error}"))
}

/// Il progetto con questi parametri. `file` è un nome libero.
pub fn project(
    control: &Control,
    site: &str,
    parameters: &[(&str, String)],
    file: &Path,
) -> Result<Vec<Entry>, String> {
    let mut arguments = vec!["--get".to_owned()];
    for (name, value) in parameters {
        // Il nome davanti all'uguale fa di ciò che segue un testo, mai il nome di un file.
        arguments.extend(["--data-urlencode".into(), format!("{name}={value}")]);
    }
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    let answer = ask(control, site, "/starter.tgz", &arguments, file)?;
    fs::remove_file(file).ok();
    let entries = archive::read(&answer)?;
    match entries.is_empty() {
        true => Err("l'archivio è vuoto".into()),
        false => Ok(entries),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Una risposta vera, ridotta a poche dipendenze.
    pub const SAVED: &str = include_str!("../assets/test/initializr.json");

    #[test]
    fn choices_and_dependencies_come_from_the_answer() {
        let found = Metadata::parse(SAVED.as_bytes()).unwrap();
        let choice = |id: &str| found.choices.iter().find(|choice| choice.id == id).unwrap();
        let ids = |id: &str| -> Vec<&str> {
            let values = choice(id).values.iter();
            values.map(|(id, _)| id.as_str()).collect()
        };
        assert_eq!(
            ids("type"),
            ["gradle-project", "gradle-project-kotlin", "maven-project"],
            "solo i progetti interi"
        );
        assert_eq!(ids("language"), ["java", "kotlin", "groovy"]);
        let boot = choice(BOOT);
        assert_eq!(boot.values[boot.default].0, "4.2.1");
        assert_eq!(found.group, "com.example");
        let web = &found.dependencies[1];
        assert_eq!((web.id.as_str(), web.group.as_str()), ("web", "Web"));
        assert!(web.is_compatible("4.0.11"));
    }

    #[test]
    fn unexpected_answers_are_refused() {
        for json in ["", "<html>", "[]", "{}", r#"{"type": {"values": "x"}}"#] {
            assert!(Metadata::parse(json.as_bytes()).is_err(), "{json}");
        }
        // Un identificatore che cambierebbe la richiesta si salta.
        let strange = SAVED.replace(r#""id": "web""#, r#""id": "web,security&x=1""#);
        let found = Metadata::parse(strange.as_bytes()).unwrap();
        assert!(
            !found
                .dependencies
                .iter()
                .any(|one| one.name == "Spring Web")
        );
    }

    #[test]
    fn versions_have_the_order_of_spring() {
        let ordered = [
            "2.1.0.RELEASE",
            "4.1.9",
            "4.2.0-M1",
            "4.2.0-M2",
            "4.2.0-RC1",
            "4.2.0-SNAPSHOT",
            "4.2.0",
            "4.2.2-SNAPSHOT",
            "4.2.x",
            "4.10.0",
        ];
        for pair in ordered.windows(2) {
            assert!(
                Version::parse(pair[0]) < Version::parse(pair[1]),
                "{pair:?}"
            );
        }
    }

    #[test]
    fn ranges_include_only_some_versions() {
        for (range, inside, outside) in [
            (
                "[4.0.0,4.2.0-M1)",
                ["4.0.0", "4.1.4"],
                ["3.9.9", "4.2.0-M1"],
            ),
            ("(4.0.0,4.1.4]", ["4.0.1", "4.1.4"], ["4.0.0", "4.1.5"]),
            ("4.1.0-M3", ["4.1.0-M3", "9.0.0"], ["4.1.0-M2", "4.0.11"]),
        ] {
            let range = Range::parse(range);
            for version in inside {
                assert!(range.contains(version), "{range:?} {version}");
            }
            for version in outside {
                assert!(!range.contains(version), "{range:?} {version}");
            }
        }
        let range = Range::parse("[4.0.0,4.2.0-M1)").describe();
        assert_eq!(range, "da 4.0.0 a prima di 4.2.0-M1");
    }

    #[test]
    fn names_are_valid_for_java() {
        assert_eq!(
            package_of("com.example", "mio-negozio"),
            "com.example.mio_negozio"
        );
        assert_eq!(package_of("it.new", "3d"), "it._new._3d");
        assert!(check_names("com.example", "mio-negozio", "com.example.mio_negozio").is_ok());
        for (group, artifact, package) in [
            ("", "a", "a"),
            ("com..x", "a", "a"),
            ("com.example", "a b", "a"),
            ("com.example", "a&b=c", "a"),
            ("com.example", "a", "com.new.a"),
            ("com.example", "a", "com.3d"),
            ("com.example", "a", ""),
        ] {
            assert!(check_names(group, artifact, package).is_err());
        }
    }
}
