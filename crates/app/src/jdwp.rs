//! JDWP, il protocollo binario con cui la JVM parla con un debugger.
//!
//! Qui ci sono solo i pacchetti e i tipi di base: cosa chiedere lo sa [`crate::java_vm`]. Ciò
//! che arriva non è affidabile: un pacchetto sbagliato è un errore, mai un arresto.

use std::{
    fmt,
    io::{self, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

const HANDSHAKE: &[u8; 14] = b"JDWP-Handshake";
/// Lunghezza, numero, tipo e comando (o errore).
const HEADER: usize = 11;
/// Oltre, una risposta si scarta: può essere una stringa enorme.
const LARGEST_PACKET: usize = 64 * 1024 * 1024;
const REPLY: u8 = 0x80;
/// Quanto aspettare chi si collega e non si presenta.
const GREETING: Duration = Duration::from_secs(3);
/// Quanto può metterci la JVM a rispondere.
const PATIENCE: Duration = Duration::from_secs(10);
/// Ogni quanto controllare se bisogna smettere.
const TICK: Duration = Duration::from_millis(50);

pub const ABSENT_INFORMATION: u16 = 101;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// Il codice con cui la JVM ha rifiutato il comando.
    Refused(u16),
    Closed,
    TimedOut,
    TooLarge,
    Malformed,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let text = match self {
            Self::Refused(10) => "il thread è finito",
            Self::Refused(13) => "il thread non è fermo",
            Self::Refused(20) => "l'oggetto non c'è più",
            Self::Refused(30 | 33) => "il punto dello stack non è più valido",
            Self::Refused(34) => "il tipo non corrisponde",
            Self::Refused(ABSENT_INFORMATION) => {
                "la classe è compilata senza informazioni di debug"
            }
            Self::Refused(112) => "il programma è finito",
            Self::Refused(511) => "è un metodo nativo",
            Self::Refused(code) => return write!(formatter, "la JVM ha rifiutato (errore {code})"),
            Self::Closed => "il collegamento con la JVM è chiuso",
            Self::TimedOut => "la JVM non risponde",
            Self::TooLarge => "è troppo grande da mostrare",
            Self::Malformed => "la JVM ha risposto in modo non valido",
        };
        formatter.write_str(text)
    }
}

impl From<Error> for String {
    fn from(error: Error) -> Self {
        error.to_string()
    }
}

/// Quanti byte occupa ogni tipo di identificatore: lo decide la JVM.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sizes {
    pub field: usize,
    pub method: usize,
    pub object: usize,
    pub class: usize,
    pub frame: usize,
}

impl Default for Sizes {
    fn default() -> Self {
        Self {
            field: 8,
            method: 8,
            object: 8,
            class: 8,
            frame: 8,
        }
    }
}

