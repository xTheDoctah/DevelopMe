//! Programmi esterni: comandi brevi dei plugin e processi con output in diretta.

use std::{
    io::{self, BufRead, Read, Write},
    process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Output, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use developme_plugin_api::{Process, ProcessOutput};

fn command(process: &Process) -> Command {
    let mut command = Command::new(&process.program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
        // `cmd` non capisce le virgolette aggiunte da Rust.
        if process.program == "cmd" {
            for argument in &process.arguments {
                command.raw_arg(argument);
            }
        } else {
            command.args(&process.arguments);
        }
    }
    #[cfg(not(windows))]
    command.args(&process.arguments);
    command
        .current_dir(&process.directory)
        .envs(process.environment.iter().cloned())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Attende la fine: va chiamata in background.
pub fn run(process: &Process) -> ProcessOutput {
    let execute = || -> io::Result<Output> {
        let mut child = command(process).spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            // In un thread: un programma che scrive molto prima di aver letto tutto resterebbe
            // fermo, e questo con lui. Può anche finire senza leggere: conta il suo esito.
            let input = process.input.clone();
            thread::spawn(move || stdin.write_all(input.as_bytes()).ok());
        }
        child.wait_with_output()
    };
    match execute() {
        Ok(output) => ProcessOutput {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        },
        Err(error) => ProcessOutput {
            success: false,
            stdout: String::new(),
            stderr: format!("{}: {error}", process.program),
        },
    }
}

pub enum Limited {
    TimedOut,
    Finished {
        success: bool,
        stdout: Vec<u8>,
        stderr: String,
    },
}

/// Come [`run`], ma dopo `limit` ferma il programma e i suoi figli.
pub fn run_for(process: &Process, limit: Duration) -> io::Result<Limited> {
    let end = Instant::now() + limit;
    let mut command = command(process);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let input = process.input.clone();
        thread::spawn(move || stdin.write_all(input.as_bytes()).ok());
    }
    let read = |output: Option<Box<dyn Read + Send>>| {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut output) = output {
                output.read_to_end(&mut bytes).ok();
            }
            sender.send(bytes).ok();
        });
        receiver
    };
    let stdout = read(child.stdout.take().map(|output| Box::new(output) as _));
    let stderr = read(child.stderr.take().map(|output| Box::new(output) as _));
    let child = Arc::new(Mutex::new(Some(child)));
    let running = Running {
        child: child.clone(),
    };
    let (sender, status) = mpsc::channel();
    // Raccoglie il processo anche quando lo si ferma: altrimenti resterebbe in elenco.
    thread::spawn(move || sender.send(wait(&child)).ok());
    let left = || end.saturating_duration_since(Instant::now());
    let finished = (|| {
        let stdout = stdout.recv_timeout(left()).ok()?;
        let stderr = stderr.recv_timeout(left()).ok()?;
        Some((status.recv_timeout(left()).ok()?, stdout, stderr))
    })();
    let Some((status, stdout, stderr)) = finished else {
        running.stop(true);
        return Ok(Limited::TimedOut);
    };
    Ok(Limited::Finished {
        success: status?.success(),
        stdout,
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

/// Una riga di comando da interpretare con la shell del sistema.
pub fn shell(line: &str) -> (String, Vec<String>) {
    if cfg!(windows) {
        ("cmd".into(), vec!["/C".into(), line.into()])
    } else if cfg!(target_os = "macos") {
        // Le app avviate dal Finder non hanno il PATH dell'utente: lo dà la shell di login.
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        (shell, vec!["-l".into(), "-c".into(), line.into()])
    } else {
        ("sh".into(), vec!["-c".into(), line.into()])
    }
}

pub enum StreamEvent {
    Text(String),
    Finished {
        success: bool,
        /// Assente se il programma è stato interrotto.
        code: Option<i32>,
        summary: String,
    },
}

/// Un processo in corso. Lasciandolo cadere, lo si ferma con tutti i suoi figli.
pub struct Running {
    /// `None` quando è finito: da lì in poi il suo pid può essere di altri.
    child: Arc<Mutex<Option<Child>>>,
}

impl Running {
    pub fn finished(&self) -> bool {
        self.child.lock().unwrap().is_none()
    }

    /// `force` non lascia al programma il tempo di chiudersi bene.
    pub fn stop(&self, force: bool) {
        let child = self.child.lock().unwrap();
        let Some(child) = child.as_ref() else {
            return;
        };
        #[cfg(unix)]
        {
            let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
            // SAFETY: `kill` non tocca la memoria. Il processo non è ancora stato atteso,
            // quindi il gruppo creato in `stream` è ancora suo.
            unsafe { libc::kill(-(child.id() as libc::pid_t), signal) };
        }
        #[cfg(windows)]
        {
            // Senza console non c'è una richiesta gentile che funzioni.
            let _ = force;
            let id = child.id().to_string();
            run(&Process {
                program: "taskkill".into(),
                arguments: ["/PID", &id, "/T", "/F"].map(str::to_owned).to_vec(),
                directory: std::env::temp_dir(),
                ..Process::default()
            });
        }
    }
}

impl Running {
    /// Rinuncia a fermarlo: resta in esecuzione anche quando l'editor si chiude.
    pub fn release(self) {
        std::mem::forget(self);
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop(false);
    }
}

pub fn stream(process: &Process) -> io::Result<(Running, Receiver<StreamEvent>)> {
    let mut command = command(process);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    if process.input.is_empty() {
        command.stdin(Stdio::null());
    }
    let mut child = command.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let input = process.input.clone();
        thread::spawn(move || stdin.write_all(input.as_bytes()).ok());
    }
    // Limitato: un programma che scrive troppo in fretta aspetta l'interfaccia.
    let (sender, receiver) = async_channel::bounded(64);
    let (closed, readers) = mpsc::channel();
    let outputs: [Option<Box<dyn Read + Send>>; 2] = [
        child.stdout.take().map(|output| Box::new(output) as _),
        child.stderr.take().map(|output| Box::new(output) as _),
    ];
    for output in outputs.into_iter().flatten() {
        let (sender, closed) = (sender.clone(), closed.clone());
        thread::spawn(move || {
            forward(output, &sender);
            closed.send(()).ok();
        });
    }
    let child = Arc::new(Mutex::new(Some(child)));
    let waiting = child.clone();
    thread::spawn(move || {
        let status = wait(&waiting);
        // Un figlio rimasto in background può tenere aperto l'output: non aspettarlo.
        for _ in 0..2 {
            readers.recv_timeout(Duration::from_millis(500)).ok();
        }
        let code = status.as_ref().ok().and_then(ExitStatus::code);
        let (success, summary) = match status {
            Ok(status) => (status.success(), format!("Terminato: {status}")),
            Err(error) => (false, format!("Esito sconosciuto: {error}")),
        };
        sender
            .send_blocking(StreamEvent::Finished {
                success,
                code,
                summary,
            })
            .ok();
    });
    Ok((Running { child }, receiver))
}

pub enum LineEvent {
    Line(String),
    Finished(ProcessOutput),
}

/// Un programma con cui si dialoga una riga alla volta. Lasciandolo cadere, lo si ferma.
pub struct Conversation {
    _running: Running,
    input: Option<mpsc::Sender<String>>,
}

impl Conversation {
    /// Falso se il programma non legge più.
    pub fn write(&self, text: String) -> bool {
        (self.input.as_ref()).is_some_and(|input| input.send(text).is_ok())
    }
}

pub fn converse(process: &Process) -> io::Result<(Conversation, Receiver<LineEvent>)> {
    let mut command = command(process);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn()?;
    let (input, texts) = mpsc::channel::<String>();
    let stdin = child.stdin.take();
    // In un thread: un programma che non legge non deve bloccare l'interfaccia.
    thread::spawn(move || {
        let Some(mut stdin) = stdin else { return };
        for text in texts {
            if stdin.write_all(text.as_bytes()).is_err() || stdin.flush().is_err() {
                break;
            }
        }
    });
    let input = if process.input.is_empty() {
        Some(input)
    } else {
        input.send(process.input.clone()).ok();
        None
    };
    let (errors, error) = mpsc::channel();
    if let Some(stderr) = child.stderr.take() {
        thread::spawn(move || errors.send(last_part(stderr)).ok());
    }
    let stdout = child.stdout.take();
    let child = Arc::new(Mutex::new(Some(child)));
    let waiting = child.clone();
    let (sender, receiver) = async_channel::bounded(256);
    thread::spawn(move || {
        let mut lines = stdout.map(io::BufReader::new);
        let mut line = Vec::new();
        while let Some(output) = &mut lines {
            line.clear();
            match output.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let text = String::from_utf8_lossy(&line);
            let text = text.trim_end_matches(['\r', '\n']).to_owned();
            if sender.send_blocking(LineEvent::Line(text)).is_err() {
                break;
            }
        }
        // Dopo l'ultima riga, così non se ne perde nessuna.
        let status = wait(&waiting);
        let mut stderr = (error.recv_timeout(Duration::from_millis(500))).unwrap_or_default();
        if let Err(error) = &status {
            stderr += &format!("\n{error}");
        }
        sender
            .send_blocking(LineEvent::Finished(ProcessOutput {
                success: status.is_ok_and(|status| status.success()),
                stdout: String::new(),
                stderr: stderr.trim().to_owned(),
            }))
            .ok();
    });
    let conversation = Conversation {
        _running: Running { child },
        input,
    };
    Ok((conversation, receiver))
}

/// Un programma con cui si dialoga in un formato proprio.
pub struct Piped {
    pub running: Running,
    pub input: ChildStdin,
    pub output: ChildStdout,
    /// La fine di ciò che ha scritto tra gli errori, quando si chiude.
    pub errors: mpsc::Receiver<String>,
}

pub fn pipe(process: &Process) -> io::Result<Piped> {
    let mut command = command(process);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn()?;
    let missing = || io::Error::from(io::ErrorKind::BrokenPipe);
    let input = child.stdin.take().ok_or_else(missing)?;
    let output = child.stdout.take().ok_or_else(missing)?;
    let (sender, errors) = mpsc::channel();
    if let Some(stderr) = child.stderr.take() {
        thread::spawn(move || sender.send(last_part(stderr)).ok());
    }
    let child = Arc::new(Mutex::new(Some(child)));
    let running = Running {
        child: child.clone(),
    };
    // Raccoglie il processo quando finisce.
    thread::spawn(move || wait(&child));
    Ok(Piped {
        running,
        input,
        output,
        errors,
    })
}

/// Legge tutto ma conserva solo la fine, dove di solito c'è l'errore.
fn last_part(mut output: impl Read) -> String {
    const LIMIT: usize = 16 * 1024;
    let mut buffer = [0; 8192];
    let mut last = Vec::new();
    while let Ok(count @ 1..) = output.read(&mut buffer) {
        last.extend_from_slice(&buffer[..count]);
        if last.len() > 2 * LIMIT {
            last.drain(..last.len() - LIMIT);
        }
    }
    String::from_utf8_lossy(&last).into_owned()
}

/// A intervalli, così tra un controllo e l'altro si può fermare il processo.
fn wait(child: &Mutex<Option<Child>>) -> io::Result<ExitStatus> {
    loop {
        {
            let mut child = child.lock().unwrap();
            let status = match child.as_mut() {
                Some(child) => child.try_wait().transpose(),
                None => Some(Err(io::ErrorKind::NotFound.into())),
            };
            if let Some(status) = status {
                *child = None;
                return status;
            }
        }
        thread::sleep(Duration::from_millis(30));
    }
}

fn forward(mut output: impl Read, sender: &Sender<StreamEvent>) {
    let mut buffer = [0; 8192];
    let mut pending = Vec::new();
    let mut cleaner = Cleaner::default();
    while let Ok(count) = output.read(&mut buffer) {
        if count == 0 {
            break;
        }
        pending.extend_from_slice(&buffer[..count]);
        // Un carattere può arrivare a metà: la coda aspetta il prossimo giro.
        let complete = match std::str::from_utf8(&pending) {
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            _ => pending.len(),
        };
        let bytes: Vec<_> = pending.drain(..complete).collect();
        let text = cleaner.clean(&String::from_utf8_lossy(&bytes));
        if !text.is_empty() && sender.send_blocking(StreamEvent::Text(text)).is_err() {
            break;
        }
    }
}

/// Toglie colori e altri comandi da terminale, anche se spezzati tra due letture.
#[derive(Default)]
pub struct Cleaner {
    state: Escape,
    /// Un `\r` di cui non si sa ancora se è seguito da `\n`.
    carriage_return: bool,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Escape {
    #[default]
    None,
    Started,
    /// `ESC [ … lettera`
    Control,
    /// `ESC ] … BEL` oppure `ESC ] … ESC \`
    Title,
    TitleEnd,
}

impl Cleaner {
    pub fn clean(&mut self, text: &str) -> String {
        let mut clean = String::with_capacity(text.len());
        for ch in text.chars() {
            self.state = match (self.state, ch) {
                (Escape::None, '\x1b') => Escape::Started,
                (Escape::None, _) => {
                    if std::mem::take(&mut self.carriage_return) && ch != '\n' {
                        clean.push('\r');
                    }
                    match ch {
                        '\r' => self.carriage_return = true,
                        '\n' | '\t' => clean.push(ch),
                        ch if ch.is_control() => {}
                        ch => clean.push(ch),
                    }
                    Escape::None
                }
                (Escape::Started, '[') => Escape::Control,
                (Escape::Started, ']') => Escape::Title,
                (Escape::Control, '\x20'..='\x3f') => Escape::Control,
                (Escape::Title, '\x07') => Escape::None,
                (Escape::Title, '\x1b') => Escape::TitleEnd,
                (Escape::Title, _) => Escape::Title,
                (Escape::Started | Escape::Control | Escape::TitleEnd, _) => Escape::None,
            };
        }
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_codes_are_removed_even_when_split() {
        let mut cleaner = Cleaner::default();
        assert_eq!(cleaner.clean("\x1b[1;3"), "");
        assert_eq!(cleaner.clean("2mverde\x1b[0m\r"), "verde");
        assert_eq!(cleaner.clean("\n10%\r"), "\n10%");
        assert_eq!(cleaner.clean("20%\x1b]0;titolo\x07!"), "\r20%!");
    }

    #[cfg(unix)]
    #[test]
    fn slow_programs_are_stopped() {
        let run = |line: &str, input: &str| {
            let (program, arguments) = shell(line);
            let process = Process {
                program,
                arguments,
                directory: std::env::temp_dir(),
                input: input.into(),
                ..Process::default()
            };
            run_for(&process, Duration::from_millis(500)).unwrap()
        };
        assert!(matches!(run("sleep 60 & wait", ""), Limited::TimedOut));
        // Più di quanto contengano i canali, letto mentre si scrive.
        let long = "a".repeat(300_000);
        let Limited::Finished { stdout, .. } = run("cat", &long) else {
            panic!("fermato");
        };
        assert_eq!(stdout.len(), long.len());
    }

    /// Più di quanto contenga un canale, in entrambi i versi: scrivendo tutto prima di leggere
    /// non finirebbe mai.
    #[cfg(unix)]
    #[test]
    fn long_input_and_output_do_not_wait_for_each_other() {
        let (program, arguments) = shell("cat");
        let long = "a".repeat(1_000_000);
        let output = run(&Process {
            program,
            arguments,
            directory: std::env::temp_dir(),
            input: long.clone(),
            ..Process::default()
        });
        assert!(output.success, "{}", output.stderr);
        assert_eq!(output.stdout.len(), long.len());
    }

    #[cfg(unix)]
    #[test]
    fn stopping_also_ends_the_children() {
        let (program, arguments) = shell("sleep 60 & echo $!; wait");
        let process = Process {
            program,
            arguments,
            directory: std::env::temp_dir(),
            ..Process::default()
        };
        let (running, events) = stream(&process).unwrap();
        let Ok(StreamEvent::Text(pid)) = events.recv_blocking() else {
            panic!("nessun output");
        };
        let pid: libc::pid_t = pid.trim().parse().unwrap();
        running.stop(false);
        assert!(matches!(
            events.recv_blocking(),
            Ok(StreamEvent::Finished { success: false, .. })
        ));
        // SAFETY: il segnale 0 controlla soltanto se il processo esiste.
        let alive = || unsafe { libc::kill(pid, 0) } == 0;
        for _ in 0..100 {
            if !alive() {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("il figlio è ancora vivo");
    }
}
