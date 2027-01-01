//! Gli aggiornamenti di Fucina: cerca l'ultima release su GitHub, la scarica, la controlla e
//! mette il nuovo programma al posto del vecchio. Il riavvio lo decide l'utente.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use developme_plugin_api::Process;
use ed25519_dalek::{Signature, VerifyingKey};
use gpui::{AppContext, Context, PromptButton, PromptLevel, Window};
use serde_json::Value;

use crate::{
    clone_project::find_program,
    commands::CheckUpdates,
    process::{self, Limited},
    sdk, sdk_store,
    settings::Settings,
    workspace::Workspace,
};

const REPOSITORY: &str = "xTheDoctah/DevelopMe";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const CHECKSUMS: &str = "SHA256SUMS";
/// La firma Ed25519 di [`CHECKSUMS`], 64 byte così come sono.
const SIGNATURE: &str = "SHA256SUMS.sig";
/// La chiave pubblica Ed25519 di chi pubblica le release, in 64 cifre esadecimali. Vuota, le
/// release non sono firmate e di un pacchetto si controlla solo che sia arrivato intero. Con
/// una chiave, senza una firma giusta non si installa niente: prima di scriverla qui serve il
/// secret `UPDATE_SIGNING_KEY` in `.github/workflows/release.yml`. I passi sono nel README.
const SIGNING_KEY: &str = "";
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(20 * 60);

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    /// Nome e indirizzo dei file.
    files: Vec<(String, String)>,
    /// Il programma `gh`, se la release si vede solo con l'accesso a GitHub.
    with_account: Option<PathBuf>,
}

/// Com'è installata questa copia, da cui dipende come sostituirla.
#[derive(Debug, Clone, PartialEq)]
enum Place {
    /// Un programma da solo.
    Program(PathBuf),
    /// `Fucina.app`, su macOS.
    Bundle(PathBuf),
    /// Installata dal sistema: servono i permessi di amministratore.
    Deb(PathBuf),
    Rpm(PathBuf),
}

#[derive(Debug, Default, PartialEq)]
enum State {
    #[default]
    Idle,
    Checking,
    Available(Release),
    Installing(String),
    /// Installata: vale dal prossimo avvio.
    Ready(String),
}

/// Chi ha voluto il controllo, da cui dipende come dirne l'esito.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Trigger {
    /// All'avvio: una nuova versione si propone subito.
    Startup,
    /// Una volta al giorno: solo la barra di stato, per non interrompere.
    Daily,
    /// L'utente, dal menu.
    User,
}

pub struct Updater {
    /// Letto all'avvio: dopo la sostituzione il sistema non lo sa più dire.
    program: Option<PathBuf>,
    state: State,
}

impl Default for Updater {
    fn default() -> Self {
        Self {
            program: env::current_exe().ok(),
            state: State::Idle,
        }
    }
}

// --- Versioni ---

/// `1.2.3`, senza altro: finisce nei nomi dei file.
fn numbers(version: &str) -> Option<[u64; 3]> {
    let is_plain = |part: &&str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let parts: Vec<_> = version.split('.').collect();
    if !parts.iter().all(is_plain) {
        return None;
    }
    let parts: Option<Vec<u64>> = parts.iter().map(|part| part.parse().ok()).collect();
    parts?.try_into().ok()
}

fn is_newer(version: &str) -> bool {
    numbers(version) > numbers(CURRENT)
}

fn parse(answer: &Value, with_account: Option<PathBuf>) -> Option<Release> {
    let version = answer["tag_name"].as_str()?.strip_prefix('v')?.to_owned();
    numbers(&version)?;
    let ours = format!("https://github.com/{REPOSITORY}/releases/download/v{version}/");
    let files = answer["assets"].as_array()?.iter().filter_map(|asset| {
        let name = asset["name"].as_str()?;
        let url = asset["browser_download_url"].as_str()?;
        // Il nome diventa un percorso, l'indirizzo un argomento di curl.
        (url.strip_prefix(&ours) == Some(name) && !name.contains(['/', '\\']))
            .then(|| (name.to_owned(), url.to_owned()))
    });
    Some(Release {
        files: files.collect(),
        version,
        with_account,
    })
}