impl Sizes {
    pub fn read(reader: &mut Reader) -> Result<Self, Error> {
        let mut size = || match reader.i32()? {
            size @ 1..=8 => Ok(size as usize),
            _ => Err(Error::Malformed),
        };
        Ok(Self {
            field: size()?,
            method: size()?,
            object: size()?,
            class: size()?,
            frame: size()?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Void,
    Boolean(bool),
    Byte(i8),
    Char(u16),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    /// Con zero come numero è `null`.
    Object(Object),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Object {
    /// `L`, oppure `[` per gli array, `s` per le stringhe e altri per casi particolari.
    pub tag: u8,
    pub id: u64,
}

/// Un punto del programma.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Location {
    /// Classe, interfaccia o array.
    pub kind: u8,
    pub class: u64,
    pub method: u64,
    pub index: u64,
}

pub fn is_object(tag: u8) -> bool {
    matches!(tag, b'L' | b'[' | b's' | b't' | b'g' | b'l' | b'c')
}

/// I dati di un pacchetto da inviare.
pub struct Writer {
    bytes: Vec<u8>,
    sizes: Sizes,
}

impl Writer {
    pub fn new(sizes: Sizes) -> Self {
        Self {
            bytes: Vec::new(),
            sizes,
        }
    }

    pub fn u8(&mut self, value: u8) -> &mut Self {
        self.bytes.push(value);
        self
    }

    pub fn i32(&mut self, value: i32) -> &mut Self {
        self.bytes.extend(value.to_be_bytes());
        self
    }

    pub fn string(&mut self, text: &str) -> &mut Self {
        self.i32(text.len() as i32);
        self.bytes.extend(text.as_bytes());
        self
    }

    fn id(&mut self, value: u64, size: usize) -> &mut Self {
        self.bytes.extend(&value.to_be_bytes()[8 - size..]);
        self
    }

    pub fn object(&mut self, id: u64) -> &mut Self {
        self.id(id, self.sizes.object)
    }

    pub fn class(&mut self, id: u64) -> &mut Self {
        self.id(id, self.sizes.class)
    }

    pub fn method(&mut self, id: u64) -> &mut Self {
        self.id(id, self.sizes.method)
    }

    pub fn field(&mut self, id: u64) -> &mut Self {
        self.id(id, self.sizes.field)
    }

    pub fn frame(&mut self, id: u64) -> &mut Self {
        self.id(id, self.sizes.frame)
    }

    pub fn location(&mut self, location: &Location) -> &mut Self {
        self.u8(location.kind)
            .class(location.class)
            .method(location.method);
        self.bytes.extend(location.index.to_be_bytes());
        self
    }

    /// Senza il tipo, che la JVM già conosce.
    pub fn untagged(&mut self, value: &Value) -> &mut Self {
        match *value {
            Value::Void => {}
            Value::Boolean(value) => self.bytes.push(value.into()),
            Value::Byte(value) => self.bytes.extend(value.to_be_bytes()),
            Value::Char(value) => self.bytes.extend(value.to_be_bytes()),
            Value::Short(value) => self.bytes.extend(value.to_be_bytes()),
            Value::Int(value) => self.bytes.extend(value.to_be_bytes()),
            Value::Long(value) => self.bytes.extend(value.to_be_bytes()),
            Value::Float(value) => self.bytes.extend(value.to_be_bytes()),
            Value::Double(value) => self.bytes.extend(value.to_be_bytes()),
            Value::Object(object) => {
                self.object(object.id);
            }
        }
        self
    }

    pub fn value(&mut self, value: &Value) -> &mut Self {
        self.u8(match value {
            Value::Void => b'V',
            Value::Boolean(_) => b'Z',
            Value::Byte(_) => b'B',
            Value::Char(_) => b'C',
            Value::Short(_) => b'S',
            Value::Int(_) => b'I',
            Value::Long(_) => b'J',
            Value::Float(_) => b'F',
            Value::Double(_) => b'D',
            Value::Object(object) => object.tag,
        })
        .untagged(value)
    }
}

/// I dati di un pacchetto ricevuto.
#[derive(Debug)]
pub struct Reader {
    bytes: Vec<u8>,
    position: usize,
    sizes: Sizes,
}

impl Reader {
    pub fn new(bytes: Vec<u8>, sizes: Sizes) -> Self {
        Self {
            bytes,
            position: 0,
            sizes,
        }
    }

    fn take(&mut self, count: usize) -> Result<&[u8], Error> {
        let end = self.position.checked_add(count).ok_or(Error::Malformed)?;
        let found = self.bytes.get(self.position..end).ok_or(Error::Malformed)?;
        self.position = end;
        Ok(found)
    }

    fn number(&mut self, size: usize) -> Result<u64, Error> {
        let bytes = self.take(size)?;
        Ok(bytes
            .iter()
            .fold(0, |sum, &byte| sum << 8 | u64::from(byte)))
    }

    pub fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.number(1)? as u8)
    }

    pub fn i32(&mut self) -> Result<i32, Error> {
        Ok(self.number(4)? as i32)
    }

    pub fn u64(&mut self) -> Result<u64, Error> {
        self.number(8)
    }

    /// Quanti elementi seguono. Ognuno occupa almeno un byte: non possono essere di più.
    pub fn count(&mut self) -> Result<usize, Error> {
        let count = usize::try_from(self.i32()?).map_err(|_| Error::Malformed)?;
        match count <= self.bytes.len() - self.position {
            true => Ok(count),
            false => Err(Error::Malformed),
        }
    }

    pub fn string(&mut self) -> Result<String, Error> {
        let length = self.count()?;
        Ok(String::from_utf8_lossy(self.take(length)?).into_owned())
    }

    pub fn object(&mut self) -> Result<u64, Error> {
        self.number(self.sizes.object)
    }

    pub fn class(&mut self) -> Result<u64, Error> {
        self.number(self.sizes.class)
    }

    pub fn method(&mut self) -> Result<u64, Error> {
        self.number(self.sizes.method)
    }

    pub fn field(&mut self) -> Result<u64, Error> {
        self.number(self.sizes.field)
    }

    pub fn frame(&mut self) -> Result<u64, Error> {
        self.number(self.sizes.frame)
    }

    pub fn location(&mut self) -> Result<Location, Error> {
        Ok(Location {
            kind: self.u8()?,
            class: self.class()?,
            method: self.method()?,
            index: self.u64()?,
        })
    }

    pub fn untagged(&mut self, tag: u8) -> Result<Value, Error> {
        Ok(match tag {
            b'V' => Value::Void,
            b'Z' => Value::Boolean(self.u8()? != 0),
            b'B' => Value::Byte(self.u8()? as i8),
            b'C' => Value::Char(self.number(2)? as u16),
            b'S' => Value::Short(self.number(2)? as i16),
            b'I' => Value::Int(self.i32()?),
            b'J' => Value::Long(self.u64()? as i64),
            b'F' => Value::Float(f32::from_bits(self.number(4)? as u32)),
            b'D' => Value::Double(f64::from_bits(self.u64()?)),
            tag if is_object(tag) => Value::Object(Object {
                tag,
                id: self.object()?,
            }),
            _ => return Err(Error::Malformed),
        })
    }

    pub fn value(&mut self) -> Result<Value, Error> {
        let tag = self.u8()?;
        self.untagged(tag)
    }
}

enum Packet {
    /// Senza dati se erano troppi.
    Reply {
        id: u32,
        error: u16,
        data: Option<Vec<u8>>,
    },
    Command {
        set: u8,
        command: u8,
        data: Vec<u8>,
    },
}

/// `None` se dall'altra parte hanno chiuso.
fn read_packet(input: &mut impl Read) -> io::Result<Option<Packet>> {
    let mut header = [0; HEADER];
    match input.read(&mut header[..1])? {
        0 => return Ok(None),
        _ => input.read_exact(&mut header[1..])?,
    }
    let [a, b, c, d, e, f, g, h, flags, first, second] = header;
    let length = u32::from_be_bytes([a, b, c, d]) as usize;
    let is_reply = flags & REPLY != 0;
    if length < HEADER || length > LARGEST_PACKET && !is_reply {
        let text = "pacchetto di lunghezza non valida";
        return Err(io::Error::new(io::ErrorKind::InvalidData, text));
    }
    let wanted = (length - HEADER) as u64;
    let mut body = input.by_ref().take(wanted);
    // La memoria si occupa solo per ciò che arriva davvero.
    let mut data = Vec::new();
    let count = match length > LARGEST_PACKET {
        true => io::copy(&mut body, &mut io::sink())?,
        false => body.read_to_end(&mut data)? as u64,
    };
    if count < wanted {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(match is_reply {
        false => Packet::Command {
            set: first,
            command: second,
            data,
        },
        true => Packet::Reply {
            id: u32::from_be_bytes([e, f, g, h]),
            error: u16::from_be_bytes([first, second]),
            data: (length <= LARGEST_PACKET).then_some(data),
        },
    }))
}

/// Ciò che la JVM dice di sua iniziativa.
pub enum Incoming {
    Command { set: u8, command: u8, data: Vec<u8> },
    Closed,
}

/// Aspetta che la JVM si colleghi. `None` se `closing` diventa vero o passa troppo tempo.
///
/// Sulla porta potrebbe collegarsi anche altro: chi non saluta come una JVM si ignora.
pub fn accept(listener: &TcpListener, closing: &AtomicBool, limit: Duration) -> Option<TcpStream> {
    let start = Instant::now();
    listener.set_nonblocking(true).ok()?;
    while !closing.load(Ordering::Relaxed) && start.elapsed() < limit {
        let Ok((stream, _)) = listener.accept() else {
            thread::sleep(Duration::from_millis(10));
            continue;
        };
        if greet(&stream).is_ok() {
            return Some(stream);
        }
    }
    None
}

fn greet(mut stream: &TcpStream) -> io::Result<()> {
    // Su Windows e macOS eredita da chi ascolta.
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(GREETING))?;
    stream.set_read_timeout(Some(GREETING))?;
    stream.write_all(HANDSHAKE)?;
    let mut answer = [0; HANDSHAKE.len()];
    stream.read_exact(&mut answer)?;
    if &answer != HANDSHAKE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    stream.set_read_timeout(None)
}

