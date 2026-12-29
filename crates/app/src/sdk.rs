//! Le versioni di Node e di Java: quelle installate, quella voluta dal progetto e il
//! download delle altre. Node si installa con nvm, i JDK arrivano da Eclipse Temurin.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use developme_plugin_api::Process;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{js_debug, process, project::ProjectFile};

/// Usare ciò che c'è nel sistema, anche se un altro file del progetto chiede altro.
pub const SYSTEM: &str = "system";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Node,
    Java,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Node => "Node",
            Self::Java => "Java",
        }
    }

    /// Lo strumento di cui un comando ha bisogno, secondo la sua prima parola.
    fn of(command: &str) -> Option<Self> {
        let first = command.split_whitespace().next()?;
        let name = first.rsplit(['/', '\\']).next()?;
        match name.split('.').next()? {
            "node" | "npm" | "npx" | "pnpm" | "yarn" | "corepack" | "ng" | "tsc" | "tsx" => {
                Some(Self::Node)
            }
            "java" | "javac" | "jar" | "mvn" | "mvnw" | "gradle" | "gradlew" => Some(Self::Java),
            _ => None,
        }
    }

    fn program(self) -> String {
        let name = match self {
            Self::Node => "node",
            Self::Java => "java",
        };
        format!("{name}{}", env::consts::EXE_SUFFIX)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub version: String,
    /// Da dove viene, da mostrare all'utente.
    pub source: String,
    /// `JAVA_HOME`, o la cartella della versione di Node.
    pub home: PathBuf,
}

impl Installed {
    fn programs(&self, kind: Kind) -> PathBuf {
        match kind {
            // Su Windows Node non ha una cartella `bin`.
            Kind::Node if cfg!(windows) => self.home.clone(),
            _ => self.home.join("bin"),
        }
    }
}

/// Una versione chiesta dal progetto che non è installata.
#[derive(Debug, PartialEq)]
pub struct Missing {
    pub kind: Kind,
    pub version: String,
    pub file: &'static str,
}

/// Dove cercare. Nei test sono cartelle temporanee.
#[derive(Debug, Clone)]
pub struct Sdks {
    pub nvm: PathBuf,
    /// La prima è quella in cui si scaricano i nuovi.
    pub jdks: Vec<PathBuf>,
    /// Dove si scarica js-debug.
    pub js_debug: PathBuf,
}

pub fn numbers(version: &str) -> Vec<u64> {
    let parts = version.trim_start_matches('v').split(['.', '+', '_', '-']);
    parts.map_while(|part| part.parse().ok()).collect()
}

/// La parte che identifica una generazione: `8` anche per il vecchio `1.8.0`.
pub fn major(version: &str) -> Option<u64> {
    match numbers(version).as_slice() {
        [1, minor, ..] => Some(*minor),
        [major, ..] => Some(*major),
        [] => None,
    }
}

/// Un nome che può finire in un percorso o come argomento di un programma.
fn is_plain(name: &str) -> bool {
    let plain = |ch: char| ch.is_ascii_alphanumeric() || "._-+/*".contains(ch);
    !name.is_empty()
        && name.chars().all(plain)
        && !name.starts_with(['-', '/'])
        && !name.contains("..")
}

/// `20` trova la più recente delle 20. Con `lenient`, se manca la versione esatta va
/// bene un'altra della stessa generazione.
fn find(installed: &[Installed], version: &str, lenient: bool) -> Option<Installed> {
    let wanted = numbers(version);
    if wanted.is_empty() {
        return None;
    }
    let newest = |matches: &dyn Fn(&Installed) -> bool| {
        let found = installed.iter().filter(|sdk| matches(sdk));
        found.max_by_key(|sdk| numbers(&sdk.version)).cloned()
    };
    newest(&|sdk| numbers(&sdk.version).starts_with(&wanted))
        .or_else(|| lenient.then(|| newest(&|sdk| major(&sdk.version) == major(version)))?)
}

