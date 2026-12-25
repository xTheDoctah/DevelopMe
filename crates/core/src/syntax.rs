//! Evidenziazione della sintassi: divide una riga in parti da colorare.
//!
//! Riconosce la forma delle parole, non il loro significato. Lavora una riga alla
//! volta: lo [`State`] dice con cosa ripartire in quella dopo.

use std::{ops::Range, path::Path};

/// Oltre, la riga resta di un solo colore: di solito è un file generato.
const LONGEST_LINE: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Keyword,
    String,
    Number,
    Comment,
    Function,
    /// Costanti, chiavi dei file di dati, variabili della shell.
    Constant,
    /// Annotazioni, attributi e decoratori.
    Annotation,
    /// Righe di un confronto.
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// In byte, dall'inizio della riga.
    pub range: Range<usize>,
    pub kind: TokenKind,
}

/// Cosa è rimasto aperto alla fine di una riga.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Normal,
    /// Commento a blocco, con quanti livelli sono aperti.
    Comment(u16),
    /// Posizione della regola in [`Language::strings`].
    String(u8),
    /// Stringa grezza di Rust, con il numero di `#`.
    RawString(u8),
    /// Dentro un tag di HTML o XML.
    Tag,
    /// Blocco di codice di Markdown.
    Fence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Rust,
    /// Le funzioni si colorano anche dove sono chiamate.
    Script,
    /// Le funzioni si colorano solo dove sono dichiarate, con il tipo davanti.
    Typed,
    Python,
    Shell,
    Css,
    /// JSON, TOML, YAML: contano le chiavi.
    Data,
    Sql,
    Markup,
    Markdown,
    Diff,
}

#[derive(Debug)]
struct Quote {
    delimiter: &'static str,
    escapes: bool,
    multiline: bool,
}

const fn quote(delimiter: &'static str) -> Quote {
    Quote {
        delimiter,
        escapes: true,
        multiline: false,
    }
}

const fn long_quote(delimiter: &'static str) -> Quote {
    Quote {
        delimiter,
        escapes: true,
        multiline: true,
    }
}

const fn plain_quote(delimiter: &'static str, multiline: bool) -> Quote {
    Quote {
        delimiter,
        escapes: false,
        multiline,
    }
}

#[derive(Debug)]
pub struct Language {
    family: Family,
    extensions: &'static [&'static str],
    keywords: &'static str,
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    /// I delimitatori più lunghi per primi.
    strings: &'static [Quote],
}

const C_BLOCK: Option<(&str, &str)> = Some(("/*", "*/"));
const QUOTES: &[Quote] = &[quote("\""), quote("'")];
const TEXT_BLOCK_QUOTES: &[Quote] = &[long_quote("\"\"\""), quote("\""), quote("'")];

