//! Programmi esterni: comandi brevi dei plugin e processi con output in diretta.

use std::{
    io::{self, Read, Write},
    process::{Child, Command, ExitStatus, Output, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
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
            // Il programma può finire senza leggere tutto: conta il suo esito.
            stdin.write_all(process.input.as_bytes()).ok();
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
    Finished { success: bool, summary: String },
}

/// Un processo in corso. Lasciandolo cadere, lo si ferma con tutti i suoi figli.
pub struct Running {
    /// `None` quando è finito: da lì in poi il suo pid può essere di altri.
    child: Arc<Mutex<Option<Child>>>,
}

impl Running {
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
        let (success, summary) = match status {
            Ok(status) => (status.success(), format!("Terminato: {status}")),
            Err(error) => (false, format!("Esito sconosciuto: {error}")),
        };
        sender
            .send_blocking(StreamEvent::Finished { success, summary })
            .ok();
    });
    Ok((Running { child }, receiver))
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
struct Cleaner {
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
    fn clean(&mut self, text: &str) -> String {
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
