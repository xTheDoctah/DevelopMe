//! Ricerca nel testo, la stessa per il file aperto e per tutto il progetto.
//!
//! Le occorrenze sono intervalli di byte del testo originale e non sono mai vuote: ciò che
//! `^` o `a*` trovano tra un carattere e l'altro non si può né mostrare né selezionare.

use std::ops::Range;

use icu_normalizer::DecomposingNormalizerBorrowed;
use regex::{Regex, RegexBuilder};

use crate::TextEdit;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
    /// Ignora gli accenti e ammette qualche errore di battitura. Esclude `regex`.
    pub fuzzy: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Matches {
    pub ranges: Vec<Range<usize>>,
    /// Ce n'erano altre oltre il limite.
    pub truncated: bool,
}

impl Matches {
    /// Falso se non c'è più posto.
    fn push(&mut self, range: Range<usize>, limit: usize) -> bool {
        self.truncated = self.ranges.len() == limit;
        if !self.truncated {
            self.ranges.push(range);
        }
        !self.truncated
    }
}

#[derive(Debug, Clone)]
pub struct Query {
    matcher: Matcher,
    /// Il testo cercato è un'espressione: la sostituzione può usarne i gruppi.
    groups: bool,
}

#[derive(Debug, Clone)]
enum Matcher {
    Regex(Regex),
    Fuzzy(Fuzzy),
}

/// Un testo sostitutivo già controllato.
#[derive(Debug, Clone)]
pub struct Replacement(Vec<Part>);

#[derive(Debug, Clone, PartialEq)]
enum Part {
    Text(String),
    Group(usize),
}

/// Il testo da cercare per ritrovare proprio `text`.
pub fn literal(text: &str, options: SearchOptions) -> String {
    match options.regex {
        true => regex::escape(text),
        false => text.to_owned(),
    }
}

impl Query {
    /// `None` se non c'è nulla da cercare.
    pub fn new(text: &str, options: SearchOptions) -> Result<Option<Self>, String> {
        if text.is_empty() {
            return Ok(None);
        }
        if options.fuzzy {
            if options.regex {
                return Err("la ricerca approssimata non si combina con le regex".into());
            }
            return Ok(Fuzzy::new(text, options).map(|fuzzy| Self {
                matcher: Matcher::Fuzzy(fuzzy),
                groups: false,
            }));
        }
        let mut pattern = match options.regex {
            true => text.to_owned(),
            false => regex::escape(text),
        };
        let build = |pattern: &str| {
            RegexBuilder::new(pattern)
                .case_insensitive(!options.case_sensitive)
                .multi_line(true)
                .crlf(true)
                .build()
        };
        // Da sola, prima: dentro altre parentesi `a)(b` sembrerebbe valida.
        let mut regex = build(&pattern).map_err(|error| explain(&error))?;
        if options.whole_word {
            // Ai due estremi non devono esserci lettere da entrambe le parti. L'a capo chiude
            // un eventuale commento di `(?x)`.
            let comment = if build(&format!("(?:{pattern})")).is_err() {
                "\n"
            } else {
                ""
            };
            pattern =
                format!(r"(?:\b|\b{{start-half}})(?:{pattern}{comment})(?:\b|\b{{end-half}})");
            regex = build(&pattern).map_err(|error| explain(&error))?;
        }
        Ok(Some(Self {
            matcher: Matcher::Regex(regex),
            groups: options.regex,
        }))
    }

    /// Le prime `limit` occorrenze, in ordine e senza sovrapposizioni. Smette presto se
    /// `cancelled` diventa vero.
    pub fn find(&self, text: &str, limit: usize, cancelled: &dyn Fn() -> bool) -> Matches {
        let mut matches = Matches::default();
        match &self.matcher {
            Matcher::Regex(regex) => {
                for found in regex.find_iter(text) {
                    if cancelled() || !found.is_empty() && !matches.push(found.range(), limit) {
                        break;
                    }
                }
            }
            Matcher::Fuzzy(fuzzy) => {
                let mut start = 0;
                let mut line = Vec::new();
                let mut rows = Rows::default();
                for text in text.split_inclusive('\n') {
                    fold(text, start, fuzzy.case_sensitive, &mut line);
                    if cancelled() || !fuzzy.find(&line, &mut rows, &mut matches, limit) {
                        break;
                    }
                    start += text.len();
                }
            }
        }
        matches
    }

