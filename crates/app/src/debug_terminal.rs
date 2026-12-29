//! Il programma sotto esame nel terminale integrato, dove può leggere la tastiera.
//!
//! Alcuni adapter chiedono all'editor di avviarlo lì, con la richiesta `runInTerminal`. gdb
//! invece lo avvia da sé e vuole solo sapere quale terminale dargli.

#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::{io, path::PathBuf};

use alacritty_terminal::{
    event::WindowSize,
    tty::{self, Options, Pty},
};
use gpui::{Context, Window};
use serde_json::{Value, json};

use crate::{docks::TERMINAL, terminal::Terminal, workspace::Workspace};

/// Dicono ai programmi cosa sa fare il terminale.
pub const VARIABLES: [(&str, &str); 3] = [
    ("TERM", "xterm-256color"),
    ("COLORTERM", "truecolor"),
    ("TERM_PROGRAM", "Fucina"),
];

/// Dove legge e scrive il programma sotto esame.
#[derive(Debug)]
pub enum Console {
    /// Scrive nel pannello Debug, e non può leggere.
    Panel,
    /// Nel terminale che chiederà l'adapter.
    Requested,
    /// In questo, che l'adapter conosce già.
    #[cfg(unix)]
    Tty(Tty),
}

impl Console {
    /// Un terminale nuovo, e il comando con cui gdb ci mette il programma.
    #[cfg(unix)]
    pub fn open_tty() -> io::Result<(Self, String)> {
        let (tty, name) = Tty::open()?;
        Ok((Self::Tty(tty), format!("set inferior-tty {name}")))
    }

    #[cfg(not(unix))]
    pub fn open_tty() -> io::Result<(Self, String)> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Cosa mettere in un terminale al posto di una shell.
#[derive(Debug)]
pub enum Job {
    Program(Program),
    #[cfg(unix)]
    Tty(Tty),
}

impl Job {
    /// Con il numero del processo, se lo avvia il terminale.
    pub fn start(&self, size: WindowSize) -> io::Result<(Pty, Option<u32>)> {
        match self {
            Self::Program(program) => program.start(size),
            #[cfg(unix)]
            Self::Tty(tty) => tty.start(size).map(|pty| (pty, None)),
        }
    }
}

/// Un comando chiesto dall'adapter.
#[derive(Debug, PartialEq)]
pub struct Program {
    program: String,
    arguments: Vec<String>,
    directory: Option<PathBuf>,
    /// Da aggiungere a quelle dell'editor, o da togliere se manca il valore.
    environment: Vec<(String, Option<String>)>,
}

impl Program {
    /// Dagli argomenti di `runInTerminal`.
    pub fn parse(request: &Value) -> Result<Self, String> {
        // Fucina non dice di saperlo fare: sarebbe una riga da interpretare con la shell.
        if request["argsCanBeInterpretedByShell"] == true {
            return Err("gli argomenti per la shell non sono previsti da Fucina".into());
        }
        let words = request["args"].as_array().into_iter().flatten();
        let words: Option<Vec<_>> = words.map(|word| word.as_str().map(str::to_owned)).collect();
        let mut words = words.unwrap_or_default().into_iter();
        let program = words.next().filter(|program| !program.is_empty());
        let program = program.ok_or("manca il programma da avviare")?;
        let arguments: Vec<_> = words.collect();
        if arguments.iter().any(|word| word.contains('\0')) || program.contains('\0') {
            return Err("un argomento contiene un carattere nullo".into());
        }
        let extension = program.rsplit('.').next().unwrap_or_default();
        let is_script = ["bat", "cmd"].contains(&extension.to_lowercase().as_str());
        if cfg!(windows) && is_script {
            // Li eseguirebbe `cmd`, che interpreta gli argomenti a modo suo.
            return Err(format!("{program} non si può avviare senza la shell"));
        }
        let directory = request["cwd"].as_str().filter(|cwd| !cwd.is_empty());
        let directory = directory.map(PathBuf::from);
        if let Some(directory) = directory.as_ref().filter(|directory| !directory.is_dir()) {
            return Err(format!("la cartella {} non esiste", directory.display()));
        }
        let environment = request["env"].as_object().into_iter().flatten();
        let environment = environment
            .map(|(name, value)| (name.clone(), value.as_str().map(str::to_owned)))
            .collect();
        Ok(Self {
            program,
            arguments,
            directory,
            environment,
        })
    }

