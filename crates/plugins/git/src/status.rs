//! Lettura di `git status --porcelain=v2 --branch -z`.

use developme_plugin_api::MarkKind;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// `None` se HEAD non è su un ramo.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub files: Vec<ChangedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    /// Relativo alla radice del repository.
    pub path: String,
    pub kind: ChangeKind,
    /// C'è qualcosa nell'indice, pronto per il commit.
    pub staged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Untracked,
    Added,
    Modified,
    Deleted,
    Conflict,
}

impl ChangeKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Untracked => "non tracciato",
            Self::Added => "nuovo",
            Self::Modified => "modificato",
            Self::Deleted => "eliminato",
            Self::Conflict => "in conflitto",
        }
    }

    pub fn mark(self) -> MarkKind {
        match self {
            Self::Untracked | Self::Added => MarkKind::Added,
            Self::Modified | Self::Deleted => MarkKind::Modified,
            Self::Conflict => MarkKind::Conflict,
        }
    }
}

impl Status {
    pub fn parse(output: &str) -> Self {
        let mut status = Self::default();
        let mut records = output.split('\0');
        while let Some(record) = records.next() {
            let Some((tag, rest)) = record.split_once(' ') else {
                continue;
            };
            match tag {
                "#" => status.parse_header(rest),
                "1" => status.push_change(rest, 7),
                "2" => {
                    status.push_change(rest, 8);
                    // Il nome precedente occupa un record a parte.
                    records.next();
                }
                "u" => status.push(rest.splitn(10, ' ').last(), ChangeKind::Conflict, false),
                "?" => status.push(Some(rest), ChangeKind::Untracked, false),
                _ => {}
            }
        }
        status
    }

    fn parse_header(&mut self, header: &str) {
        match header.split_once(' ') {
            Some(("branch.head", "(detached)")) => {}
            Some(("branch.head", name)) => self.branch = Some(name.to_owned()),
            Some(("branch.upstream", name)) => self.upstream = Some(name.to_owned()),
            Some(("branch.ab", counts)) => {
                for count in counts.split(' ') {
                    let number = count
                        .get(1..)
                        .and_then(|number| number.parse().ok())
                        .unwrap_or(0);
                    if count.starts_with('+') {
                        self.ahead = number;
                    } else {
                        self.behind = number;
                    }
                }
            }
            _ => {}
        }
    }

    /// `fields` è il numero di campi prima del percorso, che può contenere spazi.
    fn push_change(&mut self, record: &str, fields: usize) {
        let mut codes = record.chars();
        let (index, tree) = (codes.next().unwrap_or('.'), codes.next().unwrap_or('.'));
        let kind = match (index, tree) {
            ('D', _) | (_, 'D') => ChangeKind::Deleted,
            ('A', _) => ChangeKind::Added,
            _ => ChangeKind::Modified,
        };
        self.push(
            record.splitn(fields + 1, ' ').nth(fields),
            kind,
            index != '.',
        );
    }

    fn push(&mut self, path: Option<&str>, kind: ChangeKind, staged: bool) {
        if let Some(path) = path {
            self.files.push(ChangedFile {
                path: path.to_owned(),
                kind,
                staged,
            });
        }
    }

    pub fn summary(&self) -> String {
        let mut text = format!("git: {}", self.branch.as_deref().unwrap_or("nessun ramo"));
        if self.ahead > 0 {
            text += &format!(" ↑{}", self.ahead);
        }
        if self.behind > 0 {
            text += &format!(" ↓{}", self.behind);
        }
        if !self.files.is_empty() {
            text += &format!(" · {}", files(self.files.len()));
        }
        text
    }
}

pub fn files(count: usize) -> String {
    match count {
        1 => "1 file modificato".into(),
        _ => format!("{count} file modificati"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_kind_of_record() {
        let zeros = "0".repeat(40);
        let output = [
            "# branch.oid abc".into(),
            "# branch.head main".into(),
            "# branch.upstream origin/main".into(),
            "# branch.ab +2 -1".into(),
            format!("1 .M N... 100644 100644 100644 {zeros} {zeros} src/con spazi.rs"),
            format!("1 A. N... 000000 100644 100644 {zeros} {zeros} nuovo.rs"),
            format!("1 .D N... 100644 100644 000000 {zeros} {zeros} via.rs"),
            format!("2 R. N... 100644 100644 100644 {zeros} {zeros} R100 dopo.rs"),
            "prima.rs".into(),
            format!("u UU N... 100644 100644 100644 100644 {zeros} {zeros} {zeros} lite.rs"),
            "? appunti di oggi.txt".into(),
            String::new(),
        ]
        .join("\0");
        let status = Status::parse(&output);
        assert_eq!(status.branch.as_deref(), Some("main"));
        assert_eq!(status.upstream.as_deref(), Some("origin/main"));
        assert_eq!((status.ahead, status.behind), (2, 1));
        let files: Vec<_> = status
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.kind, file.staged))
            .collect();
        assert_eq!(
            files,
            [
                ("src/con spazi.rs", ChangeKind::Modified, false),
                ("nuovo.rs", ChangeKind::Added, true),
                ("via.rs", ChangeKind::Deleted, false),
                ("dopo.rs", ChangeKind::Modified, true),
                ("lite.rs", ChangeKind::Conflict, false),
                ("appunti di oggi.txt", ChangeKind::Untracked, false),
            ]
        );
        assert_eq!(status.summary(), "git: main ↑2 ↓1 · 6 file modificati");
    }
}
