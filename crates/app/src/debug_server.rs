//! I debug adapter che aspettano connessioni: il server è uno e ogni sessione ha la sua.
//!
//! Un server può essere già in ascolto su una porta, avviato da altri. Quello che avvia Fucina
//! non chiede chi si collega, e a chi si collega fa eseguire codice. Su Linux e macOS ascolta
//! quindi su un socket in una cartella che solo l'utente può aprire. Su Windows resta una porta
//! di questo computer, aperta a tutti i suoi programmi: parte con la porta 0 e scrive da sé
//! dove ascolta, così nessun altro può prenderla tra la scelta e l'avvio.

#[cfg(unix)]
use std::{env, fs, os::unix::net::UnixStream, path::PathBuf};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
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
    framed::{self, BACKLOG, Incoming},
    process::{self, Piped, Running},
};

/// Quanto può metterci il server ad ascoltare.
const PATIENCE: Duration = Duration::from_secs(20);
const CONNECT: Duration = Duration::from_secs(5);

/// Dove ascolta un server.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    Network(SocketAddr),
    #[cfg(unix)]
    Local(PathBuf),
}

enum Stream {
    Network(TcpStream),
    #[cfg(unix)]
    Local(UnixStream),
}

impl Stream {
    fn open(place: &Place) -> io::Result<Self> {
        match place {
            Place::Network(address) => {
                TcpStream::connect_timeout(address, CONNECT).map(Self::Network)
            }
            #[cfg(unix)]
            Place::Local(path) => UnixStream::connect(path).map(Self::Local),
        }
    }

    /// Una parte per leggere e una per scrivere.
    fn split(self) -> io::Result<(Self, Self)> {
        let other = match &self {
            Self::Network(stream) => {
                stream.set_nodelay(true)?;
                stream.set_write_timeout(Some(FAREWELL))?;
                Self::Network(stream.try_clone()?)
            }
            #[cfg(unix)]
            Self::Local(stream) => {
                stream.set_write_timeout(Some(FAREWELL))?;
                Self::Local(stream.try_clone()?)
            }
        };
        Ok((self, other))
    }

    fn close(&self) -> io::Result<()> {
        match self {
            Self::Network(stream) => stream.shutdown(Shutdown::Both),
            #[cfg(unix)]
            Self::Local(stream) => stream.shutdown(Shutdown::Both),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Network(stream) => stream.read(buffer),
            #[cfg(unix)]
            Self::Local(stream) => stream.read(buffer),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Network(stream) => stream.write(bytes),
            #[cfg(unix)]
            Self::Local(stream) => stream.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Network(stream) => stream.flush(),
            #[cfg(unix)]
            Self::Local(stream) => stream.flush(),
        }
    }
}

/// La cartella del socket: nessun altro utente può entrarci. Lasciandola cadere, si cancella.
#[cfg(unix)]
struct Private(PathBuf);

#[cfg(unix)]
impl Private {
    /// In `folder`, e dà anche il percorso del socket, che il sistema vuole breve.
    fn new(folder: PathBuf) -> io::Result<(Self, String)> {
        use std::{
            os::unix::{fs::DirBuilderExt, net::SocketAddr},
            sync::atomic::AtomicU32,
            time::{SystemTime, UNIX_EPOCH},
        };
        static LAST: AtomicU32 = AtomicU32::new(0);
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.unwrap_or_default().as_nanos() as u64;
        let number = LAST.fetch_add(1, Ordering::Relaxed);
        let name = format!("fucina-{}-{number}-{now:x}", std::process::id());
        let socket = |folder: &PathBuf| {
            let path = folder.join(&name).join("s");
            let fits = path.is_absolute() && SocketAddr::from_pathname(&path).is_ok();
            path.into_os_string().into_string().ok().filter(|_| fits)
        };
        let short = PathBuf::from("/tmp");
        let (folder, socket) = match socket(&folder) {
            Some(path) => (folder, path),
            None => {
                let path = socket(&short).ok_or(io::ErrorKind::InvalidInput)?;
                (short, path)
            }
        };
        let folder = folder.join(&name);
        // Se c'è già è un errore: qualcuno potrebbe averla preparata.
        fs::DirBuilder::new().mode(0o700).create(&folder)?;
        Ok((Self(folder), socket))
    }
}

