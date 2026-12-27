//! Dialogo con i language server, i programmi che analizzano il codice per gli editor.
//!
//! Il protocollo è LSP: messaggi JSON sull'ingresso e sull'uscita del programma, ciascuno
//! preceduto dalla sua lunghezza.

use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Duration,
};

use async_channel::{Receiver, Sender};
use developme_core::Document;
use developme_plugin_api::Process;
use serde_json::{Value, json};

use crate::process::{self, Piped, Running};

/// Oltre, il messaggio non può che essere sbagliato.
const LARGEST_MESSAGE: usize = 64 * 1024 * 1024;
const LARGEST_HEADER: u64 = 8 * 1024;
/// Notifiche per chi sviluppa il server: possono essere molte e lunghe.
const IGNORED: [&str; 3] = ["window/logMessage", "$/progress", "telemetry/event"];

pub enum Incoming {
    Message(Value),
    /// Il server è finito. Contiene l'ultima riga che ha scritto tra gli errori.
    Closed(String),
}

type Answer = Result<Value, String>;

/// Un server in esecuzione. Lasciandolo cadere, lo si ferma.
pub struct Client {
    outgoing: mpsc::Sender<Value>,
    waiting: HashMap<i64, Sender<Answer>>,
    last_request: i64,
    /// Assente nei test.
    _running: Option<Running>,
}

impl Client {
    pub fn start(process: &Process) -> io::Result<(Self, Receiver<Incoming>)> {
        let Piped {
            running,
            input,
            output,
            errors,
        } = process::pipe(process)?;
        let (outgoing, messages) = mpsc::channel();
        // In un thread: un server occupato non deve bloccare l'interfaccia.
        thread::spawn(move || write_all(input, &messages));
        let (sender, incoming) = async_channel::unbounded();
        thread::spawn(move || {
            let problem = read_all(BufReader::new(output), &sender);
            let errors = (errors.recv_timeout(Duration::from_millis(500))).unwrap_or_default();
            let last = errors.lines().map(str::trim).rfind(|line| !line.is_empty());
            let reason = last.map(str::to_owned).or(problem).unwrap_or_default();
            sender.send_blocking(Incoming::Closed(reason)).ok();
        });
        Ok((Self::new(outgoing, Some(running)), incoming))
    }

    fn new(outgoing: mpsc::Sender<Value>, running: Option<Running>) -> Self {
        Self {
            outgoing,
            waiting: HashMap::new(),
            last_request: 0,
            _running: running,
        }
    }

    /// Senza programma: i messaggi inviati finiscono nel canale.
    #[cfg(test)]
    pub fn fake() -> (Self, mpsc::Receiver<Value>) {
        let (outgoing, sent) = mpsc::channel();
        (Self::new(outgoing, None), sent)
    }

    /// Un errore di invio non conta: la chiusura del server arriva come [`Incoming::Closed`].
    fn send(&self, mut message: Value) {
        message["jsonrpc"] = "2.0".into();
        self.outgoing.send(message).ok();
    }

    /// La risposta arriva nel canale, che si chiude se il client cade.
    pub fn request(&mut self, method: &str, params: Value) -> Receiver<Answer> {
        self.last_request += 1;
        let id = self.last_request;
        let (sender, answer) = async_channel::bounded(1);
        // Chi non aspetta più una risposta ha lasciato cadere il suo canale.
        self.waiting.retain(|_, sender| !sender.is_closed());
        self.waiting.insert(id, sender);
        self.send(message(Some(id), method, params));
        answer
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(message(None, method, params));
    }

    /// Risponde a una richiesta del server.
    pub fn respond(&self, id: Value, result: Result<Value, (i64, String)>) {
        self.send(match result {
            Ok(result) => json!({"id": id, "result": result}),
            Err((code, text)) => json!({"id": id, "error": {"code": code, "message": text}}),
        });
    }

    /// Consegna una risposta del server a chi l'ha chiesta.
    pub fn answered(&mut self, message: &Value) {
        let id = message["id"].as_i64();
        let Some(sender) = id.and_then(|id| self.waiting.remove(&id)) else {
            return;
        };
        let answer = match message.get("error") {
            Some(error) => Err(error["message"].as_str().unwrap_or("errore").to_owned()),
            None => Ok(message["result"].clone()),
        };
        sender.try_send(answer).ok();
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Un saluto, se fa in tempo: subito dopo [`Running`] ferma il programma.
        self.send(message(
            Some(self.last_request + 1),
            "shutdown",
            Value::Null,
        ));
        self.send(message(None, "exit", Value::Null));
    }
}

/// Senza `id` è una notifica.
fn message(id: Option<i64>, method: &str, params: Value) -> Value {
    let mut message = json!({"method": method});
    if let Some(id) = id {
        message["id"] = id.into();
    }
    // `null` non è ammesso: chi non ha parametri li omette.
    if !params.is_null() {
        message["params"] = params;
    }
    message
}