impl Sdks {
    pub fn system() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        let variable = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
        let nvm = match cfg!(windows) {
            true => variable("NVM_HOME").map(PathBuf::from),
            false => variable("NVM_DIR").map(PathBuf::from),
        };
        let mut jdks = Vec::new();
        if cfg!(target_os = "macos") {
            jdks.push(home.join("Library/Java/JavaVirtualMachines"));
            jdks.push("/Library/Java/JavaVirtualMachines".into());
        } else {
            // La stessa cartella di IntelliJ.
            jdks.push(home.join(".jdks"));
        }
        jdks.push(home.join(".sdkman/candidates/java"));
        if cfg!(windows) {
            if let Some(programs) = variable("ProgramFiles").map(PathBuf::from) {
                jdks.extend(
                    ["Java", "Eclipse Adoptium", "Microsoft", "Zulu"]
                        .map(|name| programs.join(name)),
                );
            }
        } else {
            jdks.push("/usr/lib/jvm".into());
        }
        Self {
            nvm: nvm.unwrap_or_else(|| home.join(".nvm")),
            jdks,
            js_debug: js_debug::folder(),
        }
    }

    pub fn has_nvm(&self) -> bool {
        let program = if cfg!(windows) { "nvm.exe" } else { "nvm.sh" };
        self.nvm.join(program).is_file()
    }

    /// Dalla più recente.
    pub fn installed(&self, kind: Kind) -> Vec<Installed> {
        let mut found = match kind {
            Kind::Node => self.nodes(),
            Kind::Java => self.javas(),
        };
        found.sort_by_key(|sdk| std::cmp::Reverse(numbers(&sdk.version)));
        found
    }

    fn nodes(&self) -> Vec<Installed> {
        let folder = match cfg!(windows) {
            true => self.nvm.clone(),
            false => self.nvm.join("versions/node"),
        };
        folders(&folder)
            .filter_map(|home| {
                let version = home.file_name()?.to_str()?.strip_prefix('v')?.to_owned();
                let sdk = Installed {
                    version,
                    source: "nvm".into(),
                    home,
                };
                let program = sdk.programs(Kind::Node).join(Kind::Node.program());
                program.is_file().then_some(sdk)
            })
            .collect()
    }

    fn javas(&self) -> Vec<Installed> {
        let mut found: Vec<Installed> = Vec::new();
        for folder in self.jdks.iter().flat_map(|folder| folders(folder)) {
            let inside = folder.join("Contents/Home");
            let home = if inside.is_dir() { inside } else { folder };
            // Senza il compilatore è solo un JRE. I collegamenti ripetono altre cartelle.
            let compiler = format!("bin/javac{}", env::consts::EXE_SUFFIX);
            let (true, Ok(real)) = (home.join(compiler).is_file(), fs::canonicalize(&home)) else {
                continue;
            };
            let known =
                |sdk: &Installed| fs::canonicalize(&sdk.home).is_ok_and(|home| home == real);
            if found.iter().any(known) {
                continue;
            }
            let release = fs::read_to_string(home.join("release")).unwrap_or_default();
            let field = |name: &str| {
                let value = release.lines().find_map(|line| line.strip_prefix(name))?;
                Some(value.strip_prefix('=')?.trim_matches('"').to_owned())
            };
            if let Some(version) = field("JAVA_VERSION") {
                found.push(Installed {
                    version,
                    source: field("IMPLEMENTOR").unwrap_or_default(),
                    home,
                });
            }
        }
        found
    }

    /// Segue gli alias di nvm, come `default` e `lts/*`, fino a una versione.
    fn node_alias(&self, name: &str) -> String {
        let mut name = name.to_owned();
        for _ in 0..5 {
            if !numbers(&name).is_empty() || !is_plain(&name) {
                break;
            }
            match fs::read_to_string(self.nvm.join("alias").join(&name)) {
                Ok(next) => name = next.trim().to_owned(),
                Err(_) => break,
            }
        }
        name
    }

    fn find_node(&self, version: &str, lenient: bool) -> Option<Installed> {
        let installed = self.installed(Kind::Node);
        match self.node_alias(version).as_str() {
            "node" | "stable" | "latest" => installed.into_iter().next(),
            version => find(&installed, version, lenient),
        }
    }

    /// Le variabili per eseguire `command`: `PATH` e, per Java, `JAVA_HOME`. Se il
    /// progetto non chiede nulla resta ciò che c'è nel sistema.
    pub fn environment(
        &self,
        root: &Path,
        directory: &Path,
        command: &str,
    ) -> Result<Vec<(String, String)>, Missing> {
        let file = ProjectFile::load(root).unwrap_or_default();
        let needed = Kind::of(command);
        let mut programs = Vec::new();
        let mut variables = Vec::new();
        for kind in [Kind::Node, Kind::Java] {
            let sdk = match wanted(kind, &file, root, directory) {
                Some((version, _)) if version == SYSTEM => None,
                Some((version, file)) => {
                    let lenient = file == crate::project::FILE || kind == Kind::Java;
                    let found = match kind {
                        Kind::Node => self.find_node(&version, lenient),
                        Kind::Java => find(&self.installed(kind), &version, lenient),
                    };
                    if found.is_none() && needed == Some(kind) {
                        return Err(Missing {
                            kind,
                            version,
                            file,
                        });
                    }
                    found
                }
                // Un'app avviata dal menu non vede il `PATH` della shell, e quindi nvm.
                None if needed == Some(kind) && !in_path(&kind.program()) => match kind {
                    Kind::Node => (self.find_node("default", true))
                        .or_else(|| self.installed(kind).into_iter().next()),
                    Kind::Java => self.installed(kind).into_iter().next(),
                },
                None => None,
            };
            if let Some(sdk) = sdk {
                programs.push(sdk.programs(kind));
                if kind == Kind::Java {
                    variables.push(("JAVA_HOME".into(), sdk.home.display().to_string()));
                }
            }
        }
        if !programs.is_empty() {
            let path = env::var_os("PATH").unwrap_or_default();
            programs.extend(env::split_paths(&path));
            if let Ok(path) = env::join_paths(programs) {
                variables.push(("PATH".into(), path.to_string_lossy().into_owned()));
            }
        }
        Ok(variables)
    }

    /// Installa una versione di Node, mostrando ciò che scrive nvm.
    pub fn install_node(&self, version: &str) -> Result<Process, String> {
        if !self.has_nvm() {
            return Err("nvm non è installato: le istruzioni sono su github.com/nvm-sh/nvm".into());
        }
        if !is_plain(version) {
            return Err(format!("versione di Node non valida: {version}"));
        }
        let nvm = self.nvm.display().to_string();
        Ok(match cfg!(windows) {
            true => Process {
                program: self.nvm.join("nvm.exe").display().to_string(),
                arguments: vec!["install".into(), version.into()],
                directory: self.nvm.clone(),
                ..Process::default()
            },
            // La versione è un argomento, mai parte del testo interpretato dalla shell.
            false => Process {
                program: "bash".into(),
                arguments: [
                    "-c",
                    r#". "$NVM_DIR/nvm.sh" --no-use && nvm install "$1""#,
                    "nvm",
                    version,
                ]
                .map(str::to_owned)
                .to_vec(),
                directory: self.nvm.clone(),
                environment: vec![("NVM_DIR".into(), nvm)],
                ..Process::default()
            },
        })
    }
}