const LANGUAGES: &[Language] = &[
    Language {
        family: Family::Rust,
        extensions: &["rs"],
        keywords: "as async await break const continue crate dyn else enum extern false fn for if \
            impl in let loop match mod move mut pub ref return self Self static struct super \
            trait true type union unsafe use where while bool char f32 f64 i8 i16 i32 i64 i128 \
            isize str u8 u16 u32 u64 u128 usize",
        line_comments: &["//"],
        block_comment: C_BLOCK,
        strings: &[long_quote("\"")],
    },
    Language {
        family: Family::Script,
        extensions: &["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts"],
        keywords: "abstract any as async await boolean break case catch class const continue \
            debugger declare default delete do else enum export extends false finally for from \
            function get if implements import in instanceof interface keyof let namespace never \
            new null number of private protected public readonly return satisfies set static \
            string super switch symbol this throw true try type typeof undefined unknown var \
            void while with yield",
        line_comments: &["//"],
        block_comment: C_BLOCK,
        strings: &[long_quote("`"), quote("\""), quote("'")],
    },
    Language {
        family: Family::Script,
        extensions: &["go"],
        keywords: "any bool break byte case chan const continue default defer else error \
            fallthrough false float32 float64 for func go goto if import int int8 int16 int32 \
            int64 interface iota map nil package range return rune select string struct switch \
            true type uint uint8 uint16 uint32 uint64 var",
        line_comments: &["//"],
        block_comment: C_BLOCK,
        strings: &[plain_quote("`", true), quote("\""), quote("'")],
    },
    Language {
        family: Family::Script,
        extensions: &["swift"],
        keywords: "actor as associatedtype async await break case catch class continue default \
            defer deinit do else enum extension false fileprivate for func guard if import in \
            init inout internal is lazy let mutating nil open override private protocol public \
            repeat required rethrows return self Self some static struct subscript super switch \
            throw throws true try typealias var weak where while",
        line_comments: &["//"],
        block_comment: C_BLOCK,
        strings: TEXT_BLOCK_QUOTES,
    },
    Language {
        family: Family::Typed,
        extensions: &["java"],
        keywords: "abstract assert boolean break byte case catch char class const continue \
            default do double else enum extends false final finally float for goto if implements \
            import instanceof int interface long native new null package permits private \
            protected public record return sealed short static strictfp super switch \
            synchronized this throw throws transient true try var void volatile while yield",
        line_comments: &["//"],
        block_comment: C_BLOCK,
        strings: TEXT_BLOCK_QUOTES,
    },
    Language {
        family: Family::Typed,
        extensions: &["kt", "kts", "gradle", "groovy", "scala"],
        keywords: "abstract actual as break by case catch class companion const constructor \
            continue crossinline data def do else enum expect extends external false final \
            finally for fun given if implicit import in infix init inline inner interface \
            internal is lateinit lazy match new noinline null object open operator out override \
            package private protected public reified return sealed super suspend tailrec this \
            throw trait true try type typealias val var vararg when where while with yield",
        line_comments: &["//"],
        block_comment: C_BLOCK,
        strings: TEXT_BLOCK_QUOTES,
    },
    Language {
        family: Family::Typed,
        extensions: &["c", "h", "cc", "cpp", "hpp", "cxx"],
        keywords: "alignas alignof auto bool break case catch char class concept const consteval \
            constexpr const_cast continue co_await co_return co_yield decltype default delete do \
            double dynamic_cast else enum explicit export extern false final float for friend \
            goto if inline int long mutable namespace new noexcept nullptr operator override \
            private protected public register reinterpret_cast requires return short signed \
            sizeof static static_assert static_cast struct switch template this throw true try \
            typedef typename union unsigned using virtual void volatile while",
        line_comments: &["//"],
        block_comment: C_BLOCK,
        strings: QUOTES,
    },
    Language {
        family: Family::Typed,
        extensions: &["cs"],
        keywords: "abstract as async await base bool break byte case catch char checked class \
            const continue decimal default delegate do double else enum event explicit extern \
            false finally fixed float for foreach get goto if implicit in init int interface \
            internal is lock long namespace new null object operator out override params private \
            protected public readonly record ref return sealed set short sizeof static string \
            struct switch this throw true try typeof uint ulong unchecked unsafe ushort using \
            var virtual void volatile when where while yield",
        line_comments: &["//"],
        block_comment: C_BLOCK,
        strings: TEXT_BLOCK_QUOTES,
    },
    Language {
        family: Family::Typed,
        extensions: &["dart"],
        keywords: "abstract as assert async await bool break case catch class const continue \
            covariant default deferred do double dynamic else enum export extends extension \
            external factory false final finally for get if implements import in int interface is \
            late library mixin new null on operator part required rethrow return sealed set \
            static super switch sync this throw true try typedef var void when while with yield",
        line_comments: &["//"],
        block_comment: C_BLOCK,
        strings: &[
            long_quote("\"\"\""),
            long_quote("'''"),
            quote("\""),
            quote("'"),
        ],
    },
    Language {
        family: Family::Script,
        extensions: &["php"],
        keywords: "abstract array as bool break callable case catch class clone const continue \
            declare default do echo else elseif empty enum extends false final finally float fn \
            for foreach function global goto if implements include include_once instanceof \
            insteadof int interface isset list match mixed namespace new null object print \
            private protected public readonly require require_once return self static string \
            switch this throw trait true try unset use var void while yield",
        line_comments: &["//", "#"],
        block_comment: C_BLOCK,
        strings: &[long_quote("\""), long_quote("'")],
    },
    Language {
        family: Family::Python,
        extensions: &["py", "pyi"],
        keywords: "False None True and as assert async await break case class continue def del \
            elif else except finally for from global if import in is lambda match nonlocal not \
            or pass raise return self try while with yield",
        line_comments: &["#"],
        block_comment: None,
        strings: &[
            long_quote("\"\"\""),
            long_quote("'''"),
            quote("\""),
            quote("'"),
        ],
    },
    Language {
        family: Family::Python,
        extensions: &["rb"],
        keywords: "alias and begin break case class def defined? do else elsif end ensure false \
            for if in module next nil not or raise redo require require_relative rescue retry \
            return self super then true undef unless until when while yield",
        line_comments: &["#"],
        block_comment: None,
        strings: QUOTES,
    },
    Language {
        family: Family::Shell,
        extensions: &["sh", "bash", "zsh", "fish"],
        keywords: "alias break case continue declare do done elif else esac eval exec exit \
            export fi for function if in local read readonly return select set shift source \
            then trap unset until while",
        line_comments: &["#"],
        block_comment: None,
        strings: &[long_quote("\""), plain_quote("'", true)],
    },
    Language {
        family: Family::Shell,
        extensions: &["dockerfile"],
        keywords: "ADD ARG AS CMD COPY ENTRYPOINT ENV EXPOSE FROM HEALTHCHECK LABEL ONBUILD RUN \
            SHELL STOPSIGNAL USER VOLUME WORKDIR",
        line_comments: &["#"],
        block_comment: None,
        strings: QUOTES,
    },
    Language {
        family: Family::Css,
        extensions: &["css"],
        keywords: "",
        line_comments: &[],
        block_comment: C_BLOCK,
        strings: QUOTES,
    },
    Language {
        family: Family::Css,
        extensions: &["scss", "less"],
        keywords: "",
        line_comments: &["//"],
        block_comment: C_BLOCK,
        strings: QUOTES,
    },
    Language {
        family: Family::Data,
        extensions: &["json", "jsonc"],
        keywords: "true false null",
        line_comments: &["//"],
        block_comment: C_BLOCK,
        strings: &[quote("\"")],
    },
    Language {
        family: Family::Data,
        extensions: &["toml", "lock"],
        keywords: "true false",
        line_comments: &["#"],
        block_comment: None,
        strings: &[
            long_quote("\"\"\""),
            plain_quote("'''", true),
            quote("\""),
            plain_quote("'", false),
        ],
    },
    Language {
        family: Family::Data,
        extensions: &["yaml", "yml"],
        keywords: "true false null",
        line_comments: &["#"],
        block_comment: None,
        strings: &[quote("\""), plain_quote("'", false)],
    },
    Language {
        family: Family::Sql,
        extensions: &["sql"],
        keywords: "add all alter and as asc begin between bigint boolean by cascade case check \
            column commit constraint create cross default delete desc distinct drop else end \
            exists false foreign from full group having if in index inner insert int integer \
            into is join key left like limit not null numeric offset on or order outer primary \
            references returning right rollback select set table text then timestamp trigger \
            true union unique update using values varchar view when where with",
        line_comments: &["--"],
        block_comment: C_BLOCK,
        strings: &[plain_quote("'", true), plain_quote("\"", false)],
    },
    Language {
        family: Family::Markup,
        extensions: &["html", "htm", "xml", "svg", "vue", "svelte"],
        keywords: "",
        line_comments: &[],
        block_comment: Some(("<!--", "-->")),
        strings: &[plain_quote("\"", true), plain_quote("'", true)],
    },
    Language {
        family: Family::Markdown,
        extensions: &["md", "markdown"],
        keywords: "",
        line_comments: &[],
        block_comment: None,
        strings: &[],
    },
    Language {
        family: Family::Diff,
        extensions: &["diff", "patch"],
        keywords: "",
        line_comments: &[],
        block_comment: None,
        strings: &[],
    },
];