fn write_all(mut input: impl Write, messages: &mpsc::Receiver<Value>) {
    for message in messages {
        let body = message.to_string();
        let written = write!(input, "Content-Length: {}\r\n\r\n{body}", body.len());
        if written.and_then(|()| input.flush()).is_err() {
            break;
        }
    }
}

/// Finché il server scrive. Restituisce l'errore che ha interrotto la lettura.
fn read_all(mut output: impl BufRead, sender: &Sender<Incoming>) -> Option<String> {
    loop {
        let message = match read(&mut output) {
            Ok(message) => message?,
            Err(error) => return Some(error.to_string()),
        };
        let method = message["method"].as_str();
        if method.is_some_and(|method| IGNORED.contains(&method)) {
            continue;
        }
        if sender.send_blocking(Incoming::Message(message)).is_err() {
            return None;
        }
    }
}

/// Il prossimo messaggio, o `None` se il server ha chiuso l'uscita.
fn read(output: &mut impl BufRead) -> io::Result<Option<Value>> {
    let invalid = |text: &str| io::Error::new(io::ErrorKind::InvalidData, text);
    let mut length = None;
    loop {
        let mut line = Vec::new();
        let count = (output.by_ref().take(LARGEST_HEADER)).read_until(b'\n', &mut line)?;
        if count == 0 && length.is_none() {
            return Ok(None);
        }
        if line.last() != Some(&b'\n') {
            return Err(invalid("intestazione interrotta"));
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        let (name, value) = (line.split_once(':')).ok_or_else(|| invalid("risposta non valida"))?;
        if name.trim().eq_ignore_ascii_case("content-length") {
            let value = value.trim().parse::<usize>();
            length = Some(value.map_err(|_| invalid("lunghezza non valida"))?);
        }
    }
    let length = length.ok_or_else(|| invalid("lunghezza mancante"))?;
    if length > LARGEST_MESSAGE {
        return Err(invalid("messaggio troppo grande"));
    }
    let mut body = vec![0; length];
    output.read_exact(&mut body)?;
    Ok(Some(serde_json::from_slice(&body)?))
}

// --- Percorsi e posizioni ---

pub fn uri_of(path: &Path) -> String {
    let path = path.to_string_lossy();
    let path = match cfg!(windows) {
        true => path.replace('\\', "/"),
        false => path.into_owned(),
    };
    let mut uri = String::from("file://");
    // `C:/x` diventa `/C:/x`.
    if !path.starts_with('/') {
        uri.push('/');
    }
    for byte in path.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                uri.push(byte.into())
            }
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

pub fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let encoded = rest.strip_prefix("localhost").unwrap_or(rest);
    if !encoded.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(encoded.len());
    let mut left = encoded.bytes();
    while let Some(byte) = left.next() {
        bytes.push(match byte {
            b'%' => {
                let mut digit = || char::from(left.next()?).to_digit(16);
                (digit()? * 16 + digit()?) as u8
            }
            _ => byte,
        });
    }
    let path = String::from_utf8(bytes).ok()?;
    Some(match drive(&path) {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(path),
    })
}

/// Su Windows, `/c:/x` come `C:\x`: i server scrivono la lettera in modi diversi.
fn drive(path: &str) -> Option<String> {
    let rest = path.strip_prefix('/').filter(|_| cfg!(windows))?;
    let (letter, tail) = rest.split_once(':')?;
    let is_drive = letter.len() == 1 && letter.as_bytes()[0].is_ascii_alphabetic();
    is_drive.then(|| format!("{}:{}", letter.to_uppercase(), tail.replace('/', "\\")))
}

/// Riga e colonna da 0, la seconda in unità UTF-16.
pub fn position(document: &Document, offset: usize) -> Value {
    let offset = document.clip(offset);
    let line = document.line_of(offset);
    let start = document.to_utf16(document.line_start(line));
    json!({"line": line, "character": document.to_utf16(offset) - start})
}

