//! Il browser in cui esaminare una pagina web: quello installato, con un profilo tutto suo.
//!
//! Chrome, Chromium ed Edge sono gli unici che js-debug sa guidare. Fucina non ne contiene e non
//! ne scarica nessuno.

use std::{
    env,
    fs::{self, DirBuilder, File},
    io::{self, Read},
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::clone_project::find_program;

/// La variabile che indica il browser da usare, come in altri strumenti di sviluppo.
pub const VARIABLE: &str = "CHROME_PATH";

const NAMES: [&str; 6] = [
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "microsoft-edge",
    "microsoft-edge-stable",
];
/// I nomi con cui flatpak li mette tra i programmi.
const FLATPAKS: [&str; 3] = [
    "com.google.Chrome",
    "org.chromium.Chromium",
    "com.microsoft.Edge",
];

#[derive(Debug, PartialEq)]
pub struct Browser {
    pub program: PathBuf,
}

impl Browser {
    /// Il tipo di debug di js-debug.
    pub fn adapter(&self) -> &'static str {
        let name = self.program.file_name().unwrap_or_default();
        let name = name.to_string_lossy().to_lowercase();
        match name.contains("edge") {
            true => "pwa-msedge",
            false => "pwa-chrome",
        }
    }
}

/// `chosen` è il valore di [`VARIABLE`], se c'è. Altrimenti si cerca in `folders`, e poi dove li
/// mettono i loro programmi di installazione.
pub fn find(chosen: Option<&str>, folders: &[PathBuf]) -> Result<Browser, String> {
    if let Some(chosen) = chosen.filter(|chosen| !chosen.is_empty()) {
        let program = PathBuf::from(chosen);
        return match program.is_absolute() && program.is_file() {
            true => Ok(Browser { program }),
            false => Err(format!("{VARIABLE} non indica un browser: {chosen}")),
        };
    }
    find_in(folders, &usual_places())
}

fn find_in(folders: &[PathBuf], places: &[PathBuf]) -> Result<Browser, String> {
    let named = NAMES.iter().flat_map(|name| {
        // Un nome può stare in più cartelle, e solo una contenere quello che va bene.
        let folders = folders.iter().map(std::slice::from_ref);
        folders.filter_map(|folder| find_program(name, folder))
    });
    let placed = places.iter().filter(|path| path.is_file()).cloned();
    let mut isolated = (folders.iter())
        .any(|folder| (FLATPAKS.iter()).any(|name| folder.join(name).exists()))
        || flatpak_folders().iter().any(|folder| {
            let mut names = FLATPAKS.iter();
            names.any(|name| folder.join(name).exists())
        });
    for program in named.chain(placed) {
        if is_isolated(&program) {
            isolated = true;
        } else {
            return Ok(Browser { program });
        }
    }
    let mut error = "manca un browser: installa Google Chrome, Chromium o Microsoft Edge, oppure \
                     indica il programma con CHROME_PATH tra le variabili d'ambiente"
        .to_owned();
    if isolated {
        error += ". Quelli installati come snap o flatpak non sono previsti: sono isolati dal \
                  resto del sistema";
    }
    Err(error)
}

fn flatpak_folders() -> Vec<PathBuf> {
    if !cfg!(target_os = "linux") {
        return Vec::new();
    }
    let own = dirs::data_local_dir().map(|data| data.join("flatpak/exports/bin"));
    let shared = PathBuf::from("/var/lib/flatpak/exports/bin");
    own.into_iter().chain([shared]).collect()
}

fn usual_places() -> Vec<PathBuf> {
    if cfg!(windows) {
        let variables = ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"];
        let folders = variables.iter().filter_map(env::var_os);
        let folders: Vec<_> = folders.map(PathBuf::from).collect();
        let programs = [
            r"Google\Chrome\Application\chrome.exe",
            r"Chromium\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
        ];
        let places = programs.iter();
        places
            .flat_map(|program| folders.iter().map(move |folder| folder.join(program)))
            .collect()
    } else if cfg!(target_os = "macos") {
        let own = dirs::home_dir().map(|home| home.join("Applications"));
        let folders: Vec<_> = [PathBuf::from("/Applications")]
            .into_iter()
            .chain(own)
            .collect();
        let names = ["Google Chrome", "Chromium", "Microsoft Edge"];
        let places = names.iter().flat_map(|name| {
            let program = format!("{name}.app/Contents/MacOS/{name}");
            let folders = folders.iter();
            folders.map(move |folder| folder.join(&program))
        });
        places.collect()
    } else {
        ["/opt/google/chrome/chrome", "/opt/microsoft/msedge/msedge"]
            .map(PathBuf::from)
            .into()
    }
}