/// Parole dopo le quali un nome con la parentesi è una dichiarazione.
const DECLARES: [&str; 5] = ["fn", "def", "function", "fun", "func"];
/// Tipi che sono anche parole chiave: `int somma(` dichiara, `return somma(` no.
const PRIMITIVES: [&str; 14] = [
    "void", "int", "long", "short", "byte", "char", "float", "double", "bool", "boolean", "string",
    "unsigned", "auto", "object",
];

impl Language {
    pub fn of(path: &Path) -> Option<&'static Self> {
        let name = path.file_name()?.to_str()?.to_lowercase();
        let extension = match name.as_str() {
            "dockerfile" | "containerfile" => "dockerfile",
            "pipfile" => "toml",
            ".devme" => "json",
            ".bashrc" | ".zshrc" | ".profile" | ".bash_profile" => "sh",
            _ => name.rsplit_once('.')?.1,
        };
        LANGUAGES
            .iter()
            .find(|language| language.extensions.contains(&extension))
    }

    pub fn keywords(&self) -> impl Iterator<Item = &'static str> {
        self.keywords.split_whitespace()
    }

    /// Le parti colorate di una riga, in ordine, e lo stato con cui inizia la prossima.
    pub fn highlight(&self, line: &str, state: State) -> (Vec<Token>, State) {
        if line.len() > LONGEST_LINE {
            return (Vec::new(), state);
        }
        let mut lexer = Lexer {
            language: self,
            line,
            at: 0,
            tokens: Vec::new(),
            previous: "",
        };
        let state = match self.family {
            Family::Markdown => lexer.markdown(state),
            Family::Diff => lexer.diff(),
            _ => lexer.code(state),
        };
        (lexer.tokens, state)
    }

    fn is_keyword(&self, word: &str) -> bool {
        let lower;
        let word = match self.family {
            Family::Sql => {
                lower = word.to_lowercase();
                &lower
            }
            _ => word,
        };
        self.keywords
            .split_ascii_whitespace()
            .any(|keyword| keyword == word)
    }
}

struct Lexer<'a> {
    language: &'a Language,
    line: &'a str,
    at: usize,
    tokens: Vec<Token>,
    /// L'ultima parola o l'ultimo segno, spazi esclusi.
    previous: &'a str,
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

