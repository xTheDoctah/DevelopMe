//! Scaricare e togliere le versioni di Java, Node e npm.
//!
//! Il file si controlla con l'impronta pubblicata, si estrae in una cartella di lavoro accanto a
//! quella definitiva e solo alla fine ne prende il nome: annullando non resta niente.

use std::{
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    time::Duration,
};

use developme_plugin_api::Process;
use sha2::{Digest, Sha256, Sha512};

use crate::{
    archive,
    creation::{self, Control},
    process::{self, Limited},
    sdk::{Installed, Kind, Sdks, jdk_at},
    sdk_catalog::{Release, Vendor, folder_name},
};

/// Dentro una versione di npm, i programmi da mettere nel `PATH`.
pub const SHIMS: &str = "programmi";
/// Il vero programma di npm.
pub const NPM: &str = "bin/npm-cli.js";
/// Segna ciò che ha scaricato Fucina, e che quindi può cancellare. Contiene il percorso: una
/// copia fatta dall'utente non è di Fucina.
const MARKER: &str = ".fucina-sdk";
pub const CORRUPTED: &str = "il file scaricato è danneggiato, riprova";

/// Quanto può essere lunga una risposta che non è un archivio.
const MOST_BYTES: u64 = 32 * 1024 * 1024;
const ANSWER_LIMIT: Duration = Duration::from_secs(60);
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);
const EXTRACT_LIMIT: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, PartialEq)]
pub enum Checksum {
    /// In esadecimale.
    Sha256(String),
    /// In base64, come nel registro di npm.
    Sha512(String),
}

impl Checksum {
    pub fn is_complete(&self) -> bool {
        match self {
            Self::Sha256(text) => text.len() == 64 && text.chars().all(|ch| ch.is_ascii_hexdigit()),
            Self::Sha512(text) => text.len() == 88,
        }
    }

    fn matches(&self, control: &Control, path: &Path) -> Result<bool, String> {
        Ok(match self {
            Self::Sha256(expected) => {
                let found = digest::<Sha256>(control, path)?;
                let found: String = found.iter().map(|byte| format!("{byte:02x}")).collect();
                found.eq_ignore_ascii_case(expected)
            }
            Self::Sha512(expected) => base64(&digest::<Sha512>(control, path)?) == *expected,
        })
    }
}

fn digest<D: Digest>(control: &Control, path: &Path) -> Result<Vec<u8>, String> {
    let explain = |error: io::Error| error.to_string();
    let mut hasher = D::new();
    let mut file = fs::File::open(path).map_err(explain)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        control.check()?;
        match file.read(&mut buffer).map_err(explain)? {
            0 => return Ok(hasher.finalize().to_vec()),
            count => hasher.update(&buffer[..count]),
        }
    }
}

pub fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for part in bytes.chunks(3) {
        let part_bits = (0..3).fold(0, |bits, at| {
            bits << 8 | u32::from(part.get(at).copied().unwrap_or(0))
        });
        for at in 0..4 {
            text.push(match at <= part.len() {
                true => char::from(DIGITS[(part_bits >> (18 - 6 * at) & 63) as usize]),
                false => '=',
            });
        }
    }
    text
}

// --- Rete ---

/// Scarica `link` in `file`. Con `progress` dice a che punto è.
fn fetch(control: &Control, link: &str, file: &Path, progress: bool) -> Result<(), String> {
    #[cfg(test)]
    if let Some(address) = link.strip_prefix("http://") {
        return local::fetch(control, address, file);
    }
    let name = link.split('/').nth(2).unwrap_or(link);
    let process = curl(link, file, progress);
    let limit = if progress {
        DOWNLOAD_LIMIT
    } else {
        ANSWER_LIMIT
    };
    match control.run(&process, limit)? {
        (true, _) => Ok(()),
        (false, log) => {
            let reason = creation::lines(&log)
                .rev()
                .find(|line| line.starts_with("curl:"));
            let reason = reason.unwrap_or("nessuna spiegazione");
            Err(unreachable(name, reason))
        }
    }
}

fn unreachable(name: &str, reason: &str) -> String {
    format!("{name} non risponde. Controlla la rete e riprova ({reason})")
}

fn curl(link: &str, file: &Path, progress: bool) -> Process {
    let file = file.display().to_string();
    let most = MOST_BYTES.to_string();
    let mut arguments = vec![
        "--fail",
        "--show-error",
        "--location",
        "--max-redirs",
        "5",
        "--proto",
        "=https",
        "--connect-timeout",
        "20",
        "--user-agent",
        concat!("fucina/", env!("CARGO_PKG_VERSION")),
        "--output",
        &file,
    ];
    arguments.extend(match progress {
        // Ferma, se per un minuto non arriva quasi niente.
        true => [
            "--progress-bar",
            "--speed-limit",
            "1000",
            "--speed-time",
            "60",
        ],
        false => ["--silent", "--max-time", "55", "--max-filesize", &most],
    });
    arguments.push(link);
    Process {
        program: "curl".into(),
        arguments: arguments.into_iter().map(str::to_owned).collect(),
        directory: std::env::temp_dir(),
        ..Process::default()
    }
}