    /// Con le regex valgono `$1`, `${nome}` e `$$`; altrimenti il testo è letterale.
    pub fn replacement(&self, text: &str) -> Result<Replacement, String> {
        let regex = match &self.matcher {
            Matcher::Regex(regex) if self.groups => regex,
            _ => return Ok(Replacement(vec![Part::Text(text.to_owned())])),
        };
        let mut parts = Vec::new();
        let mut rest = text;
        while let Some(at) = rest.find('$') {
            parts.push(Part::Text(rest[..at].to_owned()));
            rest = &rest[at + 1..];
            if let Some(after) = rest.strip_prefix('$') {
                parts.push(Part::Text("$".into()));
                rest = after;
            } else if let Some((name, after)) =
                (rest.strip_prefix('{')).and_then(|rest| rest.split_once('}'))
            {
                let named = regex.capture_names().position(|known| known == Some(name));
                let number = name.parse().ok().filter(|at| *at < regex.captures_len());
                let group = named.or(number);
                parts.push(Part::Group(
                    group.ok_or_else(|| format!("il gruppo ${{{name}}} non esiste"))?,
                ));
                rest = after;
            } else {
                // Come altrove, `$12` è il gruppo 1 seguito da un 2 se i gruppi sono meno.
                let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                let group = (1..=digits).rev().find_map(|digits| {
                    let group = rest[..digits].parse().ok()?;
                    (group < regex.captures_len()).then_some((group, digits))
                });
                match group {
                    Some((group, digits)) => {
                        parts.push(Part::Group(group));
                        rest = &rest[digits..];
                    }
                    None if digits > 0 => {
                        return Err(format!("il gruppo ${} non esiste", &rest[..digits]));
                    }
                    None => parts.push(Part::Text("$".into())),
                }
            }
        }
        parts.push(Part::Text(rest.to_owned()));
        Ok(Replacement(parts))
    }

    /// La modifica che sostituisce l'occorrenza in `range`. `None` se non è più lì.
    pub fn edit(
        &self,
        text: &str,
        range: Range<usize>,
        replacement: &Replacement,
    ) -> Option<TextEdit> {
        text.get(range.clone()).filter(|found| !found.is_empty())?;
        let captures = match &self.matcher {
            Matcher::Regex(regex) => {
                let captures = regex.captures_at(text, range.start)?;
                if captures.get(0)?.range() != range {
                    return None;
                }
                Some(captures)
            }
            Matcher::Fuzzy(_) => None,
        };
        let mut new = String::new();
        for part in &replacement.0 {
            match part {
                Part::Text(text) => new += text,
                Part::Group(group) => {
                    let found = captures.as_ref().and_then(|captures| captures.get(*group));
                    new += found.map_or("", |found| found.as_str());
                }
            }
        }
        Some(TextEdit { range, text: new })
    }

    /// Le modifiche per tutte le occorrenze. Il testo inserito non si cerca di nuovo.
    pub fn edits(&self, text: &str, replacement: &Replacement) -> Vec<TextEdit> {
        let ranges = self.find(text, usize::MAX, &|| false).ranges;
        ranges
            .into_iter()
            .filter_map(|range| self.edit(text, range, replacement))
            .collect()
    }
}

/// Gli errori più comuni in italiano; gli altri come li scrive la libreria.
fn explain(error: &regex::Error) -> String {
    let text = match error {
        regex::Error::CompiledTooBig(_) => return "espressione troppo grande".into(),
        error => error.to_string(),
    };
    let reason = text.rsplit("error: ").next().unwrap_or(&text).trim();
    let known = [
        ("unclosed group", "parentesi tonda non chiusa"),
        ("unopened group", "parentesi tonda chiusa e mai aperta"),
        ("unclosed character class", "parentesi quadra non chiusa"),
        ("unclosed counted", "parentesi graffa non chiusa"),
        ("repetition operator missing", "manca cosa ripetere"),
        ("repetition quantifier expects", "ripetizione non valida"),
        ("invalid repetition count", "ripetizione non valida"),
        ("incomplete escape", "manca il carattere dopo la barra \\"),
        (
            "unrecognized escape",
            "sequenza con la barra \\ sconosciuta",
        ),
        ("invalid character class range", "intervallo al contrario"),
        ("look-around", "(?=…) e simili non sono disponibili"),
        (
            "backreferences",
            "i riferimenti come \\1 non sono disponibili",
        ),
    ];
    let known = known.iter().find(|(start, _)| reason.starts_with(start));
    let reason = known.map_or(reason, |(_, italian)| italian);
    format!("regex non valida: {reason}")
}

