//! Confronto tra due testi e fusione di due versioni nate da una stessa base.

use std::{
    ops::Range,
    time::{Duration, Instant},
};

use similar::{Algorithm, DiffTag, TextDiff, capture_diff_slices_deadline};

/// Oltre, il confronto diventa meno preciso ma non blocca l'interfaccia.
const TIME_LIMIT: Duration = Duration::from_millis(500);
/// Righe più lunghe non mostrano quali parole sono cambiate.
const LONGEST_LINE: usize = 2_000;

/// Un gruppo di righe diverse. Uno dei due lati può essere vuoto.
#[derive(Debug, Clone, PartialEq)]
pub struct Hunk {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// Una riga della vista affiancata. `None` è lo spazio lasciato di fronte a una riga
/// che dall'altra parte non c'è.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub hunk: Option<usize>,
}

#[derive(Default)]
pub struct Diff {
    pub hunks: Vec<Hunk>,
    pub rows: Vec<Row>,
}

fn lines(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

fn hunks(old: &[&str], new: &[&str]) -> Vec<Hunk> {
    let deadline = Instant::now() + TIME_LIMIT;
    let mut hunks: Vec<Hunk> = Vec::new();
    for op in capture_diff_slices_deadline(Algorithm::Myers, old, new, Some(deadline)) {
        if op.tag() == DiffTag::Equal {
            continue;
        }
        let (old, new) = (op.old_range(), op.new_range());
        match hunks.last_mut() {
            Some(last) if last.old.end == old.start && last.new.end == new.start => {
                last.old.end = old.end;
                last.new.end = new.end;
            }
            _ => hunks.push(Hunk { old, new }),
        }
    }
    hunks
}

impl Diff {
    pub fn new(old: &str, new: &str) -> Self {
        let (old, new) = (lines(old), lines(new));
        let hunks = hunks(&old, &new);
        let mut rows = Vec::with_capacity(new.len());
        let (mut at_old, mut at_new) = (0, 0);
        let end = Hunk {
            old: old.len()..old.len(),
            new: new.len()..new.len(),
        };
        for (index, hunk) in hunks.iter().chain([&end]).enumerate() {
            while at_old < hunk.old.start {
                rows.push(Row {
                    old: Some(at_old),
                    new: Some(at_new),
                    hunk: None,
                });
                at_old += 1;
                at_new += 1;
            }
            for line in 0..hunk.old.len().max(hunk.new.len()) {
                rows.push(Row {
                    old: Some(hunk.old.start + line).filter(|line| hunk.old.contains(line)),
                    new: Some(hunk.new.start + line).filter(|line| hunk.new.contains(line)),
                    hunk: Some(index),
                });
            }
            (at_old, at_new) = (hunk.old.end, hunk.new.end);
        }
        Self { hunks, rows }
    }

    /// Il testo nuovo con un solo gruppo riportato com'era.
    pub fn reverted(&self, hunk: usize, old: &str, new: &str) -> String {
        let (old, new) = (lines(old), lines(new));
        let hunk = &self.hunks[hunk];
        [
            &new[..hunk.new.start],
            &old[hunk.old.clone()],
            &new[hunk.new.end..],
        ]
        .concat()
        .join("\n")
    }
}

/// Le parti cambiate dentro due righe corrispondenti, in byte. Vuote se le righe hanno
/// così poco in comune che evidenziarle non aiuta.
pub fn changed_words(old: &str, new: &str) -> [Vec<Range<usize>>; 2] {
    let mut marks = [Vec::new(), Vec::new()];
    if old.len().max(new.len()) > LONGEST_LINE {
        return marks;
    }
    let diff = TextDiff::from_unicode_words(old, new);
    if diff.ratio() < 0.4 {
        return marks;
    }
    let (mut at_old, mut at_new) = (0, 0);
    let mut push = |side: usize, range: Range<usize>| match marks[side].last_mut() {
        Some(last) if last.end == range.start => last.end = range.end,
        _ => marks[side].push(range),
    };
    for change in diff.iter_all_changes() {
        let length = change.value().len();
        match change.tag() {
            similar::ChangeTag::Equal => {
                at_old += length;
                at_new += length;
            }
            similar::ChangeTag::Delete => {
                push(0, at_old..at_old + length);
                at_old += length;
            }
            similar::ChangeTag::Insert => {
                push(1, at_new..at_new + length);
                at_new += length;
            }
        }
    }
    marks
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Ours,
    Theirs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkKind {
    /// Uguale nelle tre versioni.
    Stable,
    /// Cambiato da una parte sola.
    One(Side),
    /// Cambiato allo stesso modo.
    Same,
    Conflict,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub kind: ChunkKind,
    pub base: Vec<String>,
    pub ours: Vec<String>,
    pub theirs: Vec<String>,
    /// Le parti accettate, nell'ordine in cui compaiono nel risultato.
    pub chosen: Vec<Side>,
    /// Righe scritte a mano: sostituiscono le parti accettate.
    pub edited: Option<Vec<String>>,
}

impl Chunk {
    fn new(kind: ChunkKind, base: &[&str], ours: &[&str], theirs: &[&str]) -> Self {
        let own = |lines: &[&str]| lines.iter().map(|line| (*line).to_owned()).collect();
        Self {
            kind,
            base: own(base),
            ours: own(ours),
            theirs: own(theirs),
            chosen: match kind {
                ChunkKind::Stable | ChunkKind::Same => vec![Side::Ours],
                ChunkKind::One(side) => vec![side],
                ChunkKind::Conflict => Vec::new(),
            },
            edited: None,
        }
    }

    pub fn side(&self, side: Side) -> &[String] {
        match side {
            Side::Ours => &self.ours,
            Side::Theirs => &self.theirs,
        }
    }

    /// Finché non si sceglie nulla, resta la versione di partenza.
    pub fn result(&self) -> Vec<String> {
        match &self.edited {
            Some(lines) => lines.clone(),
            None if self.chosen.is_empty() => self.base.clone(),
            None => {
                let sides = self.chosen.iter().map(|side| self.side(*side));
                sides.collect::<Vec<_>>().concat()
            }
        }
    }

    pub fn is_open(&self) -> bool {
        self.kind == ChunkKind::Conflict && self.chosen.is_empty() && self.edited.is_none()
    }

    /// Accetta una parte, o la toglie se era già accettata.
    pub fn toggle(&mut self, side: Side) {
        self.edited = None;
        match self.chosen.iter().position(|chosen| *chosen == side) {
            Some(index) => drop(self.chosen.remove(index)),
            None => self.chosen.push(side),
        }
    }
}

pub struct Merge {
    pub chunks: Vec<Chunk>,
}

impl Merge {
    pub fn new(base: &str, ours: &str, theirs: &str) -> Self {
        let (base, ours, theirs) = (lines(base), lines(ours), lines(theirs));
        let changes = [hunks(&base, &ours), hunks(&base, &theirs)];
        let mut next = [0, 0];
        // Fin dove è arrivata la lettura di base, nostra e loro.
        let (mut at, mut at_side) = (0, [0, 0]);
        let mut chunks = Vec::new();
        loop {
            let starts = (0..2).filter_map(|side| Some(changes[side].get(next[side])?.old.start));
            let start = starts.min().unwrap_or(base.len());
            let equal = start - at;
            if equal > 0 {
                chunks.push(Chunk::new(
                    ChunkKind::Stable,
                    &base[at..start],
                    &ours[at_side[0]..at_side[0] + equal],
                    &theirs[at_side[1]..at_side[1] + equal],
                ));
                at_side = at_side.map(|at| at + equal);
            }
            if next[0] == changes[0].len() && next[1] == changes[1].len() {
                break;
            }
            // Le modifiche che si toccano formano un solo gruppo, come per git.
            let (mut end, mut length) = (start, [0isize; 2]);
            while let Some(side) = (0..2).find(|&side| {
                let change = changes[side].get(next[side]);
                change.is_some_and(|change| change.old.start <= end)
            }) {
                let change = &changes[side][next[side]];
                end = end.max(change.old.end);
                length[side] += change.new.len() as isize - change.old.len() as isize;
                next[side] += 1;
            }
            let ends: [usize; 2] = std::array::from_fn(|side| {
                (at_side[side] + end - start).saturating_add_signed(length[side])
            });
            push_change(
                &mut chunks,
                &base[start..end],
                &ours[at_side[0]..ends[0]],
                &theirs[at_side[1]..ends[1]],
            );
            (at, at_side) = (end, ends);
        }
        Self { chunks }
    }

    pub fn text(&self) -> String {
        let lines: Vec<_> = self.chunks.iter().flat_map(Chunk::result).collect();
        lines.join("\n")
    }

    pub fn open_conflicts(&self) -> usize {
        self.chunks.iter().filter(|chunk| chunk.is_open()).count()
    }
}

fn push_change(chunks: &mut Vec<Chunk>, base: &[&str], ours: &[&str], theirs: &[&str]) {
    let kind = if ours == theirs {
        ChunkKind::Same
    } else if ours == base {
        ChunkKind::One(Side::Theirs)
    } else if theirs == base {
        ChunkKind::One(Side::Ours)
    } else {
        // Le righe uguali attorno a un conflitto non sono da decidere. Senza una base,
        // cioè con due file nuovi, nemmeno quelle in mezzo.
        let mut parts = hunks(ours, theirs);
        // Un file vuoto è una sola riga vuota.
        let no_base = base.iter().all(|line| line.is_empty());
        if let ([first, .., last], false) = (parts.as_slice(), no_base) {
            parts = vec![Hunk {
                old: first.old.start..last.old.end,
                new: first.new.start..last.new.end,
            }];
        }
        let mut at = 0;
        let mut base = base;
        for part in parts {
            push_same(chunks, &ours[at..part.old.start]);
            chunks.push(Chunk::new(
                ChunkKind::Conflict,
                std::mem::take(&mut base),
                &ours[part.old.clone()],
                &theirs[part.new],
            ));
            at = part.old.end;
        }
        push_same(chunks, &ours[at..]);
        return;
    };
    chunks.push(Chunk::new(kind, base, ours, theirs));
}

fn push_same(chunks: &mut Vec<Chunk>, lines: &[&str]) {
    if !lines.is_empty() {
        chunks.push(Chunk::new(ChunkKind::Same, &[], lines, lines));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_align_and_each_hunk_reverts_alone() {
        let (old, new) = ("a\nb\nc\nd\n", "a\nB\nB2\nc\n");
        let diff = Diff::new(old, new);
        let rows: Vec<_> = diff.rows.iter().map(|row| (row.old, row.new)).collect();
        assert_eq!(
            rows,
            [
                (Some(0), Some(0)),
                (Some(1), Some(1)),
                (None, Some(2)),
                (Some(2), Some(3)),
                (Some(3), None),
                (Some(4), Some(4)),
            ]
        );
        assert_eq!(diff.hunks.len(), 2);
        assert_eq!(diff.reverted(0, old, new), "a\nb\nc\n");
        assert_eq!(diff.reverted(1, old, new), "a\nB\nB2\nc\nd\n");
        // Anche la sola riga finale mancante è una differenza.
        let diff = Diff::new("a\n", "a");
        assert_eq!(diff.reverted(0, "a\n", "a"), "a\n");
        assert!(Diff::new("a", "a").hunks.is_empty());
    }

    #[test]
    fn changed_words_skip_unrelated_lines() {
        let [old, new] = changed_words("let a = uno;", "let a = due;");
        let words = 8..11;
        assert_eq!((old, new), (vec![words.clone()], vec![words]));
        assert!(changed_words("abc", "x y z").iter().all(Vec::is_empty));
    }

    fn kinds(merge: &Merge) -> Vec<ChunkKind> {
        merge.chunks.iter().map(|chunk| chunk.kind).collect()
    }

    #[test]
    fn changes_far_apart_merge_alone() {
        let merge = Merge::new("a\nb\nc\nd\ne\n", "A\nb\nc\nd\ne\n", "a\nb\nc\ne\nf\n");
        assert_eq!(merge.open_conflicts(), 0);
        assert_eq!(merge.text(), "A\nb\nc\ne\nf\n");
    }

    #[test]
    fn conflicts_wait_for_a_choice() {
        use ChunkKind::*;
        let mut merge = Merge::new("a\nx\nz\n", "a\ncomune\nnoi\nz\n", "a\ncomune\nloro\nz\n");
        assert_eq!(kinds(&merge), [Stable, Same, Conflict, Stable]);
        assert_eq!(merge.open_conflicts(), 1);
        merge.chunks[2].toggle(Side::Theirs);
        merge.chunks[2].toggle(Side::Ours);
        assert_eq!(merge.text(), "a\ncomune\nloro\nnoi\nz\n");
        merge.chunks[2].toggle(Side::Theirs);
        assert_eq!(merge.text(), "a\ncomune\nnoi\nz\n");
        merge.chunks[2].edited = Some(vec!["mio".into()]);
        assert_eq!(merge.text(), "a\ncomune\nmio\nz\n");
        assert_eq!(merge.open_conflicts(), 0);
    }

    #[test]
    fn deletion_against_change_and_two_new_files_conflict() {
        let mut merge = Merge::new("a\nb\nc", "a\nc", "a\nB\nc");
        assert_eq!(merge.open_conflicts(), 1);
        merge.chunks[1].toggle(Side::Ours);
        assert_eq!(merge.text(), "a\nc");

        let merge = Merge::new("", "uno\nin mezzo\ndue", "UNO\nin mezzo\nDUE");
        assert_eq!(merge.open_conflicts(), 2);
    }

    /// Accettando sempre la stessa parte dove c'è conflitto, e confrontando con git.
    #[test]
    fn agrees_with_git_merge_file() {
        let folder = tempfile::tempdir().unwrap();
        let mut seed = 7u32;
        let mut random = move |limit: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % limit
        };
        for _ in 0..40 {
            let base: Vec<_> = (0..12).map(|line| format!("riga {line}")).collect();
            let mut change = |name: &str| {
                let mut lines = base.clone();
                for _ in 0..2 {
                    let at = random(lines.len() as u32) as usize;
                    match random(3) {
                        0 => drop(lines.remove(at)),
                        1 => lines[at] = format!("{name} {at}"),
                        _ => lines.insert(at, format!("nuova {name} {at}")),
                    }
                }
                lines.join("\n") + "\n"
            };
            let (ours, theirs) = (change("noi"), change("loro"));
            let base = base.join("\n") + "\n";
            for (name, text) in [("base", &base), ("ours", &ours), ("theirs", &theirs)] {
                std::fs::write(folder.path().join(name), text).unwrap();
            }
            let output = std::process::Command::new("git")
                .current_dir(folder.path())
                .args(["merge-file", "-p", "--diff-algorithm=myers", "--ours"])
                .args(["ours", "base", "theirs"])
                .output()
                .unwrap();
            let mut merge = Merge::new(&base, &ours, &theirs);
            for chunk in merge.chunks.iter_mut().filter(|chunk| chunk.is_open()) {
                chunk.toggle(Side::Ours);
            }
            let expected = String::from_utf8(output.stdout).unwrap();
            assert_eq!(merge.text(), expected, "{base}---\n{ours}---\n{theirs}");
        }
    }
}