impl<'a> Lexer<'a> {
    fn rest(&self) -> &'a str {
        &self.line[self.at..]
    }

    /// Colora da `start` alla posizione attuale.
    fn push(&mut self, start: usize, kind: TokenKind) {
        if start < self.at {
            self.tokens.push(Token {
                range: start..self.at,
                kind,
            });
            self.previous = &self.line[start..self.at];
        }
    }

    /// Avanza finché i caratteri soddisfano la condizione.
    fn skip_while(&mut self, accept: impl Fn(char) -> bool) {
        let rest = self.rest();
        self.at += rest.find(|ch| !accept(ch)).unwrap_or(rest.len());
    }

    /// Vero se da qui a inizio riga ci sono solo spazi.
    fn at_line_start(&self) -> bool {
        self.line[..self.at].trim().is_empty()
    }

    fn after_space(&self) -> bool {
        self.line[..self.at]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace)
    }

    fn code(&mut self, state: State) -> State {
        let family = self.language.family;
        let mut in_tag = false;
        let open = match state {
            State::Comment(depth) => self.comment(0, depth),
            State::String(rule) => {
                // Gli attributi di un tag possono andare a capo.
                in_tag = family == Family::Markup;
                self.string(0, rule)
            }
            State::RawString(hashes) => self.raw_string(0, hashes),
            State::Tag => {
                in_tag = true;
                State::Normal
            }
            State::Normal | State::Fence => State::Normal,
        };
        if open != State::Normal {
            return open;
        }
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_whitespace() {
                self.at += ch.len_utf8();
                continue;
            }
            if let Some((start, _)) = self.language.block_comment
                && self.rest().starts_with(start)
            {
                let from = self.at;
                self.at += start.len();
                match self.comment(from, 1) {
                    State::Normal => continue,
                    open => return open,
                }
            }
            if self.starts_line_comment() {
                let start = self.at;
                self.at = self.line.len();
                self.push(start, TokenKind::Comment);
                break;
            }
            let open = match family {
                Family::Markup => self.markup(ch, &mut in_tag),
                _ => self.token(ch),
            };
            if open != State::Normal {
                return open;
            }
        }
        if in_tag { State::Tag } else { State::Normal }
    }

    fn starts_line_comment(&self) -> bool {
        let found = self
            .language
            .line_comments
            .iter()
            .any(|start| self.rest().starts_with(start));
        // In shell e YAML `a#b` è una parola sola; in PHP `#[` apre un attributo.
        found
            && (!self.rest().starts_with('#')
                || (self.after_space() && !self.rest().starts_with("#["))
                || self.language.family == Family::Python)
    }

    /// Una parte di codice. Restituisce cosa resta aperto a fine riga.
    fn token(&mut self, ch: char) -> State {
        let family = self.language.family;
        let start = self.at;
        if family == Family::Rust
            && let Some(state) = self.rust(ch)
        {
            return state;
        }
        if let Some(rule) = self.quote_here() {
            // In YAML un apostrofo dentro una parola non apre una stringa.
            if family == Family::Data && self.line[..start].ends_with(is_word) {
                self.at += ch.len_utf8();
                return State::Normal;
            }
            self.at += self.language.strings[rule].delimiter.len();
            let state = self.string(start, rule as u8);
            if family == Family::Data
                && state == State::Normal
                && self.is_key_end()
                && let Some(token) = self.tokens.last_mut()
            {
                token.kind = TokenKind::Constant;
            }
            return state;
        }
        if ch.is_ascii_digit() {
            self.number();
            return State::Normal;
        }
        if is_word(ch) || (ch == '-' && family == Family::Css) {
            self.word(start);
            return State::Normal;
        }
        match (family, ch) {
            (Family::Shell, '$') => self.variable(start),
            (Family::Script, '$') => {
                self.at += 1;
                self.skip_while(|ch| is_word(ch) || ch == '$');
                self.previous = &self.line[start..self.at];
                if self.language.extensions == ["php"] {
                    self.push(start, TokenKind::Constant);
                } else if self.rest().starts_with('(') {
                    self.push(start, TokenKind::Function);
                }
            }
            (Family::Script, '/') if self.starts_regex() => self.regex(start),
            (Family::Css, '#' | '.') | (Family::Css, '@') => {
                self.at += 1;
                self.skip_while(|ch| is_word(ch) || ch == '-');
                // `#fff` è un colore, `#menu` un selettore: conta se segue `:`.
                let kind = match ch {
                    '@' => TokenKind::Keyword,
                    '#' if self.line[..start].contains(':') => TokenKind::Number,
                    _ => TokenKind::Annotation,
                };
                self.push(start, kind);
            }
            (Family::Data, '[') if self.at_line_start() && self.is_toml() => {
                // Sezioni di TOML. In un array su più righe non si chiude a fine riga.
                let line = self.line[start..]
                    .split('#')
                    .next()
                    .unwrap_or("")
                    .trim_end();
                let is_name = |ch: char| is_word(ch) || "[]-.*/:@+\"' ".contains(ch);
                if line.ends_with(']') && line.len() > 2 && line.chars().all(is_name) {
                    self.at += line.len();
                    self.push(start, TokenKind::Keyword);
                } else {
                    self.at += 1;
                }
            }
            (Family::Typed, '#') if self.at_line_start() => {
                self.at += 1;
                self.skip_while(char::is_whitespace);
                self.skip_while(is_word);
                self.push(start, TokenKind::Annotation);
            }
            (Family::Typed | Family::Script | Family::Python, '@') => {
                self.at += 1;
                self.skip_while(|ch| is_word(ch) || ch == '.');
                self.push(start, TokenKind::Annotation);
            }
            _ => {
                self.at += ch.len_utf8();
                self.previous = &self.line[start..self.at];
            }
        }
        State::Normal
    }

    fn is_toml(&self) -> bool {
        self.language.extensions.contains(&"toml")
    }

    /// La regola della stringa che inizia qui.
    fn quote_here(&self) -> Option<usize> {
        self.language
            .strings
            .iter()
            .position(|quote| self.rest().starts_with(quote.delimiter))
    }

    fn is_key_end(&self) -> bool {
        let rest = self.rest();
        if self.is_toml() {
            return rest.trim_start().starts_with('=');
        }
        // In YAML `http://` non è una chiave: dopo i due punti serve uno spazio.
        rest.trim_start().strip_prefix(':').is_some_and(|after| {
            after.is_empty()
                || after.starts_with(char::is_whitespace)
                || self.language.block_comment.is_some()
        })
    }

    fn number(&mut self) {
        let start = self.at;
        loop {
            self.skip_while(is_word);
            let mut rest = self.rest().chars();
            // `1.5` è un numero, `0..10` un intervallo.
            if rest.next() == Some('.') && rest.next().is_some_and(|ch| ch.is_ascii_digit()) {
                self.at += 1;
            } else {
                break;
            }
        }
        if self.language.family == Family::Css && self.rest().starts_with('%') {
            self.at += 1;
        }
        self.push(start, TokenKind::Number);
    }

    fn word(&mut self, start: usize) {
        let family = self.language.family;
        let dashes = matches!(family, Family::Css | Family::Data | Family::Shell);
        self.skip_while(|ch| {
            is_word(ch) || (dashes && ch == '-') || (ch == '$' && family == Family::Script)
        });
        let word = &self.line[start..self.at];
        let rest = self.rest();
        let previous = self.previous;

        // Prefissi delle stringhe: f"", r"", b""...
        let prefixed = family == Family::Python && word.len() <= 2 && self.quote_here().is_some();
        if prefixed && word.chars().all(|ch| "rRbBfFuUtT".contains(ch)) {
            self.push(start, TokenKind::String);
            return;
        }

        let called = rest.starts_with('(');
        let declared = DECLARES.contains(&previous);
        let kind = match family {
            Family::Data if self.is_key_end() => Some(TokenKind::Constant),
            Family::Css => {
                let property = rest
                    .trim_start()
                    .strip_prefix(':')
                    .is_some_and(|value| value.starts_with(' ') || value.contains(';'));
                match () {
                    _ if property => Some(TokenKind::Constant),
                    _ if called => Some(TokenKind::Function),
                    _ => None,
                }
            }
            _ if self.language.is_keyword(word) && previous != "." => Some(TokenKind::Keyword),
            _ if declared => Some(TokenKind::Function),
            Family::Rust if rest.starts_with('!') && !rest.starts_with("!=") => {
                self.at += 1;
                Some(TokenKind::Function)
            }
            Family::Rust if called || rest.starts_with("::<") => {
                // `Some(` e `Colore(` sono tipi, non funzioni.
                (!word.starts_with(char::is_uppercase)).then_some(TokenKind::Function)
            }
            Family::Script if called => Some(TokenKind::Function),
            Family::Shell if rest.starts_with("()") => Some(TokenKind::Function),
            Family::Typed
                if called
                    && (PRIMITIVES.contains(&previous)
                        || [">", "]"].contains(&previous)
                        || (previous.starts_with(is_word)
                            && !self.language.is_keyword(previous))) =>
            {
                Some(TokenKind::Function)
            }
            Family::Rust | Family::Script | Family::Typed | Family::Python
                if word.len() > 1
                    && word.starts_with(char::is_uppercase)
                    && !word.contains(char::is_lowercase) =>
            {
                Some(TokenKind::Constant)
            }
            _ => None,
        };
        match kind {
            Some(kind) => self.push(start, kind),
            None => self.previous = word,
        }
    }

    /// Stringhe grezze, caratteri, durate e attributi di Rust.
    fn rust(&mut self, ch: char) -> Option<State> {
        let start = self.at;
        let rest = self.rest();
        match ch {
            '\'' => {
                let mut chars = rest[1..].chars();
                let first = chars.next()?;
                if first == '\\' {
                    // Salta il carattere protetto, che può essere un apice.
                    let skipped = 2 + chars.next().map_or(0, char::len_utf8);
                    let end = rest[skipped..].find('\'').map(|end| skipped + end + 1);
                    self.at += end.unwrap_or(rest.len());
                    self.push(start, TokenKind::String);
                } else if chars.next() == Some('\'') {
                    self.at += first.len_utf8() + 2;
                    self.push(start, TokenKind::String);
                } else {
                    self.at += 1;
                    self.skip_while(is_word);
                    self.push(start, TokenKind::Annotation);
                }
                Some(State::Normal)
            }
            '#' if rest.starts_with("#[") || rest.starts_with("#![") => {
                let mut depth = 0;
                let mut end = rest.len();
                for (index, ch) in rest.char_indices() {
                    match ch {
                        '[' => depth += 1,
                        ']' => depth -= 1,
                        _ => continue,
                    }
                    if depth == 0 {
                        end = index + 1;
                        break;
                    }
                }
                self.at += end;
                self.push(start, TokenKind::Annotation);
                Some(State::Normal)
            }
            'r' | 'b' | 'c' => {
                let prefix = rest.find(|ch| !matches!(ch, 'r' | 'b' | 'c'))?;
                if prefix > 2 {
                    return None;
                }
                let after = &rest[prefix..];
                if rest[..prefix].contains('r') {
                    let hashes = after.find(|ch| ch != '#')?;
                    if !after[hashes..].starts_with('"') {
                        return None;
                    }
                    self.at += prefix + hashes + 1;
                    return Some(self.raw_string(start, u8::try_from(hashes).ok()?));
                }
                if after.starts_with('"') {
                    self.at += prefix + 1;
                    return Some(self.string(start, 0));
                }
                None
            }
            _ => None,
        }
    }

    fn raw_string(&mut self, start: usize, hashes: u8) -> State {
        let end = format!("\"{}", "#".repeat(hashes.into()));
        let found = self.rest().find(&end);
        self.at = found.map_or(self.line.len(), |index| self.at + index + end.len());
        self.push(start, TokenKind::String);
        match found {
            Some(_) => State::Normal,
            None => State::RawString(hashes),
        }
    }

    /// Il resto di una stringa già aperta.
    fn string(&mut self, start: usize, rule: u8) -> State {
        let quote = &self.language.strings[usize::from(rule)];
        let mut closed = false;
        while let Some(ch) = self.rest().chars().next() {
            if self.rest().starts_with(quote.delimiter) {
                self.at += quote.delimiter.len();
                closed = true;
                break;
            }
            self.at += ch.len_utf8();
            if ch == '\\'
                && quote.escapes
                && let Some(escaped) = self.rest().chars().next()
            {
                self.at += escaped.len_utf8();
            }
        }
        self.push(start, TokenKind::String);
        if closed || !quote.multiline {
            State::Normal
        } else {
            State::String(rule)
        }
    }

    /// Il resto di un commento a blocco. In Rust i commenti si annidano.
    fn comment(&mut self, start: usize, mut depth: u16) -> State {
        let Some((open, close)) = self.language.block_comment else {
            return State::Normal;
        };
        while depth > 0 {
            let rest = self.rest();
            let Some(end) = rest.find(close) else {
                if self.language.family == Family::Rust {
                    depth = depth.saturating_add(rest.matches(open).count() as u16);
                }
                self.at = self.line.len();
                self.push(start, TokenKind::Comment);
                return State::Comment(depth);
            };
            if self.language.family == Family::Rust
                && let Some(nested) = rest[..end].find(open)
            {
                depth = depth.saturating_add(1);
                self.at += nested + open.len();
                continue;
            }
            self.at += end + close.len();
            depth -= 1;
        }
        self.push(start, TokenKind::Comment);
        State::Normal
    }

    /// `$nome`, `${...}` e le variabili speciali della shell.
    fn variable(&mut self, start: usize) {
        self.at += 1;
        let rest = self.rest();
        if rest.starts_with('{') {
            self.at += rest.find('}').map_or(rest.len(), |end| end + 1);
        } else if rest.starts_with(is_word) {
            self.skip_while(is_word);
        } else if rest.starts_with(['?', '#', '@', '*', '!', '$', '-']) {
            self.at += 1;
        } else {
            return;
        }
        self.push(start, TokenKind::Constant);
    }

    /// Dopo un valore `/` divide; dopo un segno o a inizio riga apre un'espressione regolare.
    fn starts_regex(&self) -> bool {
        self.language.extensions.contains(&"js")
            && (self.previous.is_empty()
                || self.previous == "return"
                || self
                    .previous
                    .ends_with(['(', ',', '=', ':', '[', '!', '&', '|', '?', '{', '}', ';']))
    }

    fn regex(&mut self, start: usize) {
        let mut in_class = false;
        let mut escaped = false;
        for (index, ch) in self.rest().char_indices().skip(1) {
            match ch {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '[' => in_class = true,
                ']' => in_class = false,
                '/' if !in_class => {
                    self.at += index + 1;
                    self.skip_while(char::is_alphabetic);
                    self.push(start, TokenKind::String);
                    return;
                }
                _ => {}
            }
        }
        self.at += 1;
    }

    fn markup(&mut self, ch: char, in_tag: &mut bool) -> State {
        let start = self.at;
        if !*in_tag {
            match ch {
                '<' => {
                    self.at += 1;
                    self.skip_while(|ch| matches!(ch, '/' | '!' | '?'));
                    self.skip_while(|ch| is_word(ch) || matches!(ch, '-' | ':' | '.'));
                    if self.line[start..self.at].ends_with(is_word) {
                        *in_tag = true;
                        self.push(start, TokenKind::Keyword);
                    }
                }
                '&' => {
                    self.at += 1;
                    self.skip_while(|ch| is_word(ch) || ch == '#');
                    if self.rest().starts_with(';') {
                        self.at += 1;
                        self.push(start, TokenKind::Number);
                    }
                }
                _ => self.skip_while(|ch| !matches!(ch, '<' | '&')),
            }
            return State::Normal;
        }
        if let Some(rule) = self.quote_here() {
            self.at += 1;
            return self.string(start, rule as u8);
        }
        if ch == '>' || self.rest().starts_with("/>") || self.rest().starts_with("?>") {
            self.at += if ch == '>' { 1 } else { 2 };
            self.push(start, TokenKind::Keyword);
            *in_tag = false;
        } else {
            self.at += ch.len_utf8();
            self.skip_while(|ch| !ch.is_whitespace() && !"=>/\"'".contains(ch));
            if ch != '=' && ch != '/' {
                self.push(start, TokenKind::Annotation);
            }
        }
        State::Normal
    }

    fn diff(&mut self) -> State {
        let starts = |prefixes: &[&str]| prefixes.iter().any(|start| self.line.starts_with(start));
        let kind = if starts(&["+++ ", "--- ", "diff ", "index "]) {
            TokenKind::Comment
        } else if starts(&["@@"]) {
            TokenKind::Function
        } else if starts(&["+"]) {
            TokenKind::Added
        } else if starts(&["-"]) {
            TokenKind::Removed
        } else {
            return State::Normal;
        };
        self.at = self.line.len();
        self.push(0, kind);
        State::Normal
    }

    fn markdown(&mut self, state: State) -> State {
        let trimmed = self.line.trim_start();
        let indent = self.line.len() - trimmed.len();
        let fence = trimmed.starts_with("```") || trimmed.starts_with("~~~");
        let whole = match trimmed {
            _ if fence || state == State::Fence => Some(TokenKind::String),
            _ if trimmed.starts_with('>') => Some(TokenKind::Comment),
            _ if trimmed.trim_start_matches('#').starts_with(' ') && trimmed.starts_with('#') => {
                Some(TokenKind::Keyword)
            }
            _ => None,
        };
        if let Some(kind) = whole {
            self.at = self.line.len();
            self.push(0, kind);
            return match fence != (state == State::Fence) {
                true => State::Fence,
                false => State::Normal,
            };
        }
        self.at = indent;
        if ["- ", "* ", "+ "]
            .iter()
            .any(|item| trimmed.starts_with(item))
        {
            self.at += 1;
            self.push(indent, TokenKind::Keyword);
        }
        while let Some(offset) = self.rest().find(['`', '[']) {
            let start = self.at + offset;
            self.at = start + 1;
            if self.line[start..].starts_with('`') {
                let Some(end) = self.rest().find('`') else {
                    continue;
                };
                self.at += end + 1;
                self.push(start, TokenKind::String);
            } else if let Some(middle) = self.rest().find("](")
                && let Some(end) = self.rest()[middle..].find(')')
            {
                self.at += middle + end + 1;
                self.push(start, TokenKind::Function);
            }
        }
        State::Normal
    }
}