// --- Ricerca approssimata ---

/// Quanto è netto il confine prima di un carattere.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
enum Edge {
    None,
    /// Una parte di un nome: `calcola|Totale`, `calcola|_|totale`.
    Part,
    Word,
}

/// Un carattere senza accenti, con i byte da cui viene.
#[derive(Debug, Clone, Copy)]
struct Folded {
    ch: char,
    start: usize,
    end: usize,
    word: bool,
    edge: Edge,
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn edge(before: Option<char>, after: char) -> Edge {
    let Some(before) = before.filter(|before| is_word(*before) && is_word(after)) else {
        return Edge::Word;
    };
    let part = before == '_'
        || after == '_'
        || before.is_lowercase() && after.is_uppercase()
        || before.is_numeric() != after.is_numeric();
    if part { Edge::Part } else { Edge::None }
}

/// Toglie gli accenti e, se serve, le maiuscole. Gli accenti staccati dalla loro lettera
/// contano nella sua lunghezza.
fn fold(text: &str, base: usize, case_sensitive: bool, out: &mut Vec<Folded>) {
    const NORMALIZER: DecomposingNormalizerBorrowed = DecomposingNormalizerBorrowed::new_nfd();
    let is_accent = |ch: char| ('\u{300}'..='\u{36f}').contains(&ch);
    out.clear();
    let mut previous = None;
    for (at, ch) in text.char_indices() {
        let (start, end) = (base + at, base + at + ch.len_utf8());
        if is_accent(ch) {
            if let Some(last) = out.last_mut() {
                last.end = end;
            }
            continue;
        }
        let mut edge = edge(previous, ch);
        previous = Some(ch);
        let mut push = |ch| {
            out.push(Folded {
                ch,
                start,
                end,
                word: is_word(ch),
                edge: std::mem::replace(&mut edge, Edge::None),
            })
        };
        if ch.is_ascii() {
            push(if case_sensitive {
                ch
            } else {
                ch.to_ascii_lowercase()
            });
            continue;
        }
        for ch in NORMALIZER.normalize_iter(std::iter::once(ch)) {
            match case_sensitive {
                _ if is_accent(ch) => {}
                true => push(ch),
                false => ch
                    .to_lowercase()
                    .filter(|ch| !is_accent(*ch))
                    .for_each(&mut push),
            }
        }
    }
}

#[derive(Debug, Clone)]
struct Fuzzy {
    pattern: Vec<char>,
    case_sensitive: bool,
    whole_word: bool,
    /// Errori ammessi: nessuno fino a 3 caratteri, uno da 4 a 7, due da 8 in su.
    errors: usize,
}

/// Le ultime tre righe della tabella delle distanze.
#[derive(Default)]
struct Rows([Vec<usize>; 3]);

/// Un tratto della riga, con i suoi errori.
#[derive(Clone, Copy)]
struct Candidate {
    start: usize,
    end: usize,
    errors: usize,
}

impl Fuzzy {
    fn new(text: &str, options: SearchOptions) -> Option<Self> {
        let mut folded = Vec::new();
        fold(text, 0, options.case_sensitive, &mut folded);
        let pattern: Vec<_> = folded.iter().map(|folded| folded.ch).collect();
        (!pattern.is_empty()).then_some(Self {
            case_sensitive: options.case_sensitive,
            whole_word: options.whole_word,
            errors: match pattern.len() {
                ..4 => 0,
                4..8 => 1,
                _ => 2,
            },
            pattern,
        })
    }

    fn edge_at(line: &[Folded], at: usize) -> Edge {
        line.get(at).map_or(Edge::Word, |folded| folded.edge)
    }