fn folders(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let entries = fs::read_dir(folder).into_iter().flatten();
    let paths = entries.filter_map(Result::ok).map(|entry| entry.path());
    paths.filter(|path| path.is_dir())
}

fn in_path(program: &str) -> bool {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path).any(|folder| folder.join(program).is_file())
}

/// La versione chiesta dal progetto e il file che la chiede. `.devme` vince sugli altri,
/// che si cercano dalla cartella del modulo fino alla radice.
pub fn wanted(
    kind: Kind,
    file: &ProjectFile,
    root: &Path,
    directory: &Path,
) -> Option<(String, &'static str)> {
    let chosen = match kind {
        Kind::Node => &file.node,
        Kind::Java => &file.java,
    };
    if let Some(version) = chosen {
        return Some((version.clone(), crate::project::FILE));
    }
    let names: &[&'static str] = match kind {
        Kind::Node => &[".nvmrc", ".node-version"],
        Kind::Java => &[".java-version", ".sdkmanrc"],
    };
    let folders = directory
        .ancestors()
        .take_while(|folder| folder.starts_with(root));
    for folder in folders {
        for name in names {
            let Ok(text) = fs::read_to_string(folder.join(name)) else {
                continue;
            };
            let mut lines = text
                .lines()
                .map(|line| line.split('#').next().unwrap_or("").trim());
            let version = match *name {
                ".sdkmanrc" => lines.find_map(|line| line.strip_prefix("java=")),
                _ => lines.find(|line| !line.is_empty()),
            };
            // jenv e simili scrivono anche il fornitore: `temurin-21.0.2`.
            let version = version.map(|version| match kind {
                Kind::Java => version.trim_start_matches(|ch: char| !ch.is_ascii_digit()),
                Kind::Node => version,
            });
            if let Some(version) = version.filter(|version| !version.is_empty()) {
                return Some((version.to_owned(), name));
            }
        }
    }
    None
}

