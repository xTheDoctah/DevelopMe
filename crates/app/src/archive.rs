//! Legge un archivio `.tar.gz` arrivato dalla rete, che può contenere di tutto.
//!
//! `tar` toglie in silenzio ciò che non gli piace e non pone limiti alle dimensioni, e per
//! controllare prima il contenuto servirebbe leggere un elenco che ogni sistema scrive a modo
//! suo. Qui invece si legge tutto in memoria, con un limite, e si scrive solo se è tutto a posto.

use std::{
    collections::BTreeSet,
    fs,
    io::{self, Write},
    path::Path,
};

/// Quanto può essere grande il contenuto, e di quanti file.
pub const MOST_BYTES: usize = 64 * 1024 * 1024;
const MOST_ENTRIES: usize = 10_000;
const LONGEST_PATH: usize = 1024;
const BLOCK: usize = 512;

#[derive(Debug, PartialEq)]
pub struct Entry {
    /// Relativo, con `/`.
    pub path: String,
    /// Assente per una cartella.
    pub content: Option<Vec<u8>>,
    pub executable: bool,
}

const DAMAGED: &str = "l'archivio è danneggiato";

/// Il contenuto di un `.tar.gz`, solo se si può estrarre senza rischi.
pub fn read(bytes: &[u8]) -> Result<Vec<Entry>, String> {
    entries(&gunzip(bytes, MOST_BYTES)?)
}

/// Scrive in `folder`, che deve essere vuota.
pub fn write(entries: &[Entry], folder: &Path) -> io::Result<()> {
    for entry in entries {
        let path = folder.join(&entry.path);
        let Some(content) = &entry.content else {
            fs::create_dir_all(path)?;
            continue;
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Altrove non ci sono permessi di esecuzione.
        let _mode = if entry.executable { 0o777 } else { 0o666 };
        let mut options = fs::OpenOptions::new();
        // Mai sopra un file che c'è già: due nomi possono essere uguali per questo disco.
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, _mode);
        options.open(path)?.write_all(content)?;
    }
    Ok(())
}

// --- tar ---

/// Un testo che finisce al primo zero.
fn text(bytes: &[u8]) -> Result<&str, String> {
    let end = bytes.iter().position(|byte| *byte == 0);
    std::str::from_utf8(&bytes[..end.unwrap_or(bytes.len())])
        .map_err(|_| "l'archivio contiene un nome non leggibile".into())
}

fn octal(bytes: &[u8]) -> Result<usize, String> {
    let digits = text(bytes)?.trim();
    match digits {
        "" => Ok(0),
        _ => usize::from_str_radix(digits, 8).map_err(|_| DAMAGED.to_owned()),
    }
}

/// Il campo `path` di un'intestazione estesa: `lunghezza chiave=valore\n`.
fn extended_path(mut records: &[u8]) -> Result<Option<String>, String> {
    let mut found = None;
    while !records.is_empty() {
        let space = records.iter().position(|byte| *byte == b' ');
        let length = space
            .and_then(|space| std::str::from_utf8(&records[..space]).ok()?.parse().ok())
            .filter(|length| space.is_some_and(|space| space < *length) && *length <= records.len())
            .ok_or(DAMAGED)?;
        let (record, rest) = records.split_at(length);
        let record = std::str::from_utf8(&record[space.unwrap_or(0) + 1..]).map_err(|_| DAMAGED)?;
        match record.trim_end_matches('\n').split_once('=') {
            Some(("path", path)) => found = Some(path.to_owned()),
            // Cambierebbe la lunghezza del file: a un progetto non serve.
            Some(("size", _)) => return Err(DAMAGED.into()),
            _ => {}
        }
        records = rest;
    }
    Ok(found)
}