    /// Senza errori va bene ovunque; con errori il testo deve cominciare e finire dove
    /// comincia e finisce una parola o una parte di un nome.
    fn candidate(&self, line: &[Folded], start: usize, rows: &mut Rows) -> Option<Candidate> {
        let whole = |end| {
            !self.whole_word
                || Self::edge_at(line, start) == Edge::Word
                    && Self::edge_at(line, end) == Edge::Word
        };
        let size = self.pattern.len();
        let exact = line[start..].iter().map(|folded| folded.ch);
        if line.len() - start >= size
            && exact.take(size).eq(self.pattern.iter().copied())
            && whole(start + size)
        {
            return Some(Candidate {
                start,
                end: start + size,
                errors: 0,
            });
        }
        let first_word = is_word(self.pattern[0]);
        if self.errors == 0 || line[start].edge == Edge::None || first_word && !line[start].word {
            return None;
        }
        self.approximate(line, start, rows, whole)
    }

    /// Distanza di modifica, dove anche scambiare due lettere vicine è un errore solo. Si
    /// calcola solo la fascia della tabella entro gli errori ammessi.
    fn approximate(
        &self,
        line: &[Folded],
        start: usize,
        Rows(rows): &mut Rows,
        whole: impl Fn(usize) -> bool,
    ) -> Option<Candidate> {
        let (pattern, size, errors) = (&self.pattern, self.pattern.len(), self.errors);
        let last_word = is_word(pattern[size - 1]);
        let far = errors + 1;
        for row in rows.iter_mut() {
            row.resize(size + 1, far);
        }
        for (at, value) in rows[0].iter_mut().take(far + 1).enumerate() {
            *value = at.min(far);
        }
        let mut best: Option<Candidate> = None;
        for length in 1..=(size + errors).min(line.len() - start) {
            // Dopo il giro: 0 è la riga nuova, 1 la precedente, 2 quella prima ancora.
            rows.rotate_right(1);
            let [row, previous, before] = rows;
            let ch = line[start + length - 1].ch;
            let (low, high) = (length.saturating_sub(errors), (length + errors).min(size));
            if low > 0 {
                row[low - 1] = far;
            }
            let mut least = far;
            for at in low..=high {
                let mut value = previous[at] + 1;
                if at > 0 {
                    let same = pattern[at - 1] == ch;
                    value = value.min(row[at - 1] + 1);
                    value = value.min(previous[at - 1] + usize::from(!same));
                    if at > 1
                        && length > 1
                        && pattern[at - 2] == ch
                        && pattern[at - 1] == line[start + length - 2].ch
                    {
                        value = value.min(before[at - 2] + 1);
                    }
                }
                row[at] = value.min(far);
                least = least.min(row[at]);
            }
            if high < size {
                row[high + 1] = far;
            }
            if least == far {
                break;
            }
            let end = start + length;
            if high == size
                && row[size] <= errors
                && best.is_none_or(|best| row[size] < best.errors)
                && Self::edge_at(line, end) != Edge::None
                && (!last_word || line[end - 1].word)
                && whole(end)
            {
                best = Some(Candidate {
                    start,
                    end,
                    errors: row[size],
                });
            }
        }
        best
    }

