//! Creare la cartella di un progetto: in un thread, annullabile, e senza lasciare resti.
//!
//! I file nascono in una cartella di lavoro accanto a quella voluta, che ne prende il nome solo
//! quando è tutto pronto.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use developme_plugin_api::Process;

use crate::process::{self, Running, StreamEvent};

const CANCELLED: &str = "Creazione annullata";
const PAUSE: Duration = Duration::from_millis(20);
/// Quanto può metterci a chiudersi un programma prima di essere forzato.
const FAREWELL: Duration = Duration::from_secs(2);
/// Di ciò che scrive un programma si conserva la fine.
const LOG_LIMIT: usize = 16 * 1024;

pub enum Progress<T> {
    /// L'ultima riga scritta da un programma, o la fase del lavoro.
    Text(String),
    Finished(Result<T, String>),
}

#[derive(Default)]
struct Shared {
    cancelled: AtomicBool,
    running: Mutex<Option<Running>>,
    /// Le cartelle di lavoro, da togliere se il programma si chiude.
    folders: Mutex<Vec<PathBuf>>,
}

/// Un lavoro in corso. Lasciandolo cadere si annulla.
pub struct Job(Arc<Shared>);

impl Drop for Job {
    fn drop(&mut self) {
        self.0.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Job {
    /// Quando l'editor si chiude il thread non fa in tempo a pulire.
    pub fn abort(&self) {
        self.0.cancelled.store(true, Ordering::Relaxed);
        if let Some(running) = self.0.running.lock().unwrap().take() {
            running.stop(true);
        }
        for folder in self.0.folders.lock().unwrap().drain(..) {
            fs::remove_dir_all(folder).ok();
        }
    }
}

/// Ciò che il lavoro usa per dire a che punto è e per sapere se deve smettere.
pub struct Control {
    shared: Arc<Shared>,
    report: Box<dyn Fn(String) + Send>,
}

pub fn spawn<T: Send + 'static>(
    work: impl FnOnce(&Control) -> Result<T, String> + Send + 'static,
) -> (Job, Receiver<Progress<T>>) {
    let shared = Arc::<Shared>::default();
    let (sender, receiver) = async_channel::unbounded();
    let texts: Sender<Progress<T>> = sender.clone();
    let control = Control {
        shared: shared.clone(),
        report: Box::new(move |text| drop(texts.try_send(Progress::Text(text)))),
    };
    thread::spawn(move || {
        let result = work(&control);
        sender.try_send(Progress::Finished(result)).ok();
    });
    (Job(shared), receiver)
}

impl Control {
    /// Per chi non mostra l'avanzamento e non si annulla.
    pub fn detached() -> Self {
        Self {
            shared: Arc::default(),
            report: Box::new(|_| {}),
        }
    }

    pub fn say(&self, text: impl Into<String>) {
        (self.report)(text.into());
    }

    pub fn check(&self) -> Result<(), String> {
        match self.shared.cancelled.load(Ordering::Relaxed) {
            true => Err(CANCELLED.into()),
            false => Ok(()),
        }
    }

    /// Esegue un programma, mostrando ciò che scrive. Restituisce la fine del suo output, e se è
    /// riuscito. Un errore se non parte, se si annulla o se supera `limit`.
    pub fn run(&self, process: &Process, limit: Duration) -> Result<(bool, String), String> {
        self.check()?;
        let (running, events) = process::stream(process)
            .map_err(|error| format!("impossibile avviare {}: {error}", process.program))?;
        *self.shared.running.lock().unwrap() = Some(running);
        let start = Instant::now();
        let mut log = String::new();
        let mut refused = None;
        let success = loop {
            match events.try_recv() {
                Ok(StreamEvent::Text(text)) => {
                    log += &text;
                    if let Some(line) = lines(&log).next_back() {
                        self.say(line);
                    }
                    let mut from = log.len().saturating_sub(LOG_LIMIT);
                    while !log.is_char_boundary(from) {
                        from += 1;
                    }
                    log.drain(..from);
                    continue;
                }
                Ok(StreamEvent::Finished { success, .. }) => break success,
                Err(error) if error.is_closed() => break false,
                Err(_) => {}
            }
            if refused.is_none() {
                let late = start.elapsed() > limit;
                let late = late.then(|| format!("nessun esito dopo {} secondi", limit.as_secs()));
                refused = self.check().err().or(late);
                if refused.is_some() {
                    // Prima con le buone, poi con la forza.
                    self.stop(false);
                    let asked = Instant::now();
                    while asked.elapsed() < FAREWELL && !self.is_finished() {
                        thread::sleep(PAUSE);
                    }
                    self.stop(true);
                }
            }
            thread::sleep(PAUSE);
        };
        self.shared.running.lock().unwrap().take();
        match refused {
            Some(error) => Err(error),
            None => Ok((success, log)),
        }
    }

