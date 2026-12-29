//! I debug adapter che aspettano connessioni TCP: il server è uno e ogni sessione ha la sua.
//!
//! Un server può essere già in ascolto, avviato da altri. Se lo avvia Fucina, la porta la sceglie il sistema: il server parte con la porta 0 e scrive da sé dove ascolta.
//! Così nessun altro programma può prenderla tra la scelta e l'avvio.

use std::{
    io::{self, BufRead, BufReader},
    net::{Shutdown, SocketAddr, TcpStream},
    process::ChildStdin,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use async_channel::{Receiver, Sender};
use developme_plugin_api::Process;
use serde_json::Value;

use crate::{
    browser::Profile,
    framed::{self, Incoming},
    process::{self, Piped, Running},
};

/// Quanto può metterci il server ad ascoltare.
const PATIENCE: Duration = Duration::from_secs(20);
const CONNECT: Duration = Duration::from_secs(5);

/// Lasciandolo cadere, si ferma.
pub struct Server {
    pub running: Running,
    /// Si chiude anche se l'editor finisce male: il server può accorgersene.
    _input: ChildStdin,
    address: Arc<OnceLock<SocketAddr>>,
    /// L'ultimo a cadere, quando il browser si sta già chiudendo.
    pub profile: Option<Arc<Profile>>,
}

impl Server {
    /// Assente finché non ascolta.
    pub fn address(&self) -> Option<SocketAddr> {
        self.address.get().copied()
    }
}

/// Una connessione, che può non essere ancora aperta: i messaggi intanto aspettano.
pub struct Socket {
    pub outgoing: mpsc::Sender<Value>,
    pub incoming: Receiver<Incoming>,
    /// Vero quando la connessione è finita, o non si è aperta.
    pub closed: Arc<AtomicBool>,
}

struct Ends {
    messages: mpsc::Receiver<Value>,
    sender: Sender<Incoming>,
    closed: Arc<AtomicBool>,
    ignored: fn(&Value) -> bool,
}

/// Quanto può metterci chi sta dall'altra parte a chiudere la connessione, dopo i saluti.
pub const FAREWELL: Duration = Duration::from_secs(3);

impl Ends {
    fn new(ignored: fn(&Value) -> bool) -> (Socket, Self) {
        let (outgoing, messages) = mpsc::channel();
        let (sender, incoming) = async_channel::unbounded();
        let closed = Arc::new(AtomicBool::new(false));
        let socket = Socket {
            outgoing,
            incoming,
            closed: closed.clone(),
        };
        let ends = Self {
            messages,
            sender,
            closed,
            ignored,
        };
        (socket, ends)
    }

    /// Trasporta i messaggi finché la connessione è aperta. Restituisce perché è finita.
    fn carry(&mut self, stream: io::Result<TcpStream>) -> String {
        let open = |stream: TcpStream| -> io::Result<_> {
            stream.set_nodelay(true)?;
            stream.set_write_timeout(Some(FAREWELL))?;
            Ok((stream.try_clone()?, stream))
        };
        let (input, output) = match stream.and_then(open) {
            Ok(streams) => streams,
            Err(error) => return format!("connessione non riuscita: {error}"),
        };
        let messages = std::mem::replace(&mut self.messages, mpsc::channel().1);
        let (_finished, end) = mpsc::channel::<()>();
        thread::spawn(move || {
            framed::write_all(&input, &messages);
            // Tocca a lui chiudere: debugpy, se resta solo mentre risponde, smette di
            // ascoltare.
            end.recv_timeout(FAREWELL).ok();
            input.shutdown(Shutdown::Both).ok();
        });
        let mut output = BufReader::new(output);
        let problem = framed::read_all(&mut output, &self.sender, self.ignored);
        if self.sender.is_closed() {
            // Nessuno ascolta più, ma l'adapter sta ancora chiudendo il programma.
            io::copy(&mut output, &mut io::sink()).ok();
        }
        problem.unwrap_or_default()
    }

    fn close(self, reason: String) {
        self.closed.store(true, Ordering::Relaxed);
        self.sender.send_blocking(Incoming::Closed(reason)).ok();
    }
}

/// Una connessione a un server che ascolta già.
pub fn connect(address: SocketAddr, ignored: fn(&Value) -> bool) -> Socket {
    carry(move || open(address), ignored)
}

/// Una connessione già aperta.
pub fn adopt(stream: TcpStream, ignored: fn(&Value) -> bool) -> Socket {
    carry(move || Ok(stream), ignored)
}

fn open(address: SocketAddr) -> io::Result<TcpStream> {
    TcpStream::connect_timeout(&address, CONNECT)
}

fn carry(
    stream: impl FnOnce() -> io::Result<TcpStream> + Send + 'static,
    ignored: fn(&Value) -> bool,
) -> Socket {
    let (socket, mut ends) = Ends::new(ignored);
    thread::spawn(move || {
        let reason = ends.carry(stream());
        ends.close(reason);
    });
    socket
}

/// Avvia il server e ci si collega appena ascolta. Non aspetta: gli errori arrivano come
/// [`Incoming::Closed`].
pub fn start(process: &Process, ignored: fn(&Value) -> bool) -> io::Result<(Server, Socket)> {
    let Piped {
        running,
        input,
        output,
        errors,
    } = process::pipe(process)?;
    let (found, listening) = mpsc::channel();
    thread::spawn(move || {
        // Fino in fondo: con l'uscita piena il server si fermerebbe.
        for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
            if let Some(address) = listening_at(&String::from_utf8_lossy(&line)) {
                found.send(address).ok();
            }
        }
    });
    let address = Arc::new(OnceLock::new());
    let known = address.clone();
    let (socket, mut ends) = Ends::new(ignored);
    thread::spawn(move || {
        let reason = match listening.recv_timeout(PATIENCE) {
            Ok(address) => {
                known.set(address).ok();
                ends.carry(open(address))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => "non risponde".to_owned(),
            Err(mpsc::RecvTimeoutError::Disconnected) => String::new(),
        };
        // Se il server è finito, il motivo è tra i suoi errori.
        let errors = errors.recv_timeout(Duration::from_millis(500));
        let error = errors.ok().and_then(|errors| problem(&errors));
        ends.close(error.unwrap_or(reason));
    });
    let server = Server {
        running,
        _input: input,
        address,
        profile: None,
    };
    Ok((server, socket))
}

/// Per esempio `Debug server listening at 127.0.0.1:8123`.
fn listening_at(line: &str) -> Option<SocketAddr> {
    let (_, address) = line.split_once("listening at ")?;
    address.trim().parse().ok()
}

/// La riga che spiega. Node mette la causa prima dello stack, non alla fine.
fn problem(errors: &str) -> Option<String> {
    let mut lines = errors.lines().map(str::trim);
    let cause = lines.clone().find(|line| line.contains("Error: "));
    let line = cause.or_else(|| lines.rfind(|line| !line.is_empty()));
    line.map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::{io::Write, net::TcpListener};

    use serde_json::json;

    use super::*;

    #[test]
    fn the_server_says_where_it_listens() {
        let address = listening_at("Debug server listening at 127.0.0.1:8123\r");
        assert_eq!(address, Some(([127, 0, 0, 1], 8123).into()));
        for other in ["", "Debug server listening at /tmp/x", "127.0.0.1:1"] {
            assert_eq!(listening_at(other), None);
        }
        let errors = "node:net:2302\nError: listen EACCES: 22\n    at x\n}\n\nNode.js v24\n";
        assert_eq!(problem(errors).unwrap(), "Error: listen EACCES: 22");
        assert_eq!(problem("uno\ndue\n\n").unwrap(), "due");
        assert_eq!(problem("\n"), None);
    }

    #[test]
    fn messages_wait_for_the_connection() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let socket = connect(listener.local_addr().unwrap(), |_| false);
        socket.outgoing.send(json!({"n": 1})).unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        assert_eq!(framed::read(&mut reader).unwrap(), Some(json!({"n": 1})));
        stream.write_all(b"Content-Length: 2\r\n\r\n{}").unwrap();
        let first = socket.incoming.recv_blocking().unwrap();
        assert!(matches!(first, Incoming::Message(message) if message == json!({})));
        assert!(!socket.closed.load(Ordering::Relaxed));
        drop((stream, reader));
        let last = socket.incoming.recv_blocking().unwrap();
        assert!(matches!(last, Incoming::Closed(_)));
        assert!(socket.closed.load(Ordering::Relaxed));
    }

    #[cfg(unix)]
    #[test]
    fn a_server_that_does_not_start_is_explained() {
        let (program, arguments) = process::shell("echo 'Error: porta occupata' >&2; echo }  >&2");
        let process = Process {
            program,
            arguments,
            directory: std::env::temp_dir(),
            ..Process::default()
        };
        let (server, socket) = start(&process, |_| false).unwrap();
        let Ok(Incoming::Closed(reason)) = socket.incoming.recv_blocking() else {
            panic!("aperta");
        };
        assert_eq!(reason, "Error: porta occupata");
        assert_eq!(server.address(), None);
    }
}