#[cfg(unix)]
impl Drop for Private {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

/// Lasciandolo cadere, si ferma.
pub struct Server {
    pub running: Running,
    /// Si chiude anche se l'editor finisce male: il server può accorgersene.
    _input: ChildStdin,
    place: Arc<OnceLock<Place>>,
    #[cfg(unix)]
    _folder: Private,
    /// L'ultimo a cadere, quando il browser si sta già chiudendo.
    pub profile: Option<Arc<Profile>>,
}

impl Server {
    /// Assente finché non ascolta.
    pub fn place(&self) -> Option<&Place> {
        self.place.get()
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
        // Limitato, come in `framed`.
        let (sender, incoming) = async_channel::bounded(BACKLOG);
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
    fn carry(&mut self, stream: io::Result<Stream>) -> String {
        let (mut input, output) = match stream.and_then(Stream::split) {
            Ok(streams) => streams,
            Err(error) => return format!("connessione non riuscita: {error}"),
        };
        let messages = std::mem::replace(&mut self.messages, mpsc::channel().1);
        let (_finished, end) = mpsc::channel::<()>();
        thread::spawn(move || {
            framed::write_all(&mut input, &messages);
            // Tocca a lui chiudere: debugpy, se resta solo mentre risponde, smette di
            // ascoltare.
            end.recv_timeout(FAREWELL).ok();
            input.close().ok();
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
pub fn connect(place: Place, ignored: fn(&Value) -> bool) -> Socket {
    carry(move || Stream::open(&place), ignored)
}

/// Una connessione già aperta.
pub fn adopt(stream: TcpStream, ignored: fn(&Value) -> bool) -> Socket {
    carry(move || Ok(Stream::Network(stream)), ignored)
}

fn carry(
    stream: impl FnOnce() -> io::Result<Stream> + Send + 'static,
    ignored: fn(&Value) -> bool,
) -> Socket {
    let (socket, mut ends) = Ends::new(ignored);
    thread::spawn(move || {
        let reason = ends.carry(stream());
        ends.close(reason);
    });
    socket
}

/// Avvia il server, a cui come ultimi argomenti si dice dove ascoltare, e ci si collega appena è
/// pronto. Non aspetta: gli errori arrivano come [`Incoming::Closed`].
pub fn start(process: &Process, ignored: fn(&Value) -> bool) -> io::Result<(Server, Socket)> {
    let mut process = process.clone();
    #[cfg(unix)]
    let folder = {
        let (folder, socket) = Private::new(env::temp_dir())?;
        process.arguments.push(socket);
        folder
    };
    #[cfg(not(unix))]
    (process.arguments).extend(["0", "127.0.0.1"].map(str::to_owned));
    let Piped {
        running,
        input,
        output,
        errors,
    } = process::pipe(&process)?;
    let (found, listening) = mpsc::channel();
    thread::spawn(move || {
        // Fino in fondo: con l'uscita piena il server si fermerebbe.
        for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
            if let Some(place) = listening_at(&String::from_utf8_lossy(&line)) {
                found.send(place).ok();
            }
        }
    });
    let place = Arc::new(OnceLock::new());
    let known = place.clone();
    let (socket, mut ends) = Ends::new(ignored);
    thread::spawn(move || {
        let reason = match listening.recv_timeout(PATIENCE) {
            Ok(place) => {
                let stream = Stream::open(&place);
                known.set(place).ok();
                ends.carry(stream)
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
        place,
        #[cfg(unix)]
        _folder: folder,
        profile: None,
    };
    Ok((server, socket))
}

/// Per esempio `Debug server listening at 127.0.0.1:8123`, o il percorso di un socket.
fn listening_at(line: &str) -> Option<Place> {
    let (_, place) = line.split_once("listening at ")?;
    let place = place.trim();
    #[cfg(unix)]
    if place.starts_with('/') {
        return Some(Place::Local(place.into()));
    }
    place.parse().ok().map(Place::Network)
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
        let expected = Place::Network(([127, 0, 0, 1], 8123).into());
        assert_eq!(address, Some(expected));
        #[cfg(unix)]
        assert_eq!(
            listening_at("Debug server listening at /tmp/a b/s\n"),
            Some(Place::Local("/tmp/a b/s".into()))
        );
        for other in ["", "Debug server listening at tmp/x", "127.0.0.1:1"] {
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
        let socket = connect(Place::Network(listener.local_addr().unwrap()), |_| false);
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
        assert_eq!(server.place(), None);
    }

    /// Node con un server finto, che sceglie dove ascoltare come `dapDebugServer.js`.
    #[cfg(unix)]
    #[test]
    #[ignore = "serve Node"]
    fn node_listens_on_the_socket() {
        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("server.js");
        let code = "const [, , place = '8123', host] = process.argv;
            const where = isNaN(Number(place)) ? { path: place } : { port: Number(place), host };
            const server = require('net').createServer(client => client.pipe(client));
            server.listen(where, () => {
                const found = server.address();
                console.log(`Debug server listening at ${found.port ?? found}`);
            });";
        fs::write(&script, code).unwrap();
        let process = Process {
            program: "node".into(),
            arguments: vec![
                "-e".into(),
                crate::js_debug::START.into(),
                script.display().to_string(),
            ],
            directory: folder.path().to_owned(),
            ..Process::default()
        };
        let (server, first) = start(&process, |_| false).unwrap();
        let echo = |socket: &Socket| {
            socket.outgoing.send(json!({"n": 1})).unwrap();
            let Ok(Incoming::Message(message)) = socket.incoming.recv_blocking() else {
                panic!("chiusa");
            };
            assert_eq!(message, json!({"n": 1}));
        };
        echo(&first);
        let Some(Place::Local(path)) = server.place().cloned() else {
            panic!("{:?}", server.place());
        };
        // Quella di un processo figlio.
        echo(&connect(Place::Local(path.clone()), |_| false));
        assert!(path.exists());
        drop(server);
        assert!(!path.parent().unwrap().exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_socket_is_only_for_the_user_and_goes_away() {
        use std::os::unix::{fs::PermissionsExt, net::UnixListener};

        let base = tempfile::tempdir().unwrap();
        let (private, socket) = Private::new(base.path().to_owned()).unwrap();
        let folder = private.0.clone();
        assert!(folder.starts_with(base.path()) && socket.starts_with(folder.to_str().unwrap()));
        let mode = fs::metadata(&folder).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);

        // Una seconda connessione, come quelle dei processi figli.
        let listener = UnixListener::bind(&socket).unwrap();
        for n in [1, 2] {
            let client = connect(Place::Local(socket.clone().into()), |_| false);
            client.outgoing.send(json!({ "n": n })).unwrap();
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            assert_eq!(framed::read(&mut reader).unwrap(), Some(json!({ "n": n })));
            stream.write_all(b"Content-Length: 2\r\n\r\n{}").unwrap();
            let first = client.incoming.recv_blocking().unwrap();
            assert!(matches!(first, Incoming::Message(message) if message == json!({})));
        }
        drop(private);
        assert!(!folder.exists());

        // Un percorso troppo lungo per un socket, o che dipende da dove si è.
        let long = base.path().join("x".repeat(120));
        for folder in [long, "relativa".into()] {
            let (private, socket) = Private::new(folder).unwrap();
            assert!(private.0.starts_with("/tmp"));
            assert!(UnixListener::bind(socket).is_ok());
        }
    }
}