// --- Versioni scaricabili ---

/// L'impronta SHA-256 di un file.
pub fn checksum(path: &Path) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut file = fs::File::open(path)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        match io::Read::read(&mut file, &mut buffer)? {
            0 => break,
            count => hasher.update(&buffer[..count]),
        }
    }
    let bytes = hasher.finalize();
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Attende la risposta: va chiamata in background.
pub fn fetch(url: &str) -> Result<Value, String> {
    let output = process::run(&Process {
        program: "curl".into(),
        arguments: [
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--max-time",
            "30",
            url,
        ]
        .map(str::to_owned)
        .to_vec(),
        directory: env::temp_dir(),
        ..Process::default()
    });
    if !output.success {
        return Err(output.stderr.trim().to_owned());
    }
    serde_json::from_str(&output.stdout).map_err(|error| error.to_string())
}

/// Le generazioni che si possono scaricare, dalla più recente; `true` se sono LTS.
pub fn available(kind: Kind) -> Result<Vec<(u64, bool)>, String> {
    match kind {
        Kind::Java => fetch("https://api.adoptium.net/v3/info/available_releases")
            .map(|answer| java_releases(&answer)),
        Kind::Node => {
            fetch("https://nodejs.org/dist/index.json").map(|answer| node_releases(&answer))
        }
    }
}

fn java_releases(answer: &Value) -> Vec<(u64, bool)> {
    let list = |name: &str| -> Vec<u64> {
        let values = answer[name].as_array().into_iter().flatten();
        values.filter_map(Value::as_u64).collect()
    };
    let lts = list("available_lts_releases");
    let newest = answer["most_recent_feature_release"].as_u64();
    let mut found: Vec<_> = list("available_releases")
        .into_iter()
        .filter(|major| lts.contains(major) || Some(*major) == newest)
        .map(|major| (major, lts.contains(&major)))
        .collect();
    found.sort_by_key(|(major, _)| std::cmp::Reverse(*major));
    found
}

fn node_releases(answer: &Value) -> Vec<(u64, bool)> {
    let mut found: Vec<(u64, bool)> = Vec::new();
    for release in answer.as_array().into_iter().flatten() {
        let version = release["version"].as_str().unwrap_or_default();
        // Le versioni di prova hanno un trattino.
        let Some(major) = major(version).filter(|_| !version.contains('-')) else {
            continue;
        };
        // Ogni generazione diventa LTS a metà: conta l'ultima versione, che è la prima.
        if !found.iter().any(|(known, _)| *known == major) {
            found.push((major, release["lts"].is_string()));
        }
    }
    // La più recente e le LTS degli ultimi anni.
    let newest = found.first().map(|(major, _)| *major);
    found.retain(|(major, lts)| *lts || Some(*major) == newest);
    found.truncate(6);
    found
}