/// Un dialogo aperto. Lasciandolo cadere, si chiude.
pub struct Connection {
    stream: TcpStream,
    replies: mpsc::Receiver<(u32, u16, Option<Vec<u8>>)>,
    last: u32,
    pub sizes: Sizes,
    closing: Arc<AtomicBool>,
}

impl Connection {
    /// `deliver` riceve, da un altro thread, ciò che non è una risposta. Quando `closing`
    /// diventa vero le richieste in attesa si abbandonano.
    pub fn new(
        stream: TcpStream,
        closing: Arc<AtomicBool>,
        deliver: impl Fn(Incoming) + Send + 'static,
    ) -> io::Result<Self> {
        let input = stream.try_clone()?;
        let (sender, replies) = mpsc::channel();
        thread::spawn(move || {
            let mut input = io::BufReader::new(input);
            while let Ok(Some(packet)) = read_packet(&mut input) {
                match packet {
                    Packet::Reply { id, error, data } => {
                        if sender.send((id, error, data)).is_err() {
                            break;
                        }
                    }
                    Packet::Command { set, command, data } => {
                        deliver(Incoming::Command { set, command, data })
                    }
                }
            }
            // Prima le risposte: chi ne aspetta una se ne accorge subito.
            drop(sender);
            deliver(Incoming::Closed);
        });
        Ok(Self {
            stream,
            replies,
            last: 0,
            sizes: Sizes::default(),
            closing,
        })
    }