    /// Senza una shell: gli argomenti arrivano al programma come sono.
    fn start(&self, size: WindowSize) -> io::Result<(Pty, Option<u32>)> {
        let mut program = self.program.clone();
        let mut arguments = self.arguments.clone();
        let mut variables: Vec<_> = VARIABLES
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .into();
        let mut removed = Vec::new();
        for (name, value) in &self.environment {
            match value {
                Some(value) => variables.push((name.clone(), value.clone())),
                // Su Windows una variabile vuota vale come assente.
                None if cfg!(windows) => variables.push((name.clone(), String::new())),
                None => removed.extend(["-u".to_owned(), name.clone()]),
            }
        }
        if !removed.is_empty() {
            // `env` diventa il programma: il numero del processo resta lo stesso.
            removed.push(std::mem::replace(&mut program, "/usr/bin/env".into()));
            arguments.splice(0..0, removed);
        }
        if cfg!(windows) {
            // Il programma fa parte della riga di comando, dove gli spazi dividono. Agli
            // argomenti pensa `escape_args`.
            program = format!("\"{program}\"");
        }
        let options = Options {
            shell: Some(tty::Shell::new(program, arguments)),
            working_directory: self.directory.clone(),
            drain_on_exit: true,
            env: variables.into_iter().collect(),
            #[cfg(windows)]
            escape_args: true,
        };
        let pty = tty::new(&options, size, 0)?;
        #[cfg(unix)]
        let id = Some(pty.child().id());
        #[cfg(windows)]
        let id = pty.child_watcher().pid().map(|id| id.get());
        Ok((pty, id))
    }
}

/// Uno pseudoterminale senza un programma: ce ne metterà uno il debugger.
///
/// Chi disegna i terminali sa seguire solo un processo figlio, che però terrebbe per sé il
/// terminale: Ctrl+C non arriverebbe al programma sotto esame. Il figlio è quindi una shell in
/// attesa in un secondo pseudoterminale, che non si vede.
#[cfg(unix)]
#[derive(Debug)]
pub struct Tty {
    /// Il lato dell'editor.
    screen: OwnedFd,
    /// Il lato del programma: finché resta aperto si può leggere ciò che ha scritto.
    program: OwnedFd,
    /// I due lati dell'altro. Chiusi questi, la shell finisce.
    hidden: [OwnedFd; 2],
}

#[cfg(unix)]
impl Tty {
    /// Anche il nome, come `/dev/pts/3`.
    fn open() -> io::Result<(Self, String)> {
        let [screen, program] = open_pty()?;
        let mut name = [0; 256];
        // SAFETY: il descrittore è aperto e la lunghezza è quella del buffer.
        let error =
            unsafe { libc::ttyname_r(program.as_raw_fd(), name.as_mut_ptr().cast(), name.len()) };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error));
        }
        let name = name.split(|&byte: &u8| byte == 0).next();
        let name = String::from_utf8_lossy(name.unwrap_or_default()).into_owned();
        let tty = Self {
            screen,
            program,
            hidden: open_pty()?,
        };
        Ok((tty, name))
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            screen: self.screen.try_clone()?,
            program: self.program.try_clone()?,
            hidden: [self.hidden[0].try_clone()?, self.hidden[1].try_clone()?],
        })
    }

    /// Se c'è ancora un programma che lo ha come terminale.
    pub fn is_used(&self) -> bool {
        // SAFETY: il descrittore è aperto.
        unsafe { libc::tcgetsid(self.screen.as_raw_fd()) > 0 }
    }

    fn start(&self, size: WindowSize) -> io::Result<Pty> {
        let options = Options {
            shell: Some(tty::Shell::new(
                "/bin/sh".into(),
                vec!["-c".into(), "read _".into()],
            )),
            drain_on_exit: true,
            ..Options::default()
        };
        let program = self.hidden[1].try_clone()?;
        let mut pty = tty::from_fd(&options, 0, self.screen.try_clone()?, program)?;
        alacritty_terminal::event::OnResize::on_resize(&mut pty, size);
        Ok(pty)
    }
}