/// Una risposta breve. Va chiamata in background.
pub fn get(control: &Control, link: &str) -> Result<Vec<u8>, String> {
    let explain = |error: io::Error| error.to_string();
    let work = control.folder(&std::env::temp_dir()).map_err(explain)?;
    let file = work.path.join("risposta");
    fetch(control, link, &file, false)?;
    if fs::metadata(&file).map_err(explain)?.len() > MOST_BYTES {
        return Err("la risposta è troppo grande".into());
    }
    fs::read(&file).map_err(explain)
}

/// Nei test il servizio è su questo computer, e la risposta non passa da programmi esterni che
/// ogni sistema ha in versioni diverse.
#[cfg(test)]
mod local {
    use std::{io::Write, net::TcpStream};

    use super::*;

    pub fn fetch(control: &Control, address: &str, file: &Path) -> Result<(), String> {
        let (host, path) = address.split_once('/').unwrap();
        let failed = |error: io::Error| unreachable(host, &error.to_string());
        let mut stream = TcpStream::connect(host).map_err(failed)?;
        let pause = Some(Duration::from_millis(20));
        stream.set_read_timeout(pause).map_err(failed)?;
        let request = format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).map_err(failed)?;
        let mut answer = Vec::new();
        let mut buffer = [0; 1 << 16];
        loop {
            control.check()?;
            match stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => answer.extend(&buffer[..count]),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(error) => return Err(failed(error)),
            }
        }
        let end = answer.windows(4).position(|part| part == b"\r\n\r\n");
        let body = &answer[end.unwrap() + 4..];
        match answer.starts_with(b"HTTP/1.1 200 ") {
            true => fs::write(file, body).map_err(|error| error.to_string()),
            false => Err(unreachable(host, "errore del servizio")),
        }
    }
}

// --- Archivi ---

/// Il programma che apre gli archivi. Su Windows quello del sistema, con il suo percorso: un
/// altro `tar` trovato prima nel `PATH`, come quello di Git, legge `C:` come il nome di un
/// computer e non apre gli zip.
pub fn tar() -> PathBuf {
    let system = std::env::var_os("SystemRoot").filter(|_| cfg!(windows));
    system_tar(system.as_deref().map(Path::new))
}

fn system_tar(windows: Option<&Path>) -> PathBuf {
    let own = windows.map(|root| root.join("System32").join("tar.exe"));
    // Prima di Windows 10 non c'è: resta quello che si trova.
    (own.filter(|program| program.is_file())).unwrap_or_else(|| "tar".into())
}

/// Se il nome di una voce resta nella cartella in cui si estrae, su qualunque sistema.
fn stays_inside(name: &str) -> bool {
    let mut parts = name.split(['/', '\\']);
    !name.starts_with(['/', '\\']) && name.as_bytes().get(1) != Some(&b':') && {
        parts.all(|part| part != "..")
    }
}

/// Estrae in `folder`, che è vuota, e restituisce l'unica cartella che c'era dentro. L'impronta
/// dice che l'archivio è quello pubblicato; che sia innocuo si controlla lo stesso.
pub fn extract(control: &Control, archive: &Path, folder: &Path) -> Result<PathBuf, String> {
    let explain = |error: io::Error| error.to_string();
    // Anche Windows ha `tar`, e il suo apre pure gli zip.
    let program = tar().display().to_string();
    let tar = |arguments: &[&str]| Process {
        program: program.clone(),
        arguments: arguments.iter().map(|&text| text.to_owned()).collect(),
        directory: folder.to_owned(),
        ..Process::default()
    };
    let archive = archive.display().to_string();
    let listed = process::run_for(&tar(&["-tf", &archive]), EXTRACT_LIMIT).map_err(explain)?;
    control.check()?;
    let names = match listed {
        Limited::Finished {
            success: true,
            stdout,
            ..
        } => stdout,
        Limited::Finished { stderr, .. } => return Err(stderr.trim().to_owned()),
        Limited::TimedOut => return Err("l'archivio non si apre".into()),
    };
    let names = String::from_utf8_lossy(&names);
    if let Some(name) = names.lines().find(|name| !stays_inside(name)) {
        return Err(format!(
            "l'archivio contiene un percorso non ammesso: {name:?}"
        ));
    }
    let output = tar(&["-xf", &archive, "-C", &folder.display().to_string()]);
    let (success, log) = control.run(&output, EXTRACT_LIMIT)?;
    if !success {
        return Err(log.trim().to_owned());
    }
    check_links(control, folder, folder)?;
    let entries = fs::read_dir(folder).map_err(explain)?.flatten();
    let mut folders = entries
        .map(|entry| entry.path())
        .filter(|path| path.is_dir());
    match (folders.next(), folders.next()) {
        (Some(only), None) => Ok(only),
        (None, _) => Err("l'archivio è vuoto".into()),
        _ => Err("l'archivio non contiene una sola cartella".into()),
    }
}

