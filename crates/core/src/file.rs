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
///
/// Si scrive invece sul posto, rinunciando all'atomicità, quando sostituirlo cambierebbe altro:
/// se ha più nomi, che resterebbero al vecchio contenuto; se nella cartella non si possono
/// creare file; se il nuovo non può avere lo stesso proprietario. ACL e attributi estesi del
/// file sostituito non si copiano.
pub fn write(path: &Path, contents: &str) -> io::Result<()> {
    let target = match fs::canonicalize(path) {
        Ok(target) => target,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return fs::write(path, contents),
        Err(error) => return Err(error),
    };
    let metadata = fs::metadata(&target)?;
    let permissions = metadata.permissions();
    if permissions.readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "il file è in sola lettura",
        ));
    }
    if has_other_names(&metadata) {
        return write_in_place(&target, contents);
    }
    let directory = target.parent().unwrap_or(Path::new("."));
    let mut temporary = match tempfile::NamedTempFile::new_in(directory) {
        Ok(temporary) => temporary,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            return write_in_place(&target, contents);
        }
        Err(error) => return Err(error),
    };
    if !keeps_owner(temporary.as_file(), &metadata) {
        drop(temporary);
        return write_in_place(&target, contents);
    }
    temporary.write_all(contents.as_bytes())?;
    temporary.as_file().set_permissions(permissions)?;
    temporary.as_file().sync_all()?;
    temporary.persist(&target).map_err(|error| error.error)?;
    Ok(())
}

/// Sopra il file che c'è, che resta lo stesso per chi lo conosce con un altro nome.
fn write_in_place(target: &Path, contents: &str) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(target)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()
}

/// Se il file ha altri nomi oltre a questo. Fuori da Unix non si sa.
fn has_other_names(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::MetadataExt::nlink(metadata) > 1
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        false
    }
}

/// Dà a `new` il proprietario e il gruppo del file che sostituirà. Falso se non si può.
fn keeps_owner(new: &fs::File, old: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, fchown};
        let wanted = (old.uid(), old.gid());
        let same = |found: fs::Metadata| (found.uid(), found.gid()) == wanted;
        new.metadata().is_ok_and(same) || fchown(new, Some(wanted.0), Some(wanted.1)).is_ok()
    }
    #[cfg(not(unix))]
    {
        let _ = (new, old);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_files_are_replaced_and_new_ones_created() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.txt");
        write(&path, "uno").unwrap();
        write(&path, "due").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "due");
        // Non restano file di lavoro.
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn other_names_of_a_file_see_the_new_content() {
        use std::os::unix::fs::MetadataExt;
        let folder = tempfile::tempdir().unwrap();
        let (path, other) = (folder.path().join("a.txt"), folder.path().join("b.txt"));
        fs::write(&path, "uno").unwrap();
        fs::hard_link(&path, &other).unwrap();
        let before = fs::metadata(&path).unwrap().ino();
        write(&path, "due").unwrap();
        assert_eq!(fs::read_to_string(&other).unwrap(), "due");
        assert_eq!(fs::metadata(&path).unwrap().ino(), before);
        // Senza altri nomi si sostituisce: è il modo che non tronca.
        fs::remove_file(&other).unwrap();
        write(&path, "tre").unwrap();
        assert_ne!(fs::metadata(&path).unwrap().ino(), before);
    }

    #[cfg(unix)]
    #[test]
    fn a_writable_file_is_saved_in_a_folder_that_is_not() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let locked = folder.path().join("chiusa");
        fs::create_dir(&locked).unwrap();
        let path = locked.join("a.txt");
        fs::write(&path, "uno").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        // L'amministratore scrive ovunque: lì non c'è niente da provare.
        if fs::write(locked.join("prova"), "").is_err() {
            write(&path, "due").unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), "due");
            assert_eq!(fs::read_dir(&locked).unwrap().count(), 1);
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    }
}