/// L'ultima release pubblicata. Va chiamata in background.
fn latest(folders: &[PathBuf]) -> Result<Release, String> {
    let path = format!("repos/{REPOSITORY}/releases/latest");
    let unreadable = || "risposta di GitHub non valida".to_owned();
    let error = match sdk::fetch(&format!("https://api.github.com/{path}")) {
        Ok(answer) => return parse(&answer, None).ok_or_else(unreadable),
        Err(error) => error,
    };
    // Un repository privato, a chi non ha fatto l'accesso, risulta inesistente.
    if !error.contains("404") {
        return Err(error);
    }
    let Some(gh) = find_program("gh", folders) else {
        return Err("nessuna release visibile senza l'accesso a GitHub".into());
    };
    let answer = finish(&gh, &["api", &path], Duration::from_secs(30))?;
    let answer = serde_json::from_str(&answer).map_err(|_| unreadable())?;
    parse(&answer, Some(gh)).ok_or_else(unreadable)
}

// --- Dove e cosa ---

/// Attende la fine del programma e restituisce ciò che ha scritto.
fn finish(program: &Path, arguments: &[&str], limit: Duration) -> Result<String, String> {
    let name = program.file_name().unwrap_or_default().to_string_lossy();
    let process = Process {
        program: program.display().to_string(),
        arguments: arguments.iter().map(|&text| text.to_owned()).collect(),
        directory: env::temp_dir(),
        ..Process::default()
    };
    match process::run_for(&process, limit) {
        Ok(Limited::Finished {
            success: true,
            stdout,
            ..
        }) => Ok(String::from_utf8_lossy(&stdout).into_owned()),
        Ok(Limited::Finished { stderr, .. }) => {
            let last = stderr.lines().rfind(|line| !line.trim().is_empty());
            Err(format!("{name}: {}", last.unwrap_or("non riuscito").trim()))
        }
        Ok(Limited::TimedOut) => Err(format!("{name}: tempo scaduto")),
        Err(error) => Err(format!("{name}: {error}")),
    }
}

/// Se la cartella è quella in cui compila Cargo.
fn is_built_here(program: &Path) -> bool {
    let folder = program.parent();
    let folder = folder.filter(|folder| folder.ends_with("release") || folder.ends_with("debug"));
    folder.is_some_and(|folder| folder.join(".fingerprint").is_dir())
}

/// Va chiamata in background: può interrogare il gestore dei pacchetti.
fn place(program: &Path) -> Result<Place, String> {
    if is_built_here(program) {
        return Err("questa copia è stata compilata dal codice: aggiornala da lì".into());
    }
    if cfg!(target_os = "macos") {
        // macOS esegue da una copia temporanea le app non ancora spostate.
        if program
            .components()
            .any(|part| part.as_os_str() == "AppTranslocation")
        {
            return Err("sposta prima Fucina nella cartella Applicazioni".into());
        }
        let is_bundle = |folder: &&Path| folder.extension().is_some_and(|name| name == "app");
        if let Some(bundle) = program.ancestors().find(is_bundle) {
            return Ok(Place::Bundle(bundle.to_owned()));
        }
        return Err("questa copia non è dentro Fucina.app".into());
    }
    if cfg!(target_os = "linux") && program.starts_with("/usr") {
        let path = program.display().to_string();
        let owned = |tool: &str, option: &str| {
            finish(Path::new(tool), &[option, &path], Duration::from_secs(20)).is_ok()
        };
        if owned("/usr/bin/rpm", "-qf") {
            return Ok(Place::Rpm(program.to_owned()));
        }
        if owned("/usr/bin/dpkg", "-S") {
            return Ok(Place::Deb(program.to_owned()));
        }
    }
    Ok(Place::Program(program.to_owned()))
}