#[cfg(test)]
mod tests {
    use super::{TokenKind::*, *};

    /// Le parti colorate di un testo su più righe.
    fn tokens(name: &str, text: &str) -> Vec<(std::string::String, TokenKind)> {
        let language = Language::of(Path::new(name)).unwrap();
        let mut state = State::Normal;
        let mut found = Vec::new();
        for line in text.lines() {
            let (tokens, next) = language.highlight(line, state);
            state = next;
            found.extend(
                tokens
                    .into_iter()
                    .map(|token| (line[token.range].to_owned(), token.kind)),
            );
        }
        found
    }

    fn check(name: &str, text: &str, expected: &[(&str, TokenKind)]) {
        let found = tokens(name, text);
        let found: Vec<_> = found.iter().map(|(text, kind)| (&**text, *kind)).collect();
        assert_eq!(found, expected, "{text}");
    }

    #[test]
    fn rust_lifetimes_chars_raw_strings_and_nested_comments() {
        check(
            "a.rs",
            "#[test] fn è<'a>(x: &'a str) { '\\''; 'è'; MAX; vec![0..1_0u8, 1.5] }",
            &[
                ("#[test]", Annotation),
                ("fn", Keyword),
                ("è", Function),
                ("'a", Annotation),
                ("'a", Annotation),
                ("str", Keyword),
                ("'\\''", String),
                ("'è'", String),
                ("MAX", Constant),
                ("vec!", Function),
                ("0", Number),
                ("1_0u8", Number),
                ("1.5", Number),
            ],
        );
        check(
            "a.rs",
            "br#\"a\" // no\nb\"#; /* a /* b */ c\nd */ Some(run()) a != b",
            &[
                ("br#\"a\" // no", String),
                ("b\"#", String),
                ("/* a /* b */ c", Comment),
                ("d */", Comment),
                ("run", Function),
            ],
        );
    }