#[derive(Debug, Clone, PartialEq)]
pub struct JdkRelease {
    pub version: String,
    link: String,
    checksum: String,
    pub megabytes: u64,
}

/// L'ultima versione di Temurin per questo sistema. Va chiamata in background.
pub fn jdk_release(major: u64) -> Result<JdkRelease, String> {
    let system = match env::consts::OS {
        "macos" => "mac",
        "linux" if cfg!(target_env = "musl") => "alpine-linux",
        other => other,
    };
    let processor = match env::consts::ARCH {
        "x86_64" => "x64",
        other => other,
    };
    let answer = fetch(&format!(
        "https://api.adoptium.net/v3/assets/latest/{major}/hotspot\
         ?os={system}&architecture={processor}&image_type=jdk&vendor=eclipse"
    ))?;
    parse_release(&answer).ok_or(format!(
        "Temurin {major} non è disponibile per questo sistema"
    ))
}

fn parse_release(answer: &Value) -> Option<JdkRelease> {
    let release = answer.get(0)?;
    let package = &release["binary"]["package"];
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let version = text(&release["version"]["openjdk_version"])?;
    let version = version.split('+').next()?.to_owned();
    let found = JdkRelease {
        link: text(&package["link"])?,
        checksum: text(&package["checksum"])?,
        megabytes: package["size"].as_u64()? / 1_000_000,
        version,
    };
    let valid = is_plain(&found.version) && !found.version.contains(['/', '*']);
    (valid && found.link.starts_with("https://") && found.checksum.len() == 64).then_some(found)
}

impl JdkRelease {
    pub fn archive(&self, folder: &Path) -> PathBuf {
        folder.join(format!(".temurin-{}.download", self.version))
    }

    pub fn download(&self, folder: &Path) -> Process {
        download(&self.link, &self.archive(folder), folder)
    }

    /// Restituisce la cartella del JDK. Va chiamata in background.
    pub fn install(&self, folder: &Path) -> Result<PathBuf, String> {
        let target = folder.join(format!("temurin-{}", self.version));
        install_archive(&self.archive(folder), &self.checksum, &target, "JDK")?;
        Ok(target)
    }
}

/// Scarica un file mostrando i progressi.
pub fn download(link: &str, archive: &Path, folder: &Path) -> Process {
    let archive = archive.display().to_string();
    Process {
        program: "curl".into(),
        arguments: [
            "--fail",
            "--location",
            "--proto",
            "=https",
            "--progress-bar",
            "--output",
            &archive,
            link,
        ]
        .map(str::to_owned)
        .to_vec(),
        directory: folder.to_owned(),
        ..Process::default()
    }
}

/// Controlla l'archivio, lo estrae di fianco e solo alla fine dà alla sua unica cartella il
/// nome definitivo. L'archivio si cancella in ogni caso. Va chiamata in background.
pub fn install_archive(
    archive: &Path,
    checksum: &str,
    target: &Path,
    title: &str,
) -> Result<(), String> {
    let mut unpacked = archive.as_os_str().to_owned();
    unpacked.push(".unpacked");
    let unpacked = PathBuf::from(unpacked);
    let result = unpack(archive, checksum, &unpacked, target);
    fs::remove_file(archive).ok();
    fs::remove_dir_all(&unpacked).ok();
    result.map_err(|error| format!("{title} non installato: {error}"))
}