/// Uno snap o un flatpak, anche dietro a un breve script come quello di Ubuntu. Non vedono le
/// cartelle temporanee del sistema, dove sta il profilo.
fn is_isolated(program: &Path) -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    let real = fs::canonicalize(program).unwrap_or_else(|_| program.to_owned());
    let inside = |path: &Path| path.starts_with("/snap") || path.ends_with("bin/snap");
    if inside(program) || inside(&real) {
        return true;
    }
    let mut start = Vec::new();
    let Ok(file) = File::open(&real) else {
        return false;
    };
    file.take(8 * 1024).read_to_end(&mut start).ok();
    let start = String::from_utf8_lossy(&start);
    start.starts_with("#!") && (start.contains("/snap/bin/") || start.contains("flatpak run"))
}

/// Un profilo nuovo e vuoto: quello dell'utente non si tocca. Lasciandolo cadere, si cancella.
#[derive(Debug)]
pub struct Profile(PathBuf);

impl Profile {
    pub fn new() -> io::Result<Self> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.unwrap_or_default().as_nanos();
        let name = format!("fucina-browser-{}-{now}", std::process::id());
        let folder = env::temp_dir().join(name);
        #[cfg_attr(not(unix), expect(unused_mut))]
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        // Se esiste già è di qualcun altro, e l'errore lo dice.
        builder.create(&folder)?;
        Ok(Self(folder))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        // Il browser che si sta chiudendo può ancora scriverci, o su Windows tenerlo occupato.
        for _ in 0..40 {
            fs::remove_dir_all(&self.0).ok();
            if !self.0.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_are_removed() {
        let profile = Profile::new().unwrap();
        let other = Profile::new().unwrap();
        assert_ne!(profile.path(), other.path());
        let folder = profile.path().to_owned();
        fs::create_dir(folder.join("Default")).unwrap();
        fs::write(folder.join("Default/Cookies"), "x").unwrap();
        drop(profile);
        assert!(!folder.exists() && other.path().exists());
    }

    #[test]
    fn the_adapter_depends_on_the_browser() {
        for (program, expected) in [
            ("google-chrome", "pwa-chrome"),
            ("Microsoft Edge", "pwa-msedge"),
            ("msedge.exe", "pwa-msedge"),
        ] {
            let browser = Browser {
                program: program.into(),
            };
            assert_eq!(browser.adapter(), expected);
        }
    }

    #[test]
    fn installed_browsers_are_found() {
        let folder = tempfile::tempdir().unwrap();
        let bin = folder.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let folders = [folder.path().join("manca"), bin.clone()];
        let error = find_in(&folders, &[]).unwrap_err();
        assert!(error.contains("installa Google Chrome"), "{error}");

        let place = folder.path().join("chrome");
        fs::write(&place, "").unwrap();
        let places = [folder.path().join("altro"), place.clone()];
        let found = |folders: &[PathBuf]| find_in(folders, &places).unwrap().program;
        assert_eq!(found(&folders), place);
        let named = bin.join(format!("chromium{}", env::consts::EXE_SUFFIX));
        fs::write(&named, "").unwrap();
        assert_eq!(found(&folders), named);

        let chosen = find(place.to_str(), &folders).unwrap();
        assert_eq!(chosen.program, place);
        let error = find(Some("chrome"), &folders).unwrap_err();
        assert!(error.contains("CHROME_PATH"), "{error}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn isolated_browsers_are_explained() {
        let folder = tempfile::tempdir().unwrap();
        let folders = [folder.path().to_owned()];
        let script = "#!/bin/sh\nexec /snap/bin/chromium \"$@\"\n";
        fs::write(folder.path().join("chromium-browser"), script).unwrap();
        let error = find_in(&folders, &[]).unwrap_err();
        assert!(error.contains("snap o flatpak"), "{error}");
        let script = "#!/bin/sh\nexec /usr/lib/chromium/chromium \"$@\"\n";
        fs::write(folder.path().join("chromium-browser"), script).unwrap();
        assert!(find_in(&folders, &[]).is_ok());
    }
}