    #[test]
    fn typed_languages_color_declarations_not_calls() {
        check(
            "A.java",
            "@Override public int somma(List<A> a) { return conta(a); }",
            &[
                ("@Override", Annotation),
                ("public", Keyword),
                ("int", Keyword),
                ("somma", Function),
                ("return", Keyword),
            ],
        );
    }

    #[test]
    fn javascript_regex_division_and_templates() {
        check(
            "a.ts",
            "x = /[/'\"]\\/`/g; y = a / b / 2; `uno\ndue ${x}` // fine",
            &[
                ("/[/'\"]\\/`/g", String),
                ("2", Number),
                ("`uno", String),
                ("due ${x}`", String),
                ("// fine", Comment),
            ],
        );
    }

    #[test]
    fn python_long_strings_and_prefixes() {
        check(
            "a.py",
            "def f(): return f'{x}'\n\"\"\"uno\n'due' # no\"\"\"",
            &[
                ("def", Keyword),
                ("f", Function),
                ("return", Keyword),
                ("f", String),
                ("'{x}'", String),
                ("\"\"\"uno", String),
                ("'due' # no\"\"\"", String),
            ],
        );
    }

    #[test]
    fn data_files_color_keys() {
        check(
            "a.json",
            r#"{"a": "b", "c": [true, 2]}"#,
            &[
                ("\"a\"", Constant),
                ("\"b\"", String),
                ("\"c\"", Constant),
                ("true", Keyword),
                ("2", Number),
            ],
        );
        check(
            "a.toml",
            "[a.\"*\"] # c\nx-y = 'z\\'",
            &[
                ("[a.\"*\"]", Keyword),
                ("# c", Comment),
                ("x-y", Constant),
                ("'z\\'", String),
            ],
        );
        check(
            "a.yml",
            "url: http://a#b don't # c",
            &[("url", Constant), ("# c", Comment)],
        );
    }