fn unpack(archive: &Path, expected: &str, unpacked: &Path, target: &Path) -> Result<(), String> {
    let explain = |error: io::Error| error.to_string();
    if !checksum(archive)
        .map_err(explain)?
        .eq_ignore_ascii_case(expected)
    {
        return Err("il file scaricato è danneggiato, riprova".into());
    }
    if target.exists() {
        return Ok(());
    }
    fs::remove_dir_all(unpacked).ok();
    fs::create_dir_all(unpacked).map_err(explain)?;
    // Anche Windows ha `tar`, e il suo apre pure gli zip.
    let output = process::run(&Process {
        program: "tar".into(),
        arguments: vec![
            "-xf".into(),
            archive.display().to_string(),
            "-C".into(),
            unpacked.display().to_string(),
        ],
        directory: unpacked.to_owned(),
        ..Process::default()
    });
    if !output.success {
        return Err(output.stderr.trim().to_owned());
    }
    let inside = folders(unpacked).next().ok_or("l'archivio è vuoto")?;
    fs::rename(inside, target).map_err(explain)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Un nvm con tre versioni e due JDK, senza programmi veri.
    fn sdks(root: &Path) -> Sdks {
        let sdks = Sdks {
            nvm: root.join("nvm"),
            jdks: vec![root.join("jdks")],
            js_debug: root.join("js-debug"),
        };
        for version in ["18.20.1", "20.9.0", "20.11.0"] {
            let folder = if cfg!(windows) { "" } else { "versions/node" };
            let home = sdks.nvm.join(folder).join(format!("v{version}"));
            let folder = if cfg!(windows) { "" } else { "bin" };
            write(home.join(folder).join(Kind::Node.program()), "");
        }
        write(sdks.nvm.join("alias/default"), "lts/*\n");
        write(
            sdks.nvm.join("alias/lts/*").with_file_name("iron"),
            "v20.9.0\n",
        );
        for (name, version) in [("a", "17.0.9"), ("b", "21.0.2")] {
            let home = sdks.jdks[0].join(name);
            let compiler = format!("bin/javac{}", env::consts::EXE_SUFFIX);
            write(home.join(compiler), "");
            let release = format!("IMPLEMENTOR=\"Prova\"\nJAVA_VERSION=\"{version}\"\n");
            write(home.join("release"), &release);
        }
        write(sdks.jdks[0].join("jre/release"), "JAVA_VERSION=\"25\"\n");
        sdks
    }

    fn path(variables: &[(String, String)]) -> String {
        let path = variables.iter().find(|(name, _)| name == "PATH");
        let path = path.map(|(_, path)| env::split_paths(path).next().unwrap());
        path.unwrap_or_default().display().to_string()
    }

    #[test]
    fn versions_are_found_by_prefix() {
        let folder = tempfile::tempdir().unwrap();
        let sdks = sdks(folder.path());
        let node = |version, lenient| Some(sdks.find_node(version, lenient)?.version);
        assert_eq!(node("20", false).as_deref(), Some("20.11.0"));
        assert_eq!(node("v20.9.0", false).as_deref(), Some("20.9.0"));
        assert_eq!(node("lts/iron", false).as_deref(), Some("20.9.0"));
        assert_eq!(node("node", false).as_deref(), Some("20.11.0"));
        assert_eq!(node("20.1", false), None);
        assert_eq!(node("20.1", true).as_deref(), Some("20.11.0"));
        assert_eq!(node("../../etc", true), None);
        let java = sdks.installed(Kind::Java);
        let versions: Vec<_> = java.iter().map(|sdk| sdk.version.as_str()).collect();
        assert_eq!(versions, ["21.0.2", "17.0.9"], "un JRE non conta");
        assert_eq!(major("1.8.0_402"), Some(8));
    }

    #[test]
    fn project_files_choose_the_version() {
        let folder = tempfile::tempdir().unwrap();
        let sdks = sdks(folder.path());
        let root = folder.path().join("progetto");
        let web = root.join("web");
        write(root.join(".nvmrc"), "18\n");
        write(web.join(".nvmrc"), "20 # commento\n");
        write(root.join(".sdkmanrc"), "# x\njava=17.0.1-tem\n");
        let run = |directory: &Path, command| sdks.environment(&root, directory, command);

        assert!(path(&run(&root, "npm test").unwrap()).contains("v18.20.1"));
        assert!(path(&run(&web, "npm test").unwrap()).contains("v20.11.0"));
        let java = run(&root, "./mvnw test").unwrap();
        let home = java.iter().find(|(name, _)| name == "JAVA_HOME").unwrap();
        assert!(home.1.ends_with('a'), "{home:?}");

        // Manca: si ferma solo il comando che ne ha bisogno.
        write(root.join(".nvmrc"), "22\n");
        let missing = run(&root, "node a.js").unwrap_err();
        assert_eq!((missing.version.as_str(), missing.file), ("22", ".nvmrc"));
        assert!(run(&root, "make").is_ok());

        // `.devme` vince su tutto.
        write(
            root.join(".devme"),
            r#"{"node": "20.9.0", "java": "system"}"#,
        );
        let variables = run(&root, "node a.js").unwrap();
        assert!(path(&variables).contains("v20.9.0"));
        assert!(!variables.iter().any(|(name, _)| name == "JAVA_HOME"));
    }

    #[test]
    fn versions_are_never_shell_code() {
        let folder = tempfile::tempdir().unwrap();
        let sdks = sdks(folder.path());
        assert!(sdks.install_node("20").is_err(), "nvm non c'è");
        write(sdks.nvm.join("nvm.sh"), "");
        write(sdks.nvm.join("nvm.exe"), "");
        assert!(sdks.install_node("20").is_ok());
        for bad in ["20; rm -rf .", "$(x)", "--reinstall", ""] {
            assert!(sdks.install_node(bad).is_err());
        }
    }

    #[test]
    fn answers_from_the_network_are_read() {
        let java = serde_json::json!({"available_lts_releases": [17, 21],
            "available_releases": [17, 18, 21, 22], "most_recent_feature_release": 22});
        assert_eq!(java_releases(&java), [(22, false), (21, true), (17, true)]);
        let node = serde_json::json!([
            {"version": "v27.0.0-alpha.1", "lts": false}, {"version": "v26.1.0", "lts": false},
            {"version": "v25.1.0", "lts": false}, {"version": "v24.2.0", "lts": "Krypton"},
            {"version": "v24.1.0", "lts": false}]);
        assert_eq!(node_releases(&node), [(26, false), (24, true)]);

        let release = |version: &str| {
            serde_json::json!([{"version": {"openjdk_version": version}, "binary": {"package":
                {"link": "https://x", "checksum": "a".repeat(64), "size": 2_500_000}}}])
        };
        assert_eq!(
            parse_release(&release("21.0.2+1-LTS")).unwrap().version,
            "21.0.2"
        );
        assert_eq!(parse_release(&release("../x")), None);
        assert_eq!(parse_release(&serde_json::json!([])), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_jdk_is_installed_only_if_intact() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        write(folder.join("jdk-21/bin/javac"), "");
        let mut release = JdkRelease {
            version: "21.0.2".into(),
            link: "https://x".into(),
            checksum: "0".repeat(64),
            megabytes: 1,
        };
        let pack = |release: &JdkRelease| {
            let archive = release.archive(folder);
            let status = std::process::Command::new("tar")
                .current_dir(folder)
                .args(["-czf", archive.to_str().unwrap(), "jdk-21"])
                .status();
            assert!(status.unwrap().success());
            fs::read(archive).unwrap()
        };
        pack(&release);
        assert!(release.install(folder).unwrap_err().contains("danneggiato"));
        assert!(!folder.join("temurin-21.0.2").exists());

        let digest = Sha256::digest(pack(&release));
        release.checksum = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let home = release.install(folder).unwrap();
        assert!(home.join("bin/javac").is_file());
        // Non restano file di lavoro.
        assert_eq!(fs::read_dir(folder).unwrap().count(), 2);
    }
}
