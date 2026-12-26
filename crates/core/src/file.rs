use std::{fs, io, io::Write, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    Crlf,
}

impl LineEnding {
    pub fn native() -> Self {
        if cfg!(windows) { Self::Crlf } else { Self::Lf }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
        }
    }
}

/// Un file tutto CRLF si normalizza a LF in memoria. Uno misto resta com'è, così
/// salvarlo non cambia righe che l'utente non ha toccato.
pub(crate) fn decode(bytes: Vec<u8>) -> io::Result<(String, LineEnding)> {
    let text = String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "il file non è testo UTF-8"))?;
    let lf = text.matches('\n').count();
    let crlf = text.matches("\r\n").count();
    Ok(match (lf, crlf) {
        (0, _) => (text, LineEnding::native()),
        (lf, crlf) if lf == crlf => (text.replace("\r\n", "\n"), LineEnding::Crlf),
        _ => (text, LineEnding::Lf),
    })
}

/// Il testo di un file come lo mostra l'editor. `None` se è binario o in un'altra codifica.
pub fn read(path: &Path) -> io::Result<Option<String>> {
    let bytes = fs::read(path)?;
    if bytes.contains(&0) {
        return Ok(None);
    }
    Ok(decode(bytes).ok().map(|(text, _)| text))
}

pub(crate) fn encode(text: String, ending: LineEnding) -> String {
    match ending {
        LineEnding::Lf => text,
        LineEnding::Crlf => text.replace("\r\n", "\n").replace('\n', "\r\n"),
    }
}

/// Un file esistente si sostituisce in modo atomico, così un errore a metà scrittura
/// non lo tronca. I link simbolici e i permessi restano.
pub fn write(path: &Path, contents: &str) -> io::Result<()> {
    let target = match fs::canonicalize(path) {
        Ok(target) => target,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return fs::write(path, contents),
        Err(error) => return Err(error),
    };
    let permissions = fs::metadata(&target)?.permissions();
    if permissions.readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "il file è in sola lettura",
        ));
    }
    let directory = target.parent().unwrap_or(Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(contents.as_bytes())?;
    temporary.as_file().set_permissions(permissions)?;
    temporary.as_file().sync_all()?;
    temporary.persist(&target).map_err(|error| error.error)?;
    Ok(())
}