    fn stop(&self, force: bool) {
        if let Some(running) = self.shared.running.lock().unwrap().as_ref() {
            running.stop(force);
        }
    }

    fn is_finished(&self) -> bool {
        let running = self.shared.running.lock().unwrap();
        running.as_ref().is_none_or(Running::finished)
    }

    /// Una cartella di lavoro nuova dentro `parent`, che se ne va con chi la usa.
    pub fn folder(&self, parent: &Path) -> io::Result<Work<'_>> {
        for number in 0..1000 {
            let path = parent.join(format!(".fucina-{}-{number}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => {
                    self.shared.folders.lock().unwrap().push(path.clone());
                    return Ok(Work {
                        path,
                        control: self,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}

pub struct Work<'a> {
    pub path: PathBuf,
    control: &'a Control,
}

impl Drop for Work<'_> {
    fn drop(&mut self) {
        // Su Windows un programma appena chiuso può tenere ancora i suoi file.
        for _ in 0..10 {
            match fs::remove_dir_all(&self.path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => thread::sleep(PAUSE),
                _ => break,
            }
        }
        let mut folders = self.control.shared.folders.lock().unwrap();
        folders.retain(|folder| *folder != self.path);
    }
}

/// Le righe non vuote di un output, anche quelle riscritte sul posto.
pub fn lines(log: &str) -> impl DoubleEndedIterator<Item = &str> {
    log.split(['\r', '\n'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

// --- La cartella del progetto ---

/// Un errore se in `root` c'è già qualcosa.
pub fn check_free(root: &Path) -> Result<(), String> {
    let used = match fs::read_dir(root) {
        Ok(mut entries) => entries.next().is_some(),
        // Un file, o un collegamento che non porta da nessuna parte.
        Err(_) => fs::symlink_metadata(root).is_ok(),
    };
    match used {
        true => Err(format!("{} esiste già e non è vuota", root.display())),
        false => Ok(()),
    }
}

/// Le cartelle che mancavano sopra il progetto: se poi non serve, si tolgono.
struct Parents(Vec<PathBuf>);

impl Parents {
    fn create(folder: &Path) -> io::Result<Self> {
        let missing = folder.ancestors().take_while(|above| !above.exists());
        let mut missing: Vec<_> = missing.map(Path::to_owned).collect();
        missing.reverse();
        let mut created = Self(Vec::new());
        for folder in missing {
            fs::create_dir(&folder)?;
            created.0.push(folder);
        }
        Ok(created)
    }
}

impl Drop for Parents {
    fn drop(&mut self) {
        // Solo se vuote: intanto qualcun altro può averle usate.
        for folder in self.0.iter().rev() {
            fs::remove_dir(folder).ok();
        }
    }
}

/// Crea `root` con ciò che `fill` mette nella cartella che riceve, dove trova anche quella in cui
/// può lavorare. `fill` restituisce la cartella pronta, dentro quella di lavoro.
pub fn build<T>(
    control: &Control,
    root: &Path,
    fill: impl FnOnce(&Path) -> Result<(PathBuf, T), String>,
) -> Result<T, String> {
    check_free(root)?;
    let parent = root.parent().ok_or("la posizione non è valida")?;
    let explain = |error: io::Error| format!("{}: {error}", parent.display());
    let mut parents = Parents::create(parent).map_err(explain)?;
    let work = control.folder(parent).map_err(explain)?;
    let (ready, made) = fill(&work.path)?;
    control.check()?;
    // Di nuovo: intanto può essere passato qualche minuto.
    check_free(root)?;
    place(&ready, root).map_err(|error| format!("{}: {error}", root.display()))?;
    parents.0.clear();
    Ok(made)
}

/// Dà a `ready` il posto di `root`, che non esiste o è una cartella vuota.
fn place(ready: &Path, root: &Path) -> io::Result<()> {
    if !root.exists() {
        return fs::rename(ready, root);
    }
    // La cartella vuota resta quella, con i suoi permessi.
    let mut moved = Vec::new();
    for entry in fs::read_dir(ready)? {
        let entry = entry?;
        let target = root.join(entry.file_name());
        let result = match fs::symlink_metadata(&target) {
            Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
            Err(_) => fs::rename(entry.path(), &target),
        };
        if let Err(error) = result {
            for (from, target) in moved {
                fs::rename(target, from).ok();
            }
            return Err(error);
        }
        moved.push((entry.path(), target));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }

    fn fill(work: &Path) -> Result<(PathBuf, ()), String> {
        let ready = work.join("pronto");
        fs::create_dir(&ready).unwrap();
        fs::write(ready.join("a.txt"), "a").unwrap();
        Ok((ready, ()))
    }

    #[test]
    fn projects_never_replace_something_else() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let control = Control::detached();
        for name in ["pieno", "vuoto"] {
            fs::create_dir(folder.join(name)).unwrap();
        }
        fs::write(folder.join("pieno/mio.txt"), "mio").unwrap();
        fs::write(folder.join("file"), "mio").unwrap();
        let untouched = |_: &Path| -> Result<(PathBuf, ()), String> { panic!("non va chiamata") };
        for used in ["pieno", "file"] {
            let error = build(&control, &folder.join(used), untouched).unwrap_err();
            assert!(error.contains("esiste già"), "{error}");
        }
        build(&control, &folder.join("vuoto"), fill).unwrap();
        build(&control, &folder.join("a/b/nuovo"), fill).unwrap();
        assert_eq!(names(&folder.join("vuoto")), ["a.txt"]);
        assert_eq!(names(&folder.join("a/b")), ["nuovo"]);
        assert_eq!(names(folder), ["a", "file", "pieno", "vuoto"]);
    }

    #[test]
    fn failures_leave_nothing_behind() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let control = Control::detached();
        let error = build(&control, &folder.join("a/b/nuovo"), |work| {
            fill(work).unwrap();
            Err::<(PathBuf, ()), _>("rotto".into())
        });
        assert_eq!(error, Err("rotto".into()));
        assert!(names(folder).is_empty());

        // Qualcuno ha riempito la cartella mentre si lavorava.
        let root = folder.join("nuovo");
        let error = build(&control, &root, |work| {
            fs::create_dir(&root).unwrap();
            fs::write(root.join("mio.txt"), "mio").unwrap();
            fill(work)
        });
        assert!(error.unwrap_err().contains("esiste già"));
        assert_eq!(names(&root), ["mio.txt"]);
        assert_eq!(names(folder), ["nuovo"]);
    }

    #[cfg(unix)]
    #[test]
    fn cancelling_stops_the_program_and_cleans_up() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("a/nuovo");
        let limited = |limit, line: &'static str| {
            let root = root.clone();
            spawn(move |control| {
                build(control, &root, |work| {
                    let (program, arguments) = process::shell(line);
                    let process = Process {
                        program,
                        arguments,
                        directory: work.to_owned(),
                        ..Process::default()
                    };
                    let (success, log) = control.run(&process, limit)?;
                    Err::<(PathBuf, ()), _>(format!("{success} {}", log.trim()))
                })
            })
        };
        let result = |events: &Receiver<Progress<()>>| loop {
            if let Progress::Finished(result) = events.recv_blocking().unwrap() {
                return result.unwrap_err();
            }
        };
        let long = Duration::from_secs(60);
        let (_job, events) = limited(long, "echo fatto; exit 3");
        assert_eq!(result(&events), "false fatto");

        let (_job, events) = limited(Duration::from_millis(100), "sleep 60 & wait");
        assert!(result(&events).contains("nessun esito"));

        let (job, events) = limited(long, "echo $$; touch mio; sleep 60 & wait");
        let Ok(Progress::Text(pid)) = events.recv_blocking() else {
            panic!("nessun output");
        };
        drop(job);
        assert_eq!(result(&events), CANCELLED);
        // SAFETY: il segnale 0 controlla soltanto se il gruppo esiste.
        let alive = unsafe { libc::kill(-pid.parse::<libc::pid_t>().unwrap(), 0) } == 0;
        assert!(!alive, "restano processi");
        assert!(names(folder.path()).is_empty());
    }
}