    #[test]
    fn markup_tags_span_lines() {
        check(
            "a.html",
            "<a href=\"x\"\n  hidden>it's &amp;</a><!-- <b>\n-->",
            &[
                ("<a", Keyword),
                ("href", Annotation),
                ("\"x\"", String),
                ("hidden", Annotation),
                (">", Keyword),
                ("&amp;", Number),
                ("</a", Keyword),
                (">", Keyword),
                ("<!-- <b>", Comment),
                ("-->", Comment),
            ],
        );
    }

    #[test]
    fn shell_css_sql_and_markdown() {
        check(
            "a.sh",
            "if [ $# -gt 1 ]; then echo \"${A}\" $B; fi # c",
            &[
                ("if", Keyword),
                ("$#", Constant),
                ("1", Number),
                ("then", Keyword),
                ("\"${A}\"", String),
                ("$B", Constant),
                ("fi", Keyword),
                ("# c", Comment),
            ],
        );
        check(
            "a.css",
            ".a:hover { color: #fff; }",
            &[(".a", Annotation), ("color", Constant), ("#fff", Number)],
        );
        check(
            "a.sql",
            "SELECT 'a' -- b",
            &[("SELECT", Keyword), ("'a'", String), ("-- b", Comment)],
        );
        check(
            "a.md",
            "# T\n- `c`\n```\n# x\n```\nfine",
            &[
                ("# T", Keyword),
                ("-", Keyword),
                ("`c`", String),
                ("```", String),
                ("# x", String),
                ("```", String),
            ],
        );
    }