    fn find(&self, line: &[Folded], rows: &mut Rows, matches: &mut Matches, limit: usize) -> bool {
        let mut at = 0;
        while at < line.len() {
            let Some(mut found) = self.candidate(line, at, rows) else {
                at += 1;
                continue;
            };
            // Più avanti, nello stesso tratto, può esserci di meglio: "e funzione".
            let mut next = at + 1;
            while found.errors > 0 && next < found.end {
                if let Some(better) = self.candidate(line, next, rows)
                    && better.errors < found.errors
                {
                    found = better;
                }
                next += 1;
            }
            let range = line[found.start].start..line[found.end - 1].end;
            at = found.end;
            // Un carattere scomposto in più parti si prende intero, una volta sola.
            while line.get(at).is_some_and(|next| next.start < range.end) {
                at += 1;
            }
            if !matches.push(range, limit) {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: SearchOptions = SearchOptions {
        case_sensitive: false,
        whole_word: false,
        regex: false,
        fuzzy: false,
    };
    const CASE: SearchOptions = SearchOptions {
        case_sensitive: true,
        ..PLAIN
    };
    const WORD: SearchOptions = SearchOptions {
        whole_word: true,
        ..PLAIN
    };
    const REGEX: SearchOptions = SearchOptions {
        regex: true,
        ..PLAIN
    };
    const FUZZY: SearchOptions = SearchOptions {
        fuzzy: true,
        ..PLAIN
    };

    fn query(pattern: &str, options: SearchOptions) -> Query {
        Query::new(pattern, options).unwrap().unwrap()
    }

    fn ranges(pattern: &str, options: SearchOptions, text: &str) -> Vec<Range<usize>> {
        let found = query(pattern, options).find(text, usize::MAX, &|| false);
        assert!(!found.truncated);
        found.ranges
    }

    fn found<'a>(pattern: &str, options: SearchOptions, text: &'a str) -> Vec<&'a str> {
        let ranges = ranges(pattern, options, text).into_iter();
        ranges.map(|range| &text[range]).collect()
    }

    fn replaced(pattern: &str, options: SearchOptions, text: &str, with: &str) -> String {
        let query = query(pattern, options);
        let mut document = crate::Document::new(text);
        let edits = query.edits(text, &query.replacement(with).unwrap());
        document.apply_edits(edits).unwrap();
        document.text()
    }

    #[test]
    fn plain_text_is_literal_and_ignores_case_unless_asked() {
        assert_eq!(found("a.b", PLAIN, "a.b A.B axb"), ["a.b", "A.B"]);
        assert_eq!(found("a.b", CASE, "a.b A.B axb"), ["a.b"]);
        assert_eq!(ranges("aa", PLAIN, "aaaaa"), [0..2, 2..4]);
        assert_eq!(found("è", PLAIN, "perché È 🦀 è"), ["È", "è"]);
        // `İ` minuscola è più lunga: gli intervalli restano quelli del testo vero.
        assert_eq!(found("stan", PLAIN, "İSTANBUL"), ["STAN"]);
        assert_eq!(found("x\ny", PLAIN, "x\ny"), ["x\ny"]);
        assert!(Query::new("", PLAIN).unwrap().is_none());
    }

    #[test]
    fn whole_words_look_at_both_ends() {
        let text = "re Re_ rete (re) è_re perché re";
        assert_eq!(found("re", WORD, text).len(), 3);
        assert_eq!(found("perch", WORD, text), [""; 0]);
        assert_eq!(found("(re)", WORD, "a(re)b"), ["(re)"]);
        let both = SearchOptions {
            case_sensitive: true,
            ..WORD
        };
        assert_eq!(found("Re", both, "re Re Rex"), ["Re"]);
        assert_eq!(ranges("Re", both, "re Re Rex")[0], 3..5);
        // Se la prima alternativa non è una parola intera, si prova l'altra.
        let regex = SearchOptions {
            regex: true,
            ..WORD
        };
        assert_eq!(found("a|ab", regex, "ab"), ["ab"]);
        assert_eq!(found("(?x) ab # nota", regex, "ab abc"), ["ab"]);
    }

    #[test]
    fn regexes_work_by_line_and_skip_empty_matches() {
        assert_eq!(found("^b.*$", REGEX, "a\r\nbè\r\nBc"), ["bè", "Bc"]);
        assert_eq!(found("a*", REGEX, "baac🦀a"), ["aa", "a"]);
        for empty in ["^", "$", "|x", r"\b"] {
            assert_eq!(found(empty, REGEX, "è a\n\n🦀"), [""; 0], "{empty}");
        }
        assert_eq!(found(r"(?-i)A", REGEX, "aA"), ["A"]);
    }

    #[test]
    fn invalid_regexes_are_explained() {
        let error = |pattern| Query::new(pattern, REGEX).unwrap_err();
        assert_eq!(error("(a"), "regex non valida: parentesi tonda non chiusa");
        assert_eq!(error("*"), "regex non valida: manca cosa ripetere");
        assert!(error("(?=a)").contains("non sono disponibili"));
        assert!(error(r"(a)\1").contains("riferimenti"));
        // Non diventa valida per via delle parentesi aggiunte.
        let whole = SearchOptions {
            whole_word: true,
            ..REGEX
        };
        assert!(Query::new("a)(b", whole).is_err());
        assert!(Query::new(&"(a{1000}){1000}".repeat(9), REGEX).is_err());
        let both = SearchOptions {
            fuzzy: true,
            ..REGEX
        };
        assert!(Query::new("a", both).is_err());
    }

    #[test]
    fn fuzzy_ignores_accents_composed_or_not() {
        let text = "perché perche\u{301} PERCHE";
        assert_eq!(
            found("perche", FUZZY, text),
            ["perché", "perche\u{301}", "PERCHE"]
        );
        assert_eq!(found("né", FUZZY, "ne"), ["ne"]);
        let case = SearchOptions {
            case_sensitive: true,
            ..FUZZY
        };
        assert_eq!(found("Cit", case, "Cìt cìt"), ["Cìt"]);
        // Con le maiuscole distinte, una sbagliata è un errore come gli altri.
        assert_eq!(found("Citta", case, "città cittá cita"), ["città", "cittá"]);
        assert_eq!(found("한국", FUZZY, "대한국"), ["한국"]);
        assert_eq!(found("🦀a", FUZZY, "🦀à"), ["🦀à"]);
        assert!(Query::new("\u{301}", FUZZY).unwrap().is_none());
    }

    #[test]
    fn fuzzy_allows_errors_by_length_on_whole_parts() {
        // Fino a 3 caratteri nessun errore, fino a 7 uno, poi due.
        assert_eq!(found("abc", FUZZY, "abd abcd"), ["abc"]);
        assert_eq!(
            found("casa", FUZZY, "cassa csa caas cosi"),
            ["cassa", "csa", "caas"]
        );
        assert_eq!(
            found("funzione", FUZZY, "funzoine funzoni fuzoni"),
            ["funzoine", "funzoni"]
        );
        // Con errori solo parti intere, senza errori ovunque.
        assert_eq!(found("test", FUZZY, "questa contestare"), ["test"]);
        assert_eq!(
            found("totale", FUZZY, "calcolaTotlae calcola_totae totaleX"),
            ["Totlae", "totae", "totale"]
        );
        // Le parole vicine non entrano se c'è di meglio.
        assert_eq!(found("funzione", FUZZY, "e aFunzoine b"), ["Funzoine"]);
        assert_eq!(
            found("due parole", FUZZY, "le deu parloe\ndue\nparole"),
            ["deu parloe"]
        );
        let whole = SearchOptions {
            whole_word: true,
            ..FUZZY
        };
        assert_eq!(
            found("casa", whole, "casale cassa la_casa casà"),
            ["cassa", "casà"]
        );
    }

    #[test]
    fn limits_are_declared_only_when_something_is_left_out() {
        for options in [PLAIN, FUZZY] {
            let query = query("a", options);
            let found = |limit| query.find("a a\na", limit, &|| false);
            assert!(!found(3).truncated);
            assert_eq!((found(2).ranges.len(), found(2).truncated), (2, true));
            assert!(found(0).truncated);
            assert!(query.find("a", 9, &|| true).ranges.is_empty());
        }
    }

    #[test]
    fn selected_text_finds_itself_with_regexes_too() {
        let text = "f(x) * [a]$";
        for options in [PLAIN, REGEX] {
            assert_eq!(found(&literal(text, options), options, text), [text]);
        }
    }

    #[test]
    fn replacement_uses_groups_only_with_regexes() {
        assert_eq!(replaced("a", PLAIN, "a-A", "$1$$"), "$1$$-$1$$");
        let dates = r"(\d+)-(?<mese>\d+)";
        assert_eq!(
            replaced(dates, REGEX, "10-02 3-4", "${mese}/$1 $$ $x"),
            "02/10 $ $x 4/3 $ $x"
        );
        // Il testo dopo il numero non fa parte del nome del gruppo.
        assert_eq!(replaced("(b)", REGEX, "abc", "$1_$12"), "ab_b2c");
        assert_eq!(replaced("(x)?b", REGEX, "ab", "[$1]"), "a[]");
        let query = query("(a)", REGEX);
        assert!(query.replacement("$2").is_err());
        assert!(query.replacement("${no}").is_err());
        assert!(query.replacement("${1").is_ok());
        assert!(
            query
                .edit("ba", 0..1, &query.replacement("").unwrap())
                .is_none()
        );
    }

    #[test]
    fn replacement_never_loops() {
        assert_eq!(replaced("a", PLAIN, "aa", "aaa"), "aaaaaa");
        assert_eq!(replaced("a", PLAIN, "banana", ""), "bnn");
        assert_eq!(replaced("x*", REGEX, "axb", "-"), "a-b");
        assert_eq!(replaced("^", REGEX, "a\nb", "-"), "a\nb");
        assert_eq!(replaced("perche", FUZZY, "perché pecrhe", "$1"), "$1 $1");
    }
}