/// Il lato di chi lo mostra e quello del programma. I programmi avviati non li ereditano.
#[cfg(unix)]
fn open_pty() -> io::Result<[OwnedFd; 2]> {
    use std::ptr::null_mut;

    let mut sides = [-1; 2];
    let [screen, program] = &mut sides;
    // SAFETY: i due puntatori sono validi, e gli altri si possono omettere.
    if unsafe { libc::openpty(screen, program, null_mut(), null_mut(), null_mut()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: sono appena stati aperti, e nessun altro li conosce.
    let sides = sides.map(|side| unsafe { OwnedFd::from_raw_fd(side) });
    for side in &sides {
        // SAFETY: il descrittore è aperto.
        if unsafe { libc::fcntl(side.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(sides)
}

/// La sessione ha bisogno di un terminale.
pub struct Wanted {
    pub session: u64,
    /// La connessione da cui arriva la richiesta.
    pub connection: u32,
    /// La richiesta dell'adapter a cui rispondere.
    pub request: Option<i64>,
    pub job: Job,
}

impl Workspace {
    pub fn open_debug_terminal(
        &mut self,
        wanted: &Wanted,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Intanto la sessione può essere finita.
        if !self.debugger.read(cx).is_session(wanted.session) {
            return;
        }
        let name = match &self.selected_run {
            Some(name) => format!("Debug: {name}"),
            None => "Debug".into(),
        };
        let opened = self.terminals.update(cx, |terminals, cx| {
            terminals.add_program(name, wanted, window, cx)
        });
        if opened.is_ok() {
            self.open_tool(TERMINAL, window, cx);
        }
        let answer = opened.map(|id| match id {
            Some(id) => json!({ "processId": id }),
            None => json!({}),
        });
        self.debugger.update(cx, |debugger, cx| {
            debugger.terminal_opened(wanted, answer, cx)
        });
    }
}

impl Terminal {
    /// Il debugger ha finito: il programma ha ancora poco tempo per chiudersi e scrivere le
    /// ultime righe.
    pub fn expire(&mut self, cx: &mut Context<Self>) {
        use std::time::Duration;
        /// Più di quanto aspetta chi chiude l'adapter.
        const STEPS: usize = 80;
        cx.spawn(async move |this, cx| {
            for _ in 0..STEPS {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let Ok(true) = this.read_with(cx, |this, _| this.is_busy()) else {
                    break;
                };
            }
            // Ciò che è già nello pseudoterminale va ancora letto.
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            this.update(cx, |this, cx| this.end(cx)).ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_checked() {
        let request = json!({
            "args": ["/bin/a b", "$x", "'; rm", ""],
            "cwd": "",
            "env": {"A": "1", "B": null},
        });
        let program = Program::parse(&request).unwrap();
        assert_eq!(program.program, "/bin/a b");
        assert_eq!(program.arguments, ["$x", "'; rm", ""]);
        assert_eq!(program.directory, None);
        let expected = [("A".into(), Some("1".into())), ("B".into(), None)];
        assert_eq!(program.environment, expected);
        for wrong in [
            json!({}),
            json!({"args": []}),
            json!({"args": [""]}),
            json!({"args": ["a", 1]}),
            json!({"args": ["a\u{0}"]}),
            json!({"args": ["a"], "cwd": "/non/esiste"}),
            json!({"args": ["a"], "argsCanBeInterpretedByShell": true}),
        ] {
            assert!(Program::parse(&wrong).is_err(), "{wrong}");
        }
    }
}