/// Oltre la fine della riga o del testo, si ferma lì.
pub fn offset(document: &Document, position: &Value) -> Option<usize> {
    let line = usize::try_from(position["line"].as_u64()?).ok()?;
    let character = usize::try_from(position["character"].as_u64()?).ok()?;
    if line >= document.line_count() {
        return Some(document.len());
    }
    let start = document.line_start(line);
    let end = start + document.line_text(line).len();
    let offset = document.from_utf16(document.to_utf16(start).saturating_add(character));
    Some(offset.min(end))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Consegna un byte alla volta.
    struct Slow<'a>(&'a [u8]);

    impl Read for Slow<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let Some((first, rest)) = self.0.split_first() else {
                return Ok(0);
            };
            buffer[0] = *first;
            self.0 = rest;
            Ok(1)
        }
    }

    fn messages(output: impl BufRead) -> (Vec<Value>, Option<String>) {
        let (sender, receiver) = async_channel::unbounded();
        let problem = read_all(output, &sender);
        drop(sender);
        let mut found = Vec::new();
        while let Ok(Incoming::Message(message)) = receiver.recv_blocking() {
            found.push(message);
        }
        (found, problem)
    }

    fn framed(values: &[Value]) -> Vec<u8> {
        let (sender, receiver) = mpsc::channel();
        for value in values {
            sender.send(value.clone()).unwrap();
        }
        drop(sender);
        let mut bytes = Vec::new();
        write_all(&mut bytes, &receiver);
        bytes
    }

    #[test]
    fn messages_are_split_wherever_they_arrive() {
        let sent = [
            json!({"method": "a", "params": "è😀"}),
            json!({"id": 1, "result": null}),
        ];
        let bytes = framed(&sent);
        assert_eq!(messages(bytes.as_slice()), (sent.to_vec(), None));
        let slow = BufReader::with_capacity(1, Slow(&bytes));
        assert_eq!(messages(slow), (sent.to_vec(), None));

        let noisy = framed(&[json!({"method": "window/logMessage"}), sent[0].clone()]);
        assert_eq!(messages(noisy.as_slice()).0, sent[..1]);
        let other = b"content-type: x\r\nCONTENT-LENGTH:2\r\n\r\n{}";
        assert_eq!(messages(&other[..]), (vec![json!({})], None));
    }

    #[test]
    fn invalid_messages_end_the_reading() {
        for bytes in [
            "ciao\n",
            "Content-Length: x\r\n\r\n{}",
            "Content-Length: 99999999999\r\n\r\n{}",
            "Content-Length: 9\r\n\r\n{}",
            "Content-Length: 2\r\n",
            "Content-Length: 2\r\n\r\n{!",
            "X: 1\r\n\r\n{}",
        ] {
            let (found, problem) = messages(bytes.as_bytes());
            assert!(found.is_empty() && problem.is_some(), "{bytes:?}");
        }
    }

    #[test]
    fn answers_reach_who_asked() {
        let (mut client, sent) = Client::fake();
        let first = client.request("uno", json!({"x": 1}));
        let second = client.request("due", Value::Null);
        let expected = json!({"jsonrpc": "2.0", "id": 1, "method": "uno", "params": {"x": 1}});
        assert_eq!(sent.recv().unwrap(), expected);
        assert!(sent.recv().unwrap().get("params").is_none());
        client.answered(&json!({"id": 2, "error": {"code": 1, "message": "no"}}));
        client.answered(&json!({"id": 7, "result": 1}));
        assert_eq!(second.try_recv().unwrap(), Err("no".into()));
        drop(client);
        assert!(first.is_closed());
        assert_eq!(sent.recv().unwrap()["method"], "shutdown");
        assert_eq!(sent.recv().unwrap()["method"], "exit");
    }

    #[test]
    fn paths_become_addresses_and_back() {
        let path = match cfg!(windows) {
            true => "C:\\Mio progetto\\è#1%.ts",
            false => "/Mio progetto/è#1%.ts",
        };
        let uri = uri_of(Path::new(path));
        assert!(uri.ends_with("/Mio%20progetto/%C3%A8%231%25.ts"), "{uri}");
        assert_eq!(path_of(&uri).as_deref(), Some(Path::new(path)));
        if cfg!(windows) {
            assert_eq!(path_of("file:///c%3A/x"), Some("C:\\x".into()));
        }
        for wrong in ["untitled:1", "file:///%", "file:///%zz", "file://altro/x"] {
            assert_eq!(path_of(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn positions_count_utf16_units() {
        let document = Document::new("\tè😀x\nfine");
        let after = "\tè😀".len();
        assert_eq!(
            position(&document, after),
            json!({"line": 0, "character": 4})
        );
        let at = |line, character| {
            offset(&document, &json!({"line": line, "character": character})).unwrap()
        };
        assert_eq!(at(0, 4), after);
        assert_eq!(at(0, 99), after + 1);
        assert_eq!(at(1, 1), after + 3);
        assert_eq!(at(9, 0), document.len());
        assert_eq!(offset(&document, &Value::Null), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_closed_program_tells_why() {
        let (program, arguments) = process::shell(
            "printf 'Content-Length: 2\\r\\n\\r\\n{}'; echo prima >&2; echo rotto >&2",
        );
        let process = Process {
            program,
            arguments,
            directory: std::env::temp_dir(),
            ..Process::default()
        };
        let (_client, incoming) = Client::start(&process).unwrap();
        assert!(matches!(incoming.recv_blocking(), Ok(Incoming::Message(_))));
        let Ok(Incoming::Closed(reason)) = incoming.recv_blocking() else {
            panic!("ancora aperto");
        };
        assert_eq!(reason, "rotto");
    }
}