/// Il percorso senza `./` e senza barra finale; un errore se può uscire dalla cartella.
fn inside(path: &str) -> Result<String, String> {
    let wrong = || {
        Err(format!(
            "l'archivio contiene un percorso non ammesso: {path:?}"
        ))
    };
    // I due punti e la barra rovesciata hanno un significato su Windows.
    let strange = |ch: char| ch.is_control() || ch == '\\' || ch == ':';
    if path.starts_with('/') || path.len() > LONGEST_PATH || path.contains(strange) {
        return wrong();
    }
    let parts: Vec<_> = path
        .split('/')
        .filter(|part| !matches!(*part, "" | "."))
        .collect();
    match parts.contains(&"..") {
        true => wrong(),
        false => Ok(parts.join("/")),
    }
}

fn entries(tar: &[u8]) -> Result<Vec<Entry>, String> {
    let mut found: Vec<Entry> = Vec::new();
    let mut files = BTreeSet::new();
    let mut long_name = None;
    let mut rest = tar;
    loop {
        let header = rest.get(..BLOCK).ok_or(DAMAGED)?;
        if header.iter().all(|byte| *byte == 0) {
            break;
        }
        let sum = header.iter().enumerate().map(|(index, byte)| match index {
            148..156 => usize::from(b' '),
            _ => usize::from(*byte),
        });
        if sum.sum::<usize>() != octal(&header[148..156])? {
            return Err(DAMAGED.into());
        }
        let size = octal(&header[124..136])?;
        rest = &rest[BLOCK..];
        let content = rest.get(..size).ok_or(DAMAGED)?;
        rest = rest.get(size.next_multiple_of(BLOCK)..).ok_or(DAMAGED)?;
        let kind = header[156];
        match kind {
            b'x' => {
                long_name = extended_path(content)?.or(long_name);
                continue;
            }
            b'L' => {
                long_name = Some(text(content)?.to_owned());
                continue;
            }
            b'g' => continue,
            b'0' | 0 | b'5' => {}
            b'1' | b'2' => return Err("l'archivio contiene un collegamento".into()),
            _ => return Err("l'archivio contiene qualcosa che non è un file".into()),
        }
        let path = match long_name.take() {
            Some(path) => path,
            None => {
                let name = text(&header[..100])?;
                // Solo il formato `ustar` ha un prefisso: altrove lì c'è altro.
                match (&header[257..263] == b"ustar\0").then(|| text(&header[345..500])) {
                    Some(Ok(prefix)) if !prefix.is_empty() => format!("{prefix}/{name}"),
                    _ => name.to_owned(),
                }
            }
        };
        let folder = kind == b'5' || path.ends_with('/');
        let path = inside(&path)?;
        if path.is_empty() {
            continue;
        }
        if !folder && !files.insert(path.clone()) {
            return Err(format!("l'archivio contiene due volte {path:?}"));
        }
        if found.len() == MOST_ENTRIES {
            return Err("l'archivio contiene troppi file".into());
        }
        found.push(Entry {
            path,
            content: (!folder).then(|| content.to_vec()),
            executable: octal(&header[100..108])? & 0o111 != 0,
        });
    }
    Ok(found)
}

// --- gzip (RFC 1952) e deflate (RFC 1951) ---