/// Un errore se un collegamento porta fuori da `root`.
fn check_links(control: &Control, root: &Path, folder: &Path) -> Result<(), String> {
    control.check()?;
    for entry in fs::read_dir(folder).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let (path, kind) = (entry.path(), entry.file_type());
        let kind = kind.map_err(|error| error.to_string())?;
        if kind.is_dir() {
            check_links(control, root, &path)?;
        } else if kind.is_symlink() {
            let target = fs::read_link(&path).map_err(|error| error.to_string())?;
            let mut reached = folder.to_owned();
            for part in target.components() {
                match part {
                    Component::Normal(name) => reached.push(name),
                    Component::CurDir => {}
                    Component::ParentDir if reached != root => drop(reached.pop()),
                    _ => {
                        return Err(format!(
                            "l'archivio contiene un collegamento che esce dalla cartella: {:?}",
                            entry.file_name()
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

// --- Installare ---

/// Scarica una versione dentro `place` e la restituisce, pronta da usare. Va chiamata in
/// background.
pub fn install(
    control: &Control,
    sdks: &Sdks,
    kind: Kind,
    vendor: Vendor,
    release: &Release,
    place: &Path,
) -> Result<Installed, String> {
    let target = place.join(folder_name(vendor, &release.version));
    let known = sdks.installed(kind);
    if let Some(known) = known.into_iter().find(|sdk| sdk.home.starts_with(&target)) {
        // Scaricarla di nuovo non aggiungerebbe niente.
        return Ok(known);
    }
    let explain = |error: io::Error| error.to_string();
    let found = creation::build(control, &target, |work| {
        let archive = work.join("archivio");
        fetch(control, &release.link, &archive, true)?;
        control.say("Controllo l'impronta…");
        if !release.checksum.matches(control, &archive)? {
            return Err(CORRUPTED.into());
        }
        control.say("Estraggo…");
        let unpacked = work.join("estratto");
        fs::create_dir(&unpacked).map_err(explain)?;
        let ready = match kind {
            // È piccolo, e il formato è sempre lo stesso.
            Kind::Npm => {
                let entries = archive::read(&fs::read(&archive).map_err(explain)?)?;
                archive::write(&entries, &unpacked).map_err(explain)?;
                let ready = unpacked.join("package");
                write_shims(&ready).map_err(explain)?;
                ready
            }
            _ => extract(control, &archive, &unpacked)?,
        };
        let found = describe(kind, &ready, &release.version)?;
        fs::write(ready.join(MARKER), target.display().to_string()).map_err(explain)?;
        Ok((ready, found))
    })?;
    // Preparata nella cartella di lavoro, ora ha un altro percorso.
    let (inside, sdk) = found;
    let sdk = Installed {
        home: match inside.as_os_str().is_empty() {
            true => target,
            false => target.join(inside),
        },
        ..sdk
    };
    let registered = sdks.add(kind, &sdk);
    registered.map_err(|error| {
        format!(
            "scaricata in {}, ma non si può ricordare: {error}",
            sdk.home.display()
        )
    })?;
    Ok(sdk)
}

/// Ciò che si è estratto, con la cartella della versione relativa a `ready`.
fn describe(kind: Kind, ready: &Path, version: &str) -> Result<(PathBuf, Installed), String> {
    let missing = || format!("l'archivio non contiene {}", kind.package());
    if kind == Kind::Java {
        let sdk = jdk_at(ready).ok_or_else(missing)?;
        let inside = sdk.home.strip_prefix(ready).unwrap_or(Path::new(""));
        return Ok((inside.to_owned(), sdk));
    }
    let sdk = Installed {
        version: version.to_owned(),
        source: "Fucina".into(),
        home: ready.to_owned(),
    };
    let program = match kind {
        Kind::Npm => ready.join(NPM),
        _ => {
            let name = format!("node{}", std::env::consts::EXE_SUFFIX);
            sdk.programs(kind).join(name)
        }
    };
    match program.is_file() {
        true => Ok((PathBuf::new(), sdk)),
        false => Err(missing()),
    }
}

/// Quelli dentro il pacchetto cercano npm accanto a Node, e troverebbero quello incluso.
fn write_shims(package: &Path) -> io::Result<()> {
    let folder = package.join(SHIMS);
    fs::create_dir_all(&folder)?;
    for name in ["npm", "npx"] {
        let shell =
            format!("#!/bin/sh\nexec node \"$(dirname \"$0\")/../bin/{name}-cli.js\" \"$@\"\n");
        let path = folder.join(name);
        fs::write(&path, shell)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        }
        let windows = format!("@node \"%~dp0..\\bin\\{name}-cli.js\" %*\r\n");
        fs::write(folder.join(format!("{name}.cmd")), windows)?;
    }
    Ok(())
}

// --- Togliere ---

/// La cartella scaricata da Fucina che contiene `home`, se è così.
pub fn own_folder(home: &Path) -> Option<PathBuf> {
    // Su macOS il JDK sta in `Contents/Home`.
    let folder = home
        .ancestors()
        .take(3)
        .find(|folder| folder.join(MARKER).is_file())?;
    let written = fs::read_to_string(folder.join(MARKER)).ok()?;
    let is_link = fs::symlink_metadata(folder).ok()?.is_symlink();
    let same = fs::canonicalize(written).ok()? == fs::canonicalize(folder).ok()?;
    (same && !is_link).then(|| folder.to_owned())
}

/// Come si può togliere una versione.
#[derive(Debug, PartialEq)]
pub enum Removal {
    /// Cancellando questa cartella.
    Delete(PathBuf),
    /// Togliendo solo la voce: l'ha aggiunta l'utente.
    Forget,
}

/// `None` se non è di Fucina né aggiunta a mano: quelle di nvm, SDKMAN e sistema.
pub fn removal(sdks: &Sdks, kind: Kind, sdk: &Installed) -> Option<Removal> {
    if let Some(folder) = own_folder(&sdk.home) {
        return Some(Removal::Delete(folder));
    }
    let registry = sdks.registry();
    let mut added = registry.added.iter();
    let added = added.any(|one| one.kind == kind && jdk_home(&one.home) == sdk.home);
    added.then_some(Removal::Forget)
}

fn jdk_home(folder: &Path) -> PathBuf {
    jdk_at(folder).map_or_else(|| folder.to_owned(), |sdk| sdk.home)
}

/// Va chiamata in background: cancellare un JDK richiede tempo.
pub fn remove(sdks: &Sdks, kind: Kind, sdk: &Installed) -> Result<(), String> {
    let removal = removal(sdks, kind, sdk).ok_or("questa versione non è di Fucina")?;
    let choice = sdks.choice(kind, sdk);
    if let Removal::Delete(folder) = &removal {
        fs::remove_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    }
    let is_added = |home: &Path| jdk_home(home) == sdk.home;
    let registry = sdks.registry();
    let is_default = registry.chosen(kind) == Some(&choice);
    if is_default || registry.added.iter().any(|one| is_added(&one.home)) {
        sdks.change(|registry| {
            registry
                .added
                .retain(|one| one.kind != kind || !is_added(&one.home));
            if is_default {
                registry.set_default(kind, None);
            }
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_never_leave_the_folder() {
        for name in ["jdk/bin/java", "./jdk", "node/a..b/c"] {
            assert!(stays_inside(name), "{name}");
        }
        for name in ["/etc/x", "../x", "a/../../x", "C:\\x", "a\\..\\x", "\\x"] {
            assert!(!stays_inside(name), "{name}");
        }
    }

    #[test]
    fn windows_opens_archives_with_its_own_program() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        assert_eq!(system_tar(None), PathBuf::from("tar"));
        assert_eq!(system_tar(Some(root)), PathBuf::from("tar"), "non c'è");
        let own = root.join("System32").join("tar.exe");
        fs::create_dir_all(own.parent().unwrap()).unwrap();
        fs::write(&own, "").unwrap();
        assert_eq!(system_tar(Some(root)), own);
        #[cfg(not(windows))]
        assert_eq!(tar(), PathBuf::from("tar"));
    }

    #[test]
    fn checksums_must_be_whole() {
        assert_eq!(base64(b"Fucina"), "RnVjaW5h");
        assert_eq!(base64(b"Fucin"), "RnVjaW4=");
        assert_eq!(base64(b"Fuci"), "RnVjaQ==");
        assert!(!Checksum::Sha256("0".repeat(63)).is_complete());
        assert!(!Checksum::Sha256("z".repeat(64)).is_complete());
        assert!(!Checksum::Sha512(String::new()).is_complete());
    }

    #[test]
    fn requests_say_nothing_about_the_user() {
        let process = curl("https://x/y", Path::new("a"), true);
        assert!(process.arguments.contains(&"=https".to_owned()));
        assert!(
            process
                .arguments
                .iter()
                .any(|one| one.starts_with("fucina/"))
        );
        assert!(process.environment.is_empty());
    }
}