/// Gli stessi nomi che usa `.github/workflows/release.yml`.
fn file_name(place: &Place, version: &str) -> Option<String> {
    match place {
        Place::Bundle(_) => Some(format!("fucina-{version}-macos-universal.dmg")),
        _ if !cfg!(target_arch = "x86_64") => None,
        Place::Deb(_) => Some(format!("fucina_{version}_amd64.deb")),
        Place::Rpm(_) => Some(format!("fucina-{version}-1.x86_64.rpm")),
        Place::Program(_) if cfg!(windows) => Some(format!("fucina-{version}-windows-x64.zip")),
        Place::Program(_) => Some(format!("fucina-{version}-linux-x64.tar.gz")),
    }
}

// --- Scaricare ---

const UNSIGNED: &str = "la release non è firmata: non la installo";

/// Con `signed` scarica anche la firma, che dev'esserci.
fn download(release: &Release, name: &str, folder: &Path, signed: bool) -> Result<(), String> {
    let tag = format!("v{}", release.version);
    let into = folder.display().to_string();
    if let Some(gh) = &release.with_account {
        let arguments = [
            "release",
            "download",
            &tag,
            "--repo",
            REPOSITORY,
            "--pattern",
            name,
            "--pattern",
            CHECKSUMS,
            "--dir",
            &into,
        ];
        let signature = ["--pattern", SIGNATURE];
        let arguments = arguments.iter().chain(signature.iter().filter(|_| signed));
        let arguments: Vec<&str> = arguments.copied().collect();
        return finish(gh, &arguments, DOWNLOAD_LIMIT).map(drop);
    }
    // Prima di scaricare il resto.
    if signed && !release.files.iter().any(|(file, _)| file == SIGNATURE) {
        return Err(UNSIGNED.into());
    }
    let names = [name, CHECKSUMS, SIGNATURE];
    for name in names.into_iter().take(if signed { 3 } else { 2 }) {
        let found = release.files.iter().find(|(file, _)| file == name);
        let (_, url) = found.ok_or_else(|| format!("nella release manca {name}"))?;
        let output = folder.join(name).display().to_string();
        let arguments = [
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--output",
            &output,
            url,
        ];
        finish(Path::new("curl"), &arguments, DOWNLOAD_LIMIT)?;
    }
    Ok(())
}

/// Scopre un file scaricato a metà o rovinato.
fn verify(folder: &Path, name: &str) -> Result<(), String> {
    let list = fs::read_to_string(folder.join(CHECKSUMS)).map_err(|error| error.to_string())?;
    let expected = list.lines().find_map(|line| {
        let (checksum, file) = line.split_once(' ')?;
        (file.trim_start_matches([' ', '*']) == name).then_some(checksum)
    });
    let expected = expected.ok_or_else(|| format!("manca l'impronta di {name}"))?;
    let actual = sdk::checksum(&folder.join(name)).map_err(|error| error.to_string())?;
    match actual.eq_ignore_ascii_case(expected) {
        true => Ok(()),
        false => Err("il file scaricato è rovinato".into()),
    }
}

/// La chiave scritta in [`SIGNING_KEY`]. `None` se non ce n'è una.
fn signing_key(text: &str) -> Result<Option<VerifyingKey>, String> {
    if text.is_empty() {
        return Ok(None);
    }
    let wrong = || "la chiave con cui controllare la firma non è valida".to_owned();
    let digits = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
    let bytes: Option<Vec<u8>> = text.as_bytes().chunks(2).map(digits).collect();
    let bytes: [u8; 32] = (bytes.and_then(|bytes| bytes.try_into().ok())).ok_or_else(wrong)?;
    let key = VerifyingKey::from_bytes(&bytes).map_err(|_| wrong())?;
    // Una chiave debole accetterebbe firme fatte da chiunque.
    (!key.is_weak()).then_some(Some(key)).ok_or_else(wrong)
}

/// Scopre un elenco delle impronte che non viene da chi pubblica Fucina: chi può cambiare i file
/// di una release può cambiare anche l'elenco, ma non firmarlo. Senza chiave non controlla.
fn verify_signature(folder: &Path, key: &str) -> Result<(), String> {
    let Some(key) = signing_key(key)? else {
        return Ok(());
    };
    let list = fs::read(folder.join(CHECKSUMS)).map_err(|error| error.to_string())?;
    let signature = fs::read(folder.join(SIGNATURE)).map_err(|_| UNSIGNED.to_owned())?;
    let wrong = |_| "la firma della release non è quella di Fucina: non la installo".to_owned();
    let signature = Signature::from_slice(&signature).map_err(wrong)?;
    key.verify_strict(&list, &signature).map_err(wrong)
}