fn gunzip(bytes: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let header = bytes.get(..10).ok_or(DAMAGED)?;
    if header[..3] != [0x1f, 0x8b, 8] {
        return Err("la risposta non è un archivio".into());
    }
    let flags = header[3];
    let mut at = 10;
    if flags & 4 != 0 {
        let length = bytes.get(at..at + 2).ok_or(DAMAGED)?;
        at += 2 + usize::from(u16::from_le_bytes([length[0], length[1]]));
    }
    // Nome e commento, ognuno chiuso da uno zero.
    for flag in [8, 16] {
        if flags & flag != 0 {
            let rest = bytes.get(at..).ok_or(DAMAGED)?;
            at += 1 + rest.iter().position(|byte| *byte == 0).ok_or(DAMAGED)?;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    let mut bits = Bits {
        bytes: bytes.get(at..).ok_or(DAMAGED)?,
        at: 0,
        held: 0,
        count: 0,
    };
    let content = inflate(&mut bits, limit)?;
    let end = bits.bytes.get(bits.at..bits.at + 8).ok_or(DAMAGED)?;
    let size = (content.len() as u32).to_le_bytes();
    match end[..4] == crc32(&content).to_le_bytes() && end[4..] == size {
        true => Ok(content),
        false => Err(DAMAGED.into()),
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let table: [u32; 256] = std::array::from_fn(|index| {
        (0..8).fold(index as u32, |value, _| match value & 1 {
            1 => 0xedb8_8320 ^ (value >> 1),
            _ => value >> 1,
        })
    });
    let step = |sum: u32, byte: &u8| table[usize::from(sum as u8 ^ byte)] ^ (sum >> 8);
    !bytes.iter().fold(!0, step)
}

struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
    held: u32,
    count: u32,
}

impl Bits<'_> {
    /// Al più 16 per volta, dal meno significativo.
    fn take(&mut self, wanted: u32) -> Result<usize, String> {
        while self.count < wanted {
            let byte = *self.bytes.get(self.at).ok_or(DAMAGED)?;
            self.held |= u32::from(byte) << self.count;
            self.at += 1;
            self.count += 8;
        }
        let value = self.held & ((1 << wanted) - 1);
        self.held >>= wanted;
        self.count -= wanted;
        Ok(value as usize)
    }
}

/// Un codice di Huffman canonico: quanti simboli per ogni lunghezza, e i simboli in ordine.
struct Codes {
    counts: [usize; 16],
    symbols: Vec<usize>,
}

impl Codes {
    fn new(lengths: &[usize]) -> Result<Self, String> {
        let mut counts = [0; 16];
        for length in lengths {
            counts[*length] += 1;
        }
        counts[0] = 0;
        let mut left = 1_isize;
        for count in &counts[1..] {
            left = left * 2 - *count as isize;
            if left < 0 {
                return Err(DAMAGED.into());
            }
        }
        let mut symbols: Vec<_> = (0..lengths.len()).filter(|at| lengths[*at] > 0).collect();
        symbols.sort_by_key(|symbol| lengths[*symbol]);
        Ok(Self { counts, symbols })
    }

    fn read(&self, bits: &mut Bits) -> Result<usize, String> {
        let (mut code, mut first, mut index) = (0, 0, 0);
        for count in &self.counts[1..] {
            code |= bits.take(1)?;
            if code < first + count {
                return Ok(self.symbols[index + code - first]);
            }
            index += count;
            first = (first + count) * 2;
            code *= 2;
        }
        Err(DAMAGED.into())
    }
}

fn inflate(bits: &mut Bits, limit: usize) -> Result<Vec<u8>, String> {
    /// L'ordine in cui arrivano le lunghezze dei codici che descrivono gli altri codici.
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let too_big = || Err("l'archivio è troppo grande".to_owned());
    let mut out = Vec::new();
    loop {
        let last = bits.take(1)? == 1;
        let (literals, distances) = match bits.take(2)? {
            0 => {
                (bits.held, bits.count) = (0, 0);
                let sizes = bits.bytes.get(bits.at..bits.at + 4).ok_or(DAMAGED)?;
                let size = u16::from_le_bytes([sizes[0], sizes[1]]);
                if size != !u16::from_le_bytes([sizes[2], sizes[3]]) {
                    return Err(DAMAGED.into());
                }
                bits.at += 4;
                let end = bits.at + usize::from(size);
                let stored = bits.bytes.get(bits.at..end).ok_or(DAMAGED)?;
                if out.len() + stored.len() > limit {
                    return too_big();
                }
                out.extend_from_slice(stored);
                bits.at = end;
                if last {
                    return Ok(out);
                }
                continue;
            }
            1 => {
                let lengths: Vec<_> = (0..288)
                    .map(|symbol| match symbol {
                        0..144 => 8,
                        144..256 => 9,
                        256..280 => 7,
                        _ => 8,
                    })
                    .collect();
                (Codes::new(&lengths)?, Codes::new(&[5; 30])?)
            }
            2 => {
                let literals = bits.take(5)? + 257;
                let distances = bits.take(5)? + 1;
                let described = bits.take(4)? + 4;
                let mut lengths = [0; 19];
                for place in &ORDER[..described] {
                    lengths[*place] = bits.take(3)?;
                }
                let codes = Codes::new(&lengths)?;
                let mut lengths: Vec<usize> = Vec::new();
                while lengths.len() < literals + distances {
                    let (value, times) = match codes.read(bits)? {
                        16 => (*lengths.last().ok_or(DAMAGED)?, bits.take(2)? + 3),
                        17 => (0, bits.take(3)? + 3),
                        18 => (0, bits.take(7)? + 11),
                        length => (length, 1),
                    };
                    lengths.extend(std::iter::repeat_n(value, times));
                }
                if lengths.len() > literals + distances || literals > 286 {
                    return Err(DAMAGED.into());
                }
                let (literals, distances) = lengths.split_at(literals);
                (Codes::new(literals)?, Codes::new(distances)?)
            }
            _ => return Err(DAMAGED.into()),
        };
        loop {
            let symbol = literals.read(bits)?;
            let length = match symbol {
                0..256 => {
                    if out.len() == limit {
                        return too_big();
                    }
                    out.push(symbol as u8);
                    continue;
                }
                256 => break,
                257..265 => symbol - 254,
                265..285 => {
                    let extra = (symbol - 261) / 4;
                    ((4 + (symbol - 265) % 4) << extra) + 3 + bits.take(extra as u32)?
                }
                285 => 258,
                _ => return Err(DAMAGED.into()),
            };
            let distance = match distances.read(bits)? {
                symbol @ 0..4 => symbol + 1,
                symbol @ 4..30 => {
                    let extra = symbol / 2 - 1;
                    ((2 + symbol % 2) << extra) + 1 + bits.take(extra as u32)?
                }
                _ => return Err(DAMAGED.into()),
            };
            let start = out.len().checked_sub(distance).ok_or(DAMAGED)?;
            if out.len() + length > limit {
                return too_big();
            }
            // Un byte alla volta: la copia può comprendere ciò che sta scrivendo.
            for at in start..start + length {
                out.push(out[at]);
            }
        }
        if last {
            return Ok(out);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Un gzip senza compressione, che si scrive senza una libreria.
    pub fn gzip(content: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255];
        let mut parts = content.chunks(65_535).peekable();
        while let Some(part) = parts.next() {
            bytes.push(u8::from(parts.peek().is_none()));
            let size = part.len() as u16;
            bytes.extend(size.to_le_bytes());
            bytes.extend((!size).to_le_bytes());
            bytes.extend(part);
        }
        bytes.extend(crc32(content).to_le_bytes());
        bytes.extend((content.len() as u32).to_le_bytes());
        bytes
    }

    /// Nome, tipo, permessi e contenuto di ogni voce, che per un collegamento è dove porta.
    pub fn tar(entries: &[(&str, u8, usize, &str)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (name, kind, mode, content) in entries {
            let mut header = [0; BLOCK];
            let (link, content) = match kind {
                b'2' => (*content, ""),
                _ => ("", *content),
            };
            header[157..157 + link.len()].copy_from_slice(link.as_bytes());
            header[..name.len()].copy_from_slice(name.as_bytes());
            header[100..107].copy_from_slice(format!("{mode:07o}").as_bytes());
            header[124..135].copy_from_slice(format!("{:011o}", content.len()).as_bytes());
            header[156] = *kind;
            header[257..265].copy_from_slice(b"ustar\x0000");
            header[148..156].copy_from_slice(b"        ");
            let sum: usize = header.iter().map(|byte| usize::from(*byte)).sum();
            header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
            bytes.extend(header);
            bytes.extend(content.as_bytes());
            bytes.resize(bytes.len().next_multiple_of(BLOCK), 0);
        }
        bytes.resize(bytes.len() + 2 * BLOCK, 0);
        bytes
    }

    #[test]
    fn files_are_written_with_their_permissions() {
        let long = "a/".repeat(80) + "lungo.txt";
        let record = format!(" path={long}\n");
        let record = format!("{}{record}", record.len() + 3);
        let archive = gzip(&tar(&[
            ("./src/", b'5', 0o755, ""),
            ("src/a.txt", b'0', 0o644, "ciao"),
            ("mvnw", b'0', 0o755, "#!/bin/sh\n"),
            ("PaxHeaders/lungo", b'x', 0o644, &record),
            ("tagliato", b'0', 0o644, "in fondo"),
        ]));
        let folder = tempfile::tempdir().unwrap();
        let entries = read(&archive).unwrap();
        write(&entries, folder.path()).unwrap();
        let text = |name: &str| fs::read_to_string(folder.path().join(name)).unwrap();
        assert_eq!(
            (text("src/a.txt"), text(&long)),
            ("ciao".into(), "in fondo".into())
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |name: &str| {
                let found = fs::metadata(folder.path().join(name)).unwrap();
                found.permissions().mode() & 0o100
            };
            assert_eq!((mode("mvnw"), mode("src/a.txt")), (0o100, 0));
        }
        assert!(
            write(&entries, folder.path()).is_err(),
            "non si sovrascrive"
        );
    }

    #[test]
    fn hostile_archives_are_refused() {
        for (name, kind, content) in [
            ("/etc/passwd", b'0', ""),
            ("../fuori", b'0', ""),
            ("a/../../fuori", b'0', ""),
            ("a\\..\\fuori", b'0', ""),
            ("C:fuori", b'0', ""),
            ("collegamento", b'2', ""),
            ("collegamento", b'1', ""),
            ("dispositivo", b'3', ""),
            ("PaxHeaders/x", b'x', "9 size=9\n"),
        ] {
            let archive = gzip(&tar(&[
                ("a", b'0', 0o644, "x"),
                (name, kind, 0o644, content),
            ]));
            assert!(read(&archive).is_err(), "{name}");
        }
        let hidden = tar(&[
            ("x", b'x', 0o644, "18 path=../fuori1\n"),
            ("innocuo", b'0', 0o644, ""),
        ]);
        assert!(read(&gzip(&hidden)).unwrap_err().contains("fuori1"));
        let twice = [("a", b'0', 0o644, "x"), ("./a", b'0', 0o644, "y")];
        assert!(read(&gzip(&tar(&twice))).unwrap_err().contains("due volte"));
    }

    #[test]
    fn damaged_or_huge_archives_are_refused() {
        let archive = gzip(&tar(&[("a", b'0', 0o644, "ciao")]));
        for end in 0..archive.len() {
            assert!(read(&archive[..end]).is_err(), "tagliato a {end}");
        }
        let mut wrong = archive.clone();
        wrong[600] ^= 1;
        assert!(read(&wrong).is_err());
        assert!(
            read(b"<html>errore</html>")
                .unwrap_err()
                .contains("non è un archivio")
        );
        assert!(gunzip(&archive, 100).unwrap_err().contains("troppo grande"));
    }

    /// Compressi da `gzip`: codici fissi, codici propri, ripetizioni che si accavallano.
    #[test]
    fn compressed_content_is_read() {
        let hex = |text: &str| -> Vec<u8> {
            let digits = (0..text.len()).step_by(2);
            let byte = |at| u8::from_str_radix(&text[at..at + 2], 16).unwrap();
            digits.map(byte).collect()
        };
        let short = hex("1f8b08000000000002ff4bce4ccc57484621b800ccfb9b9114000000");
        assert_eq!(gunzip(&short, 1000).unwrap(), b"ciao ciao ciao ciao\n");
        let long = hex(concat!(
            "1f8b08000000000002ff3dd7316ec5361004d03ea7c811c4dd25973c4eaa206dee5f04c1e76365c2",
            "80c7f2cc7f92fcef3f7ffff5e7f7c7bfff7f39e3fc0e3bf7efd0b37f87d5eb779867dec3a8dfa132",
            "7f879cf13b448fdf619c9b3cbe9b1c37f8d40ddeeb06f7bec1fddde0153778d60dae758373dfe038",
            "82c74d1e7993e70d3e7d83f7b9c17bdce0ce1bbce60d9e7d836bdfe0fa6e70c60d8ebac96349bec1",
            "37f644f8fe8dedf5e9f1e871ebb1f5b8f438f5587abcc963dce4bcc1677e7a3c7ab4dd67bbb05d4d",
            "3dbae06dbbcf7661bbfa5ca91eb71e6d376c97538fa5c71b5cc776c37669bb3a7a94ec8af5f8fa2d",
            "3dded8b52df7592e2c97478f5b8fad47cb8d9b9ca5c7740937b88fed86edc276b5f5d87ab4dd67bb",
            "b05db9e41b7cb6ed3edb71d7dc2dee2677c55d7197dc0577a35ff2fdaa47fd52d7d42dea167593ba",
            "a22ea90bea0675833ae80e759bbaa6aea95bd44dea8abaa42ea90bea0675d01deace673bee9abbc5",
            "dde4aeb82bee92bbe06e70f7d8990ebb8d5d63b7b05bd84dec0abbc42eb00bec0676d41dec36768d",
            "5d63b7b09bd8157679de8dc278d88d7a97ac48e37dc603afc15be04df02678055e8217e00df09e3b",
            "db71b7b96bee16778bbbc95d7197dc0577c1dd88f758f2abdd8cb9dbdc35778bbbc95d7197dc2577",
            "c1dde0eeb17bee3cee36794dde226f9237c92bf292bc206f90f7e0d90ebc0d5e83b7c05be04df00a",
            "bc042fc00bf00678dc9df7b4036f83d7e02df02678055e8297e045be4fc5fbb8f92b8d47de26afc9",
            "5be44df22679455e9217e40df2c67be0198fbc4d5e93b7c85be44df28abc242fce0b361e79e09df7",
            "bc236f93d7e42df22679455e9197e4057983bc078fbc83de46afd15be84df4267a855ea217e80df4",
            "c67be4590fbd8d5ea3d7e82df4267a855ea217e8057a033df20e7a1bbd8d5ea3b7eabd10ba21a357",
            "e8257a81de58ef6ea149ebb1b7d96bf6167b93bdc95eb197ec057b83bdf11e7ad6636fb3d7ecf5f7",
            "5e2bacc75eb197ec057bc1de600fbdc3de666fb3d7ec2df6267bc55eb197ec057b83bdf7d0f356a2",
            "61f29abc45de246f9257e4257941de206fbc574ddb91b7c96bf29abc45de24afc84bf292bc206fe4",
            "bb0be91169f236794dde226f9257e41579495e9037d6fb97e9feb41ef5cb5d73b7f6f8e33fcbfc9d",
            "9de10d0000",
        ));
        let expected: String = (0..400)
            .map(|n| format!("riga {}\n", n * 7919 % 1000))
            .collect();
        assert_eq!(gunzip(&long, 10_000).unwrap(), expected.as_bytes());
        assert!(gunzip(&long, 1000).is_err());
        let zeros = hex(concat!(
            "1f8b08000000000002ffedc13101000000c2a0f54f6d0d0fa0000000000000000000000000000000",
            "00000000000000000000000000000000000000000000000000000000000000000000000000000000",
            "00000000000000000000000000000000000000000000000000000000000000000000000000000000",
            "008057037d9511d4a0860100",
        ));
        assert_eq!(gunzip(&zeros, 200_000).unwrap(), vec![0; 100_000]);
        // Contenuti a caso non devono mai mandare in errore il programma.
        for at in 10..long.len() {
            let mut wrong = long.clone();
            wrong[at] ^= 0x55;
            assert!(gunzip(&wrong, 100_000).is_err());
        }
    }
}
