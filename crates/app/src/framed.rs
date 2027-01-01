//! Messaggi JSON sull'ingresso e sull'uscita di un programma, ciascuno preceduto dalla sua
//! lunghezza. Così parlano sia i language server sia i debugger.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    sync::mpsc,
    thread,
    time::Duration,
};

use async_channel::{Receiver, Sender};
use developme_plugin_api::Process;
use serde_json::Value;

use crate::process::{self, Piped, Running};

/// Oltre, il messaggio non può che essere sbagliato.
const LARGEST_MESSAGE: usize = 64 * 1024 * 1024;
const LARGEST_HEADER: u64 = 8 * 1024;
/// Quanti messaggi l'interfaccia può avere in arretrato prima di far aspettare il programma.
pub const BACKLOG: usize = 500;

pub enum Incoming {
    Message(Value),
    /// Il programma è finito. Contiene l'ultima riga che ha scritto tra gli errori.
    Closed(String),
}

pub struct Connection {
    pub running: Running,
    /// Chiudendolo si chiude l'ingresso del programma.
    pub outgoing: mpsc::Sender<Value>,
    pub incoming: Receiver<Incoming>,
}

/// I messaggi per cui `ignored` è vero non arrivano.
pub fn start(process: &Process, ignored: fn(&Value) -> bool) -> io::Result<Connection> {
    let Piped {
        running,
        input,
        output,
        errors,
    } = process::pipe(process)?;
    let (outgoing, messages) = mpsc::channel();
    // In un thread: un programma occupato non deve bloccare l'interfaccia.
    thread::spawn(move || write_all(input, &messages));
    // Limitato: un programma che scrive troppo in fretta aspetta l'interfaccia. Chi smette di
    // leggere deve chiudere il canale, altrimenti il programma resterebbe fermo a scrivere.
    let (sender, incoming) = async_channel::bounded(BACKLOG);
    thread::spawn(move || {
        let mut output = BufReader::new(output);
        let problem = read_all(&mut output, &sender, ignored);
        if sender.is_closed() {
            // Nessuno ascolta più, ma con l'uscita chiusa il programma non finirebbe bene.
            io::copy(&mut output, &mut io::sink()).ok();
            return;
        }
        let errors = (errors.recv_timeout(Duration::from_millis(500))).unwrap_or_default();
        let last = errors.lines().map(str::trim).rfind(|line| !line.is_empty());
        let reason = last.map(str::to_owned).or(problem).unwrap_or_default();
        sender.send_blocking(Incoming::Closed(reason)).ok();
    });
    Ok(Connection {
        running,
        outgoing,
        incoming,
    })
}

pub fn write_all(mut input: impl Write, messages: &mpsc::Receiver<Value>) {
    for message in messages {
        let body = message.to_string();
        let written = write!(input, "Content-Length: {}\r\n\r\n{body}", body.len());
        if written.and_then(|()| input.flush()).is_err() {
            break;
        }
    }
}

/// Finché il programma scrive. Restituisce l'errore che ha interrotto la lettura.
pub fn read_all(
    output: &mut impl BufRead,
    sender: &Sender<Incoming>,
    ignored: fn(&Value) -> bool,
) -> Option<String> {
    loop {
        let message = match read(output) {
            Ok(message) => message?,
            Err(error) => return Some(error.to_string()),
        };
        if ignored(&message) {
            continue;
        }
        if sender.send_blocking(Incoming::Message(message)).is_err() {
            return None;
        }
    }
}

/// Il prossimo messaggio, o `None` se il programma ha chiuso l'uscita.
pub fn read(output: &mut impl BufRead) -> io::Result<Option<Value>> {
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

#[cfg(test)]
mod tests {
    use serde_json::json;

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

    fn messages(mut output: impl BufRead) -> (Vec<Value>, Option<String>) {
        let (sender, receiver) = async_channel::unbounded();
        let problem = read_all(&mut output, &sender, |message| {
            message["method"] == "rumore"
        });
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

        let noisy = framed(&[json!({"method": "rumore"}), sent[0].clone()]);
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
}