    #[test]
    fn diffs_color_whole_lines() {
        check(
            "a.diff",
            "--- a\n+++ b\n@@ -1 +1 @@\n x\n-let a\n+let b",
            &[
                ("--- a", Comment),
                ("+++ b", Comment),
                ("@@ -1 +1 @@", Function),
                ("-let a", Removed),
                ("+let b", Added),
            ],
        );
    }

    /// Testo a metà, come mentre si scrive: niente panico, parti ordinate e sui caratteri.
    #[test]
    fn unfinished_text_is_always_valid() {
        let text = "é'\\è \"\\ r#\"b' #[à /* `${ $ @ </è a=\"' <!-- /[ 1.é [x](é ``` & 'ù' \"\"\"";
        let ends = text.char_indices().map(|(index, _)| index);
        let ends: Vec<_> = ends.chain([text.len()]).collect();
        for language in LANGUAGES {
            for (index, start) in ends.iter().enumerate() {
                for end in &ends[index..] {
                    let line = &text[*start..*end];
                    let (_, state) = language.highlight(line, State::Normal);
                    let (tokens, _) = language.highlight(line, state);
                    let mut last = 0;
                    for token in tokens {
                        assert!(last <= token.range.start && !line[token.range.clone()].is_empty());
                        last = token.range.end;
                    }
                }
            }
        }
    }
}