    pub fn request(
        &mut self,
        set: u8,
        command: u8,
        write: impl FnOnce(&mut Writer),
    ) -> Result<Reader, Error> {
        let mut data = Writer::new(self.sizes);
        write(&mut data);
        self.last = self.last.wrapping_add(1);
        let mut packet = Vec::with_capacity(HEADER + data.bytes.len());
        packet.extend(((HEADER + data.bytes.len()) as u32).to_be_bytes());
        packet.extend(self.last.to_be_bytes());
        packet.extend([0, set, command]);
        packet.extend(data.bytes);
        self.stream.write_all(&packet).map_err(|_| Error::Closed)?;

        let start = Instant::now();
        loop {
            if self.closing.load(Ordering::Relaxed) {
                return Err(Error::Closed);
            }
            match self.replies.recv_timeout(TICK) {
                Ok((id, 0, data)) if id == self.last => {
                    let data = data.ok_or(Error::TooLarge)?;
                    return Ok(Reader::new(data, self.sizes));
                }
                Ok((id, error, _)) if id == self.last => return Err(Error::Refused(error)),
                // La risposta a una richiesta già abbandonata.
                Ok(_) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(Error::Closed),
                Err(RecvTimeoutError::Timeout) if start.elapsed() > PATIENCE => {
                    return Err(Error::TimedOut);
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.stream.shutdown(Shutdown::Both).ok();
    }
}

/// Una JVM finta, per provare chi le parla.
#[cfg(test)]
pub mod fake {
    use super::*;

    /// I dati di una risposta, o il codice di errore.
    pub type Answer = Result<Vec<u8>, u16>;

    pub fn number(value: i32) -> Vec<u8> {
        value.to_be_bytes().into()
    }

    pub fn text(text: &str) -> Vec<u8> {
        [&number(text.len() as i32), text.as_bytes()].concat()
    }

    pub fn id(id: u64) -> Vec<u8> {
        id.to_be_bytes().into()
    }

    /// Ciò che serve a [`crate::java_vm::Vm::new`]. Il resto è rifiutato.
    pub fn greet(set: u8, command: u8) -> Answer {
        match (set, command) {
            (1, 7) => Ok([8; 5].into_iter().flat_map(number).collect()),
            (1, 1) => Ok([text("finta"), number(1), number(8)].concat()),
            (1, 17) => Ok(vec![1; 32]),
            _ => Err(99),
        }
    }

    /// `answer` riceve il gruppo, il comando e i dati di ogni richiesta. Finisce con chi chiede.
    pub fn connection(
        mut answer: impl FnMut(u8, u8, &[u8]) -> Answer + Send + 'static,
    ) -> Connection {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut jvm = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        thread::spawn(move || {
            let mut header = [0; HEADER];
            while jvm.read_exact(&mut header).is_ok() {
                let length = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
                let mut data = vec![0; length - HEADER];
                jvm.read_exact(&mut data).unwrap();
                let (error, data) = match answer(header[9], header[10], &data) {
                    Ok(data) => (0, data),
                    Err(error) => (error, Vec::new()),
                };
                let mut reply = ((HEADER + data.len()) as u32).to_be_bytes().to_vec();
                reply.extend(&header[4..8]);
                reply.push(REPLY);
                reply.extend(error.to_be_bytes());
                reply.extend(data);
                if jvm.write_all(&reply).is_err() {
                    break;
                }
            }
        });
        Connection::new(stream, Arc::new(AtomicBool::new(false)), |_| {}).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: Sizes = Sizes {
        field: 4,
        method: 4,
        object: 5,
        class: 3,
        frame: 1,
    };

    #[test]
    fn what_is_written_reads_back_with_any_size() {
        let location = Location {
            kind: 1,
            class: 0x0001_0203,
            method: 9,
            index: u64::MAX,
        };
        let object = Value::Object(Object {
            tag: b's',
            id: 0x01_0000_0002,
        });
        let values = [
            object,
            Value::Boolean(true),
            Value::Byte(-1),
            Value::Char(0x20ac),
            Value::Short(-2),
            Value::Int(i32::MIN),
            Value::Long(i64::MIN),
            Value::Float(0.5),
            Value::Double(-0.1),
            Value::Void,
        ];
        for sizes in [Sizes::default(), SMALL] {
            let mut writer = Writer::new(sizes);
            writer.location(&location).string("è😀").frame(7);
            writer.field(5).method(6).i32(-3);
            for value in &values {
                writer.value(value);
            }
            let mut reader = Reader::new(writer.bytes, sizes);
            assert_eq!(reader.location(), Ok(location));
            assert_eq!(reader.string().unwrap(), "è😀");
            assert_eq!(reader.frame(), Ok(7));
            assert_eq!((reader.field(), reader.method()), (Ok(5), Ok(6)));
            assert_eq!(reader.i32(), Ok(-3));
            for value in &values {
                assert_eq!(reader.value().as_ref(), Ok(value));
            }
            assert_eq!(reader.u8(), Err(Error::Malformed));
        }
    }

    #[test]
    fn wrong_data_is_refused() {
        let reader = |bytes: &[u8]| Reader::new(bytes.to_vec(), Sizes::default());
        // Una lunghezza negativa, una più lunga dei dati, un tipo che non esiste.
        assert_eq!(reader(&[255; 9]).string(), Err(Error::Malformed));
        assert_eq!(reader(&[0, 0, 0, 5, b'a']).string(), Err(Error::Malformed));
        assert_eq!(
            reader(&[127, 255, 255, 255, 1]).count(),
            Err(Error::Malformed)
        );
        assert_eq!(reader(&[b'?', 0, 0]).value(), Err(Error::Malformed));
        assert_eq!(reader(&[b'L', 0, 0]).value(), Err(Error::Malformed));
        for size in [0, 9, -1] {
            let mut writer = Writer::new(Sizes::default());
            for _ in 0..5 {
                writer.i32(size);
            }
            let read = Sizes::read(&mut reader(&writer.bytes));
            assert_eq!(read, Err(Error::Malformed));
        }

        let packet = |bytes: &[u8]| read_packet(&mut &bytes[..]);
        assert!(packet(&[]).unwrap().is_none());
        assert!(packet(&[0, 0, 0]).is_err());
        // Più corto dell'intestazione, troppo lungo, interrotto.
        assert!(packet(&[0, 0, 0, 10, 0, 0, 0, 1, 0, 0, 0]).is_err());
        assert!(packet(&[255, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]).is_err());
        assert!(packet(&[0, 0, 0, 13, 0, 0, 0, 1, 0, 64, 100, 7]).is_err());
        let Ok(Some(Packet::Command { set, command, data })) =
            packet(&[0, 0, 0, 12, 0, 0, 0, 1, 0, 64, 100, 7])
        else {
            panic!("non è un comando");
        };
        assert_eq!((set, command, data), (64, 100, vec![7]));
        // Una risposta enorme si salta, e si continua a leggere dopo.
        let large = LARGEST_PACKET as u32 + 1;
        let mut bytes = large.to_be_bytes().to_vec();
        bytes.extend([0, 0, 0, 5, REPLY, 0, 0]);
        bytes.resize(large as usize, 1);
        bytes.extend([0, 0, 0, 11, 0, 0, 0, 6, REPLY, 0, 0]);
        let mut input = &bytes[..];
        for (expected, has_data) in [(5, false), (6, true)] {
            let Ok(Some(Packet::Reply { id, data, .. })) = read_packet(&mut input) else {
                panic!("non è una risposta");
            };
            assert_eq!((id, data.is_some()), (expected, has_data));
        }
    }

    /// Una JVM finta: legge un pacchetto e risponde con ciò che le si dice.
    fn talk(answer: impl FnOnce(TcpStream) + Send + 'static) -> Result<Reader, Error> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let jvm = thread::spawn(move || {
            // Prima si collega qualcos'altro.
            let mut other = TcpStream::connect(address).unwrap();
            other.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
            let mut stream = TcpStream::connect(address).unwrap();
            let mut hello = [0; 14];
            stream.read_exact(&mut hello).unwrap();
            stream.write_all(&hello).unwrap();
            read_packet(&mut stream).unwrap().unwrap();
            answer(stream);
        });
        let closing = Arc::new(AtomicBool::new(false));
        let stream = accept(&listener, &closing, Duration::from_secs(10)).unwrap();
        let mut connection = Connection::new(stream, closing, |_| {}).unwrap();
        let answer = connection.request(1, 7, |_| {});
        jvm.join().unwrap();
        answer
    }

    #[test]
    fn only_a_jvm_is_accepted_and_answers_are_matched() {
        let answer = talk(|mut stream| {
            // Una risposta vecchia, poi quella giusta.
            let old = [0, 0, 0, 11, 0, 0, 0, 9, 0x80, 0, 5];
            let good = [0, 0, 0, 12, 0, 0, 0, 1, 0x80, 0, 0, 42];
            stream.write_all(&[&old[..], &good].concat()).unwrap();
        });
        assert_eq!(answer.unwrap().u8(), Ok(42));
        let answer = talk(|mut stream| {
            let refused = [0, 0, 0, 11, 0, 0, 0, 1, 0x80, 0, 101];
            stream.write_all(&refused).unwrap();
        });
        assert_eq!(answer.unwrap_err(), Error::Refused(ABSENT_INFORMATION));
        assert_eq!(talk(drop).unwrap_err(), Error::Closed);
        let garbage = talk(|mut stream| stream.write_all(&[255; 40]).unwrap());
        assert_eq!(garbage.unwrap_err(), Error::Closed);
    }
}