// --- Sostituire ---

/// Il nuovo programma deve avviarsi su questo computer, prima di prendere il posto del vecchio.
fn check(program: &Path, version: &str) -> Result<(), String> {
    let answer = finish(program, &["--version"], Duration::from_secs(30))
        .map_err(|error| format!("la nuova versione non si avvia qui ({error})"))?;
    match answer.trim() == format!("Fucina {version}") {
        true => Ok(()),
        false => Err("il pacchetto contiene un'altra versione".into()),
    }
}

/// Di fianco all'originale, così lo scambio è solo un cambio di nome.
fn beside(path: &Path, what: &str) -> PathBuf {
    let extension = path.extension().map(|text| text.to_string_lossy());
    let extension = extension.map(|text| format!(".{text}")).unwrap_or_default();
    path.with_file_name(format!(".fucina-{what}{extension}"))
}

/// Mette `new` al posto di `path`. Se non riesce, tutto resta com'era.
fn swap(new: &Path, path: &Path) -> io::Result<()> {
    let old = beside(path, "vecchia");
    // Su Windows un programma in esecuzione si può rinominare ma non cancellare.
    fs::rename(path, &old)?;
    if let Err(error) = fs::rename(new, path) {
        fs::rename(&old, path)?;
        return Err(error);
    }
    remove(&old);
    Ok(())
}

fn remove(path: &Path) {
    match path.is_dir() {
        true => fs::remove_dir_all(path).ok(),
        false => fs::remove_file(path).ok(),
    };
}

fn install(place: &Place, package: &Path, folder: &Path, version: &str) -> Result<(), String> {
    let from = package.display().to_string();
    let slow = Duration::from_secs(5 * 60);
    match place {
        Place::Program(program) => {
            let into = folder.display().to_string();
            finish(&sdk_store::tar(), &["-xf", &from, "-C", &into], slow)?;
            let inside = match cfg!(windows) {
                true => folder.join("fucina.exe"),
                false => folder.join(format!("fucina-{version}-linux-x64/usr/bin/fucina")),
            };
            let new = beside(program, "nuova");
            let result = fs::copy(&inside, &new)
                .map_err(|error| in_place(&error))
                .and_then(|_| check(&new, version))
                .and_then(|()| swap(&new, program).map_err(|error| in_place(&error)));
            remove(&new);
            result
        }
        Place::Bundle(bundle) => {
            let mount = folder.join("disco");
            fs::create_dir_all(&mount).map_err(|error| error.to_string())?;
            let at = mount.display().to_string();
            let tool = Path::new("/usr/bin/hdiutil");
            let attach = [
                "attach",
                "-nobrowse",
                "-readonly",
                "-mountpoint",
                &at,
                &from,
            ];
            finish(tool, &attach, slow)?;
            let new = beside(bundle, "nuova");
            remove(&new);
            let source = mount.join("Fucina.app").display().to_string();
            let target = new.display().to_string();
            let copied = finish(Path::new("/usr/bin/ditto"), &[&source, &target], slow);
            finish(tool, &["detach", &at, "-force"], slow).ok();
            let result = copied
                .and_then(|_| check(&new.join("Contents/MacOS/fucina"), version))
                .and_then(|()| swap(&new, bundle).map_err(|error| in_place(&error)));
            remove(&new);
            result
        }
        Place::Rpm(_) | Place::Deb(_) => {
            let dnf = Path::new("/usr/bin/dnf");
            let command: &[&str] = match place {
                Place::Deb(_) => &["/usr/bin/dpkg", "-i", &from],
                _ if dnf.is_file() => &["/usr/bin/dnf", "install", "-y", &from],
                _ => &["/usr/bin/rpm", "-U", &from],
            };
            // Aspetta anche che l'utente scriva la password.
            finish(Path::new("/usr/bin/pkexec"), command, DOWNLOAD_LIMIT).map(drop)
        }
    }
}

fn in_place(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            "non hai il permesso di modificare la cartella di Fucina".into()
        }
        _ => error.to_string(),
    }
}

/// Tutto quanto, in background.
fn update(release: &Release, program: &Path) -> Result<(), String> {
    let place = place(program)?;
    let name = file_name(&place, &release.version)
        .ok_or("non ci sono pacchetti per questo tipo di computer")?;
    let cache = dirs::cache_dir().ok_or("manca la cartella temporanea dell'utente")?;
    // Un nome per ogni copia: due insieme non si devono disturbare.
    let folder = cache.join(format!("developme/aggiornamento-{}", std::process::id()));
    remove(&folder);
    fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let signed = !SIGNING_KEY.is_empty();
    let result = download(release, &name, &folder, signed)
        .and_then(|()| verify_signature(&folder, SIGNING_KEY))
        .and_then(|()| verify(&folder, &name))
        .and_then(|()| install(&place, &folder.join(&name), &folder, &release.version));
    remove(&folder);
    result
}

/// Avvia la copia appena installata, che sopravvive a questa.
fn launch(program: &Path) -> io::Result<()> {
    let is_bundle = |folder: &&Path| folder.extension().is_some_and(|name| name == "app");
    let bundle = (program.ancestors().find(is_bundle)).filter(|_| cfg!(target_os = "macos"));
    let mut command = match bundle {
        Some(bundle) => {
            let mut command = Command::new("/usr/bin/open");
            command.arg("-n").arg(bundle);
            command
        }
        None => Command::new(program),
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

impl Workspace {
    /// All'avvio e poi una volta al giorno. Se qualcosa non va, tace.
    pub fn watch_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(program) = self.updater.program.clone() else {
            return;
        };
        if is_built_here(&program) {
            return;
        }
        // Su Windows la versione precedente si può cancellare solo adesso, quando si è chiusa.
        let old = beside(&program, "vecchia");
        let timer = cx.background_executor().timer(Duration::from_secs(5));
        cx.background_spawn(async move {
            timer.await;
            remove(&old);
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let mut trigger = Trigger::Startup;
            loop {
                let asked = this.update_in(cx, |this, window, cx| {
                    if cx.global::<Settings>().preferences().check_updates {
                        this.look_for_update(trigger, window, cx);
                    }
                });
                if asked.is_err() {
                    break;
                }
                trigger = Trigger::Daily;
                cx.background_executor().timer(EVERY).await;
            }
        })
        .detach();
    }

    pub fn check_updates(&mut self, _: &CheckUpdates, window: &mut Window, cx: &mut Context<Self>) {
        match self.updater.state {
            State::Idle => self.look_for_update(Trigger::User, window, cx),
            _ => self.update_clicked(window, cx),
        }
    }

    fn look_for_update(&mut self, trigger: Trigger, window: &mut Window, cx: &mut Context<Self>) {
        if self.updater.state != State::Idle {
            return;
        }
        self.updater.state = State::Checking;
        if trigger == Trigger::User {
            self.show("Cerco aggiornamenti…", false, cx);
        }
        let folders = self.formatters.clone();
        let found = cx.background_spawn(async move { latest(&folders) });
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            this.update_in(cx, |this, window, cx| {
                this.update_found(found, trigger, window, cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn update_found(
        &mut self,
        found: Result<Release, String>,
        trigger: Trigger,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let asked = trigger == Trigger::User;
        self.updater.state = State::Idle;
        match found {
            Ok(release) if is_newer(&release.version) => {
                if asked {
                    let text = format!("È disponibile Fucina {}", release.version);
                    self.show(text, false, cx);
                }
                self.updater.state = State::Available(release);
                if trigger == Trigger::Startup {
                    self.update_clicked(window, cx);
                }
            }
            Ok(_) if asked => self.show(format!("Fucina {CURRENT} è aggiornata"), false, cx),
            Err(error) if asked => {
                self.show(format!("Aggiornamenti non controllati: {error}"), true, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Cosa scrivere nella barra di stato, se c'è qualcosa da fare.
    pub fn update_status(&self) -> Option<String> {
        match &self.updater.state {
            State::Idle | State::Checking => None,
            State::Available(release) => Some(format!("Aggiorna a {}", release.version)),
            State::Installing(version) => Some(format!("Installo {version}…")),
            State::Ready(_) => Some("Riavvia per aggiornare".into()),
        }
    }

    pub fn update_clicked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompting {
            return;
        }
        let (title, detail, accept) = match &self.updater.state {
            State::Idle | State::Checking | State::Installing(_) => return,
            State::Available(release) => (
                format!("Installare Fucina {}?", release.version),
                format!(
                    "Ora hai la {CURRENT}. Puoi continuare a lavorare mentre si scarica; la nuova \
                     versione vale dal prossimo avvio."
                ),
                "Installa",
            ),
            State::Ready(version) => (
                format!("Riavviare per usare Fucina {version}?"),
                "I programmi avviati da Fucina, compresi i terminali, si fermano.".into(),
                "Riavvia",
            ),
        };
        self.prompting = true;
        let buttons = [
            PromptButton::Ok(accept.into()),
            PromptButton::Cancel("Più tardi".into()),
        ];
        let answer = window.prompt(PromptLevel::Info, &title, Some(&detail), &buttons, cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                if answer != Ok(0) {
                    return;
                }
                match &this.updater.state {
                    State::Available(release) => {
                        let release = release.clone();
                        this.install_update(release, window, cx);
                    }
                    State::Ready(_) => this.restart(window, cx),
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }

    fn install_update(&mut self, release: Release, window: &mut Window, cx: &mut Context<Self>) {
        let Some(program) = self.updater.program.clone() else {
            self.show("Non trovo il programma da aggiornare", true, cx);
            return;
        };
        self.updater.state = State::Installing(release.version.clone());
        cx.notify();
        let installing = cx.background_spawn({
            let release = release.clone();
            async move { update(&release, &program) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = installing.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(()) => {
                    this.updater.state = State::Ready(release.version);
                    cx.notify();
                    this.update_clicked(window, cx);
                }
                Err(error) => {
                    // Si può riprovare.
                    this.updater.state = State::Available(release);
                    this.show(format!("Aggiornamento non riuscito: {error}"), true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remove_search_window(cx);
        self.with_changes_handled(self.all_editors(), window, cx, |this, window, cx| {
            let Some(program) = &this.updater.program else {
                return;
            };
            let program = program.clone();
            // La nuova copia la legge subito.
            this.save_session(cx);
            match launch(&program) {
                Ok(()) => window.remove_window(),
                Err(error) => this.show(format!("Riavvio non riuscito: {error}"), true, cx),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answer(tag: &str) -> Value {
        let base = format!("https://github.com/{REPOSITORY}/releases/download/{tag}");
        json!({"tag_name": tag, "assets": [
            {"name": "a.zip", "browser_download_url": format!("{base}/a.zip")},
            {"name": "b.zip", "browser_download_url": "https://example.com/b.zip"},
            {"name": "../c", "browser_download_url": format!("{base}/../c")},
        ]})
    }

    #[test]
    fn only_our_files_and_plain_versions_are_read() {
        let release = parse(&answer("v1.20.3"), None).unwrap();
        assert_eq!(release.version, "1.20.3");
        assert_eq!(release.files.len(), 1);
        for tag in ["1.2.3", "v1.2", "v1.2.3-beta", "v1.+2.3", "v../../x", "v"] {
            assert_eq!(parse(&answer(tag), None), None, "{tag}");
        }
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(numbers("0.10.0") > numbers("0.9.9"));
        assert!(is_newer("999.0.0"));
        assert!(!is_newer(CURRENT));
        assert!(!is_newer("0.0.1"));
    }

    #[test]
    fn a_damaged_file_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        fs::write(folder.join("a.zip"), "abc").unwrap();
        let right = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let list = |text: String| fs::write(folder.join(CHECKSUMS), text).unwrap();
        list(format!("{right}  altro.zip\n{right}  a.zip\n"));
        assert_eq!(verify(folder, "a.zip"), Ok(()));
        list(format!("{right} *a.zip\n"));
        assert_eq!(verify(folder, "a.zip"), Ok(()));
        list(format!("{right}  altro.zip\n"));
        assert!(verify(folder, "a.zip").is_err());
        list(format!("{}  a.zip\n", "0".repeat(64)));
        assert!(verify(folder, "a.zip").is_err());
    }

    /// Una chiave fatta per la prova, da un seme fisso: non firma nessuna release.
    fn test_key(seed: u8) -> (ed25519_dalek::SigningKey, String) {
        let key = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
        let public = key.verifying_key().to_bytes();
        let public = public.iter().map(|byte| format!("{byte:02x}"));
        (key, public.collect())
    }

    #[test]
    fn with_a_key_only_signed_lists_are_trusted() {
        use ed25519_dalek::Signer;
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let right = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let list = format!("{right}  a.zip\n");
        fs::write(folder.join("a.zip"), "abc").unwrap();
        fs::write(folder.join(CHECKSUMS), &list).unwrap();
        let (key, public) = test_key(7);
        let sign =
            |text: &str| fs::write(folder.join(SIGNATURE), key.sign(text.as_bytes()).to_bytes());
        let both =
            |public: &str| verify_signature(folder, public).and_then(|()| verify(folder, "a.zip"));

        // Senza chiave vale come prima, con o senza firma.
        assert_eq!(both(""), Ok(()));
        // Con la chiave la firma deve esserci.
        assert_eq!(both(&public), Err(UNSIGNED.into()));
        sign(&list).unwrap();
        assert_eq!(both(&public), Ok(()));
        assert_eq!(both(""), Ok(()));

        // Chi cambia il pacchetto deve cambiare anche l'elenco, e la firma non vale più.
        fs::write(folder.join("a.zip"), "abd").unwrap();
        assert!(both(&public).is_err());
        let other = sdk::checksum(&folder.join("a.zip")).unwrap();
        fs::write(folder.join(CHECKSUMS), format!("{other}  a.zip\n")).unwrap();
        assert_eq!(
            verify(folder, "a.zip"),
            Ok(()),
            "l'impronta da sola non basta"
        );
        assert!(both(&public).unwrap_err().contains("firma"));
        // Nemmeno la firma di un altro, o una firma a pezzi.
        let (stranger, _) = test_key(8);
        let list = fs::read(folder.join(CHECKSUMS)).unwrap();
        fs::write(folder.join(SIGNATURE), stranger.sign(&list).to_bytes()).unwrap();
        assert!(both(&public).unwrap_err().contains("firma"));
        fs::write(folder.join(SIGNATURE), "corta").unwrap();
        assert!(both(&public).unwrap_err().contains("firma"));
        // Una chiave scritta male non lascia passare niente.
        for wrong in ["zz", &public[..62], &"0".repeat(64), &format!("{public}00")] {
            assert!(verify_signature(folder, wrong).is_err(), "{wrong}");
        }
    }

    /// La firma è quella di `openssl pkeyutl -sign -rawin`, che usa la release: qui con la
    /// seconda prova dell'RFC 8032.
    #[test]
    fn signatures_are_plain_ed25519() {
        let folder = tempfile::tempdir().unwrap();
        let public = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";
        let signature = "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da\
                         085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00";
        let bytes = |text: &str| -> Vec<u8> {
            let pairs = text.as_bytes().chunks(2);
            let byte = |pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
            pairs.map(byte).collect()
        };
        fs::write(folder.path().join(CHECKSUMS), [0x72]).unwrap();
        fs::write(folder.path().join(SIGNATURE), bytes(signature)).unwrap();
        assert_eq!(verify_signature(folder.path(), public), Ok(()));
        fs::write(folder.path().join(CHECKSUMS), [0x73]).unwrap();
        assert!(verify_signature(folder.path(), public).is_err());
    }

    /// Una chiave sbagliata nel programma bloccherebbe ogni aggiornamento.
    #[test]
    fn the_built_in_key_is_absent_or_sound() {
        assert!(signing_key(SIGNING_KEY).is_ok());
    }

    #[test]
    fn unsigned_releases_are_not_even_downloaded() {
        let folder = tempfile::tempdir().unwrap();
        // Indirizzi a cui non risponde nessuno: se li chiedesse, l'errore sarebbe di curl.
        let file = |name: &str| (name.to_owned(), format!("https://localhost:1/{name}"));
        let release = Release {
            version: "9.0.0".into(),
            files: vec![file("a.zip"), file(CHECKSUMS)],
            with_account: None,
        };
        let asked = download(&release, "a.zip", folder.path(), true);
        assert_eq!(asked, Err(UNSIGNED.into()));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_failed_swap_leaves_the_old_program() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("fucina.exe");
        let new = beside(&program, "nuova");
        fs::write(&program, "vecchio").unwrap();
        assert!(swap(&new, &program).is_err());
        assert_eq!(fs::read_to_string(&program).unwrap(), "vecchio");
        fs::write(&new, "nuovo").unwrap();
        swap(&new, &program).unwrap();
        assert_eq!(fs::read_to_string(&program).unwrap(), "nuovo");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    /// Uno script al posto del programma, in un pacchetto fatto come quello vero.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_is_replaced_only_by_one_that_starts() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("bin/fucina");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::write(&program, "vecchio").unwrap();
        let install_from = |script: &str| {
            let work = tempfile::tempdir().unwrap();
            let inside = work.path().join("fucina-9.0.0-linux-x64/usr/bin");
            fs::create_dir_all(&inside).unwrap();
            let new = inside.join("fucina");
            fs::write(&new, script).unwrap();
            fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).unwrap();
            let package = work.path().join("p.tar.gz");
            let paths = [&package, work.path()].map(|path| path.display().to_string());
            let make = ["-czf", &paths[0], "-C", &paths[1], "fucina-9.0.0-linux-x64"];
            finish(Path::new("tar"), &make, Duration::from_secs(20)).unwrap();
            fs::remove_dir_all(work.path().join("fucina-9.0.0-linux-x64")).unwrap();
            let place = Place::Program(program.clone());
            install(&place, &package, work.path(), "9.0.0")
        };
        for wrong in ["#!/bin/sh\nexit 1\n", "#!/bin/sh\necho Fucina 8.0.0\n"] {
            assert!(install_from(wrong).is_err());
            assert_eq!(fs::read_to_string(&program).unwrap(), "vecchio");
        }
        install_from("#!/bin/sh\necho Fucina 9.0.0\n").unwrap();
        assert!(fs::read_to_string(&program).unwrap().contains("9.0.0"));
        assert_eq!(fs::read_dir(program.parent().unwrap()).unwrap().count(), 1);
    }

    #[gpui::test]
    fn a_new_version_shows_in_the_status_bar(cx: &mut gpui::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let (workspace, cx) = crate::tests::open(None, Default::default(), &folder, cx);
        workspace.update_in(cx, |workspace, window, cx| {
            let found = |version: &str| Release {
                version: version.into(),
                files: Vec::new(),
                with_account: None,
            };
            workspace.update_found(Ok(found(CURRENT)), Trigger::User, window, cx);
            assert_eq!(workspace.update_status(), None);
            workspace.update_found(Err("rete assente".into()), Trigger::Startup, window, cx);
            assert_eq!(workspace.update_status(), None);
            workspace.update_found(Ok(found("999.0.0")), Trigger::Daily, window, cx);
            assert_eq!(workspace.update_status().unwrap(), "Aggiorna a 999.0.0");
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("update").is_some());
        assert!(!cx.has_pending_prompt());

        // All'avvio si propone da sola; se si rimanda, resta nella barra di stato.
        workspace.update_in(cx, |workspace, window, cx| {
            let release = Release {
                version: "999.0.0".into(),
                files: Vec::new(),
                with_account: None,
            };
            workspace.update_found(Ok(release), Trigger::Startup, window, cx);
        });
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Più tardi");
        cx.run_until_parked();
        workspace.update(cx, |workspace, _| {
            assert!(!workspace.prompting);
            assert_eq!(workspace.update_status().unwrap(), "Aggiorna a 999.0.0");
        });
    }
}
