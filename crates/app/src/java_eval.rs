//! Un piccolo interprete di espressioni Java, per i valori chiesti dall'utente e per le
//! condizioni dei breakpoint.
//!
//! Capisce nomi, campi, indici, letterali e operatori. Non chiama metodi e non crea oggetti:
//! eseguire codice nella JVM ferma potrebbe bloccarla. Con le stringhe, `==` confronta il
//! contenuto e non l'identità: senza `equals` è l'unico modo di farlo.

use std::cmp::Ordering;

use crate::jdwp::Object;

/// Le parentesi annidate oltre le quali si rinuncia.
const DEEPEST: usize = 100;
const LONGEST: usize = 10_000;
/// Un'espressione diventa un albero profondo al massimo quanto le sue parti.
const MOST_TOKENS: usize = 1000;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Boolean(bool),
    Char(u16),
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    /// Una stringa scritta nell'espressione, o costruita da lei.
    Text(String),
    Object(Object),
}

/// Il punto del programma in cui si valuta.
pub trait World {
    /// Una catena di nomi, come `this.persona.nome` o `it.prova.Main.contatore`.
    fn path(&mut self, names: &[String]) -> Result<Value, String>;
    fn field(&mut self, object: Object, name: &str) -> Result<Value, String>;
    fn index(&mut self, array: Object, index: i64) -> Result<Value, String>;
    /// Il contenuto, se è una stringa.
    fn text(&mut self, object: Object) -> Result<Option<String>, String>;
    /// Il primitivo contenuto in un `Integer` e simili.
    fn unbox(&mut self, object: Object) -> Result<Option<Value>, String>;
    /// Come mostrarlo in una concatenazione.
    fn show(&mut self, object: Object) -> Result<String, String>;
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expression {
    Literal(Value),
    Path(Vec<String>),
    Field(Box<Self>, String),
    Index(Box<Self>, Box<Self>),
    Unary(char, Box<Self>),
    Binary(&'static str, Box<Self>, Box<Self>),
    Choice(Box<[Self; 3]>),
}

/// Dal meno al più stretto.
const OPERATORS: [&[&str]; 10] = [
    &["||"],
    &["&&"],
    &["|"],
    &["^"],
    &["&"],
    &["==", "!="],
    &["<=", ">=", "<", ">"],
    &["<<", ">>>", ">>"],
    &["+", "-"],
    &["*", "/", "%"],
];

// --- Lettura ---

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(String),
    Literal(Value),
    Name(String),
    Symbol(&'static str),
}

/// I più lunghi per primi. Quelli non previsti servono a spiegare l'errore.
const SYMBOLS: [&str; 37] = [
    ">>>", "->", "::", "++", "--", "+=", "-=", "*=", "/=", "%=", "||", "&&", "==", "!=", "<=",
    ">=", "<<", ">>", "|", "^", "&", "<", ">", "+", "-", "*", "/", "%", "!", "~", "(", ")", "[",
    "]", ".", "?", ":",
];

fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let mut found = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        let is_name = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '$';
        let after_dot = rest[first.len_utf8()..].starts_with(|ch: char| ch.is_ascii_digit());
        if first.is_ascii_digit() || first == '.' && after_dot {
            let hexadecimal = rest.starts_with("0x") || rest.starts_with("0X");
            let mut last = ' ';
            let end = rest.find(|ch: char| {
                let exponent = !hexadecimal && matches!(last, 'e' | 'E') && matches!(ch, '+' | '-');
                last = ch;
                !(is_name(ch) || ch == '.' || exponent)
            });
            let (number, after) = rest.split_at(end.unwrap_or(rest.len()));
            found.push(Token::Number(number.into()));
            rest = after;
        } else if is_name(first) {
            let end = rest.find(|ch| !is_name(ch)).unwrap_or(rest.len());
            let (name, after) = rest.split_at(end);
            found.push(match name {
                "true" => Token::Literal(Value::Boolean(true)),
                "false" => Token::Literal(Value::Boolean(false)),
                "null" => Token::Literal(Value::Null),
                name => Token::Name(name.into()),
            });
            rest = after;
        } else if matches!(first, '"' | '\'') {
            let (text, after) = quoted(&rest[1..], first)?;
            found.push(Token::Literal(match first {
                '"' => Value::Text(text),
                _ => {
                    let mut units = text.encode_utf16();
                    match (units.next(), units.next()) {
                        (Some(unit), None) => Value::Char(unit),
                        _ => return Err("tra apici singoli va un carattere".into()),
                    }
                }
            }));
            rest = after;
        } else {
            let symbol = SYMBOLS.into_iter().find(|symbol| rest.starts_with(symbol));
            let symbol = match symbol {
                Some(symbol) => symbol,
                None if first == '=' => {
                    return Err("le assegnazioni non sono previste: per confrontare usa ==".into());
                }
                None => return Err(format!("«{first}» non è previsto")),
            };
            found.push(Token::Symbol(symbol));
            rest = &rest[symbol.len()..];
        }
        rest = rest.trim_start();
    }
    Ok(found)
}

/// Fino alle virgolette di chiusura, con ciò che segue.
fn quoted(text: &str, end: char) -> Result<(String, &str), String> {
    let mut found = String::new();
    let mut chars = text.char_indices();
    while let Some((index, ch)) = chars.next() {
        if ch == end {
            return Ok((found, &text[index + ch.len_utf8()..]));
        }
        if ch != '\\' {
            found.push(ch);
            continue;
        }
        found.push(match chars.next().map(|(_, ch)| ch) {
            Some('n') => '\n',
            Some('t') => '\t',
            Some('r') => '\r',
            Some('0') => '\0',
            Some('s') => ' ',
            Some('u') => {
                let digits: String = chars.by_ref().take(4).map(|(_, ch)| ch).collect();
                let code = u32::from_str_radix(&digits, 16).ok();
                (code.and_then(char::from_u32)).ok_or("carattere \\u non valido")?
            }
            Some(ch @ ('\\' | '"' | '\'')) => ch,
            _ => return Err("sequenza \\ non valida".into()),
        });
    }
    Err("mancano le virgolette di chiusura".into())
}

fn number(text: &str, negative: bool) -> Result<Value, String> {
    let wrong = || format!("«{text}» non è un numero valido");
    let large = || format!("{text} è troppo grande: aggiungi L per un long");
    let clean = text.replace('_', "").to_ascii_lowercase();
    let radix = match clean.as_bytes() {
        [b'0', b'x', ..] => 16,
        [b'0', b'b', ..] => 2,
        _ => 10,
    };
    let sign = if negative { "-" } else { "" };
    if radix == 10 {
        let float = clean.strip_suffix('f');
        let double = clean.strip_suffix('d');
        if let Some(digits) = float {
            let value = format!("{sign}{digits}").parse().map_err(|_| wrong())?;
            return Ok(Value::Float(value));
        }
        if double.is_some() || clean.contains(['.', 'e']) {
            let digits = double.unwrap_or(&clean);
            let value = format!("{sign}{digits}").parse().map_err(|_| wrong())?;
            return Ok(Value::Double(value));
        }
    }
    let long = clean.strip_suffix('l');
    let digits = long.unwrap_or(&clean);
    let (digits, radix) = match radix {
        10 if digits.len() > 1 && digits.starts_with('0') => (&digits[1..], 8),
        10 => (digits, 10),
        _ => (&digits[2..], radix),
    };
    if !digits.chars().all(|ch| ch.is_digit(radix)) || digits.is_empty() {
        return Err(wrong());
    }
    let value = u64::from_str_radix(digits, radix).map_err(|_| large())?;
    // Solo in base dieci il segno non fa parte delle cifre.
    let (most_int, most_long) = match radix {
        10 => (
            i32::MAX as u64 + u64::from(negative),
            i64::MAX as u64 + u64::from(negative),
        ),
        _ => (u32::MAX.into(), u64::MAX),
    };
    match long {
        Some(_) if value <= most_long => {
            let value = value as i64;
            let value = if negative {
                value.wrapping_neg()
            } else {
                value
            };
            Ok(Value::Long(value))
        }
        None if value <= most_int => {
            let value = value as i32;
            let value = if negative {
                value.wrapping_neg()
            } else {
                value
            };
            Ok(Value::Int(value))
        }
        _ => Err(large()),
    }
}

pub fn parse(text: &str) -> Result<Expression, String> {
    if text.len() > LONGEST {
        return Err("l'espressione è troppo lunga".into());
    }
    let tokens = tokens(text)?;
    if tokens.len() > MOST_TOKENS {
        return Err("l'espressione è troppo complessa".into());
    }
    let mut parser = Parser {
        tokens,
        position: 0,
        depth: 0,
    };
    let found = parser.expression()?;
    match parser.peek() {
        None => Ok(found),
        Some(_) => Err(parser.unexpected()),
    }
}

struct Parser {
    tokens: Vec<Token>,
    position: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    fn eat(&mut self, symbol: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Symbol(next)) if *next == symbol);
        self.position += usize::from(found);
        found
    }

    fn expect(&mut self, symbol: &str) -> Result<(), String> {
        match self.eat(symbol) {
            true => Ok(()),
            false if self.peek().is_none() => Err(format!("manca «{symbol}»")),
            false => Err(self.unexpected()),
        }
    }

    fn unexpected(&self) -> String {
        match self.peek() {
            None => "l'espressione è incompleta".into(),
            Some(Token::Symbol("(")) => {
                "le chiamate di metodo non sono previste; le stringhe si confrontano con ==".into()
            }
            Some(Token::Symbol("->" | "::")) => "le lambda non sono previste".into(),
            Some(Token::Symbol("++" | "--" | "+=" | "-=" | "*=" | "/=" | "%=")) => {
                "le assegnazioni non sono previste".into()
            }
            Some(Token::Symbol(text)) => format!("«{text}» non è previsto qui"),
            Some(Token::Name(text) | Token::Number(text)) => {
                format!("«{text}» non è previsto qui")
            }
            Some(Token::Literal(_)) => "manca un operatore".into(),
        }
    }

    /// Ogni livello occupa lo stack del programma.
    fn deeper<T>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        if self.depth >= DEEPEST {
            return Err("l'espressione è troppo complessa".into());
        }
        self.depth += 1;
        let found = read(self);
        self.depth -= 1;
        found
    }

    fn expression(&mut self) -> Result<Expression, String> {
        self.deeper(|this| {
            let condition = this.binary(0)?;
            if !this.eat("?") {
                return Ok(condition);
            }
            let yes = this.expression()?;
            this.expect(":")?;
            let no = this.expression()?;
            Ok(Expression::Choice(Box::new([condition, yes, no])))
        })
    }

    fn binary(&mut self, level: usize) -> Result<Expression, String> {
        let Some(operators) = OPERATORS.get(level) else {
            return self.unary();
        };
        let mut left = self.binary(level + 1)?;
        while let Some(operator) = operators.iter().find(|operator| self.eat(operator)) {
            let right = self.binary(level + 1)?;
            left = Expression::Binary(operator, left.into(), right.into());
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expression, String> {
        for operator in ["-", "+", "!", "~"] {
            if !self.eat(operator) {
                continue;
            }
            if operator == "-"
                && let Some(Token::Number(text)) = self.peek()
            {
                // `-2147483648` è valido, `2147483648` no.
                let value = number(text, true)?;
                self.position += 1;
                return self.suffixes(Expression::Literal(value));
            }
            let inner = self.deeper(Self::unary)?;
            let operator = operator.chars().next().unwrap_or('+');
            return Ok(Expression::Unary(operator, inner.into()));
        }
        let first = match self.peek() {
            Some(Token::Number(text)) => Expression::Literal(number(text, false)?),
            Some(Token::Literal(value)) => Expression::Literal(value.clone()),
            Some(Token::Name(name)) => match name.as_str() {
                "new" => return Err("non si possono creare oggetti".into()),
                "instanceof" | "switch" | "super" | "class" => {
                    return Err(format!("«{name}» non è previsto"));
                }
                name => Expression::Path(vec![name.to_owned()]),
            },
            Some(Token::Symbol("(")) => {
                self.position += 1;
                let inner = self.expression()?;
                self.expect(")")?;
                if let Some(Token::Name(_) | Token::Number(_) | Token::Literal(_)) = self.peek() {
                    return Err("le conversioni di tipo non sono previste".into());
                }
                return self.suffixes(inner);
            }
            _ => return Err(self.unexpected()),
        };
        self.position += 1;
        self.suffixes(first)
    }

    fn suffixes(&mut self, mut found: Expression) -> Result<Expression, String> {
        loop {
            if self.eat("[") {
                let index = self.expression()?;
                self.expect("]")?;
                found = Expression::Index(found.into(), index.into());
            } else if self.eat(".") {
                let Some(Token::Name(name)) = self.peek().cloned() else {
                    return Err("dopo il punto va il nome di un campo".into());
                };
                self.position += 1;
                found = match found {
                    Expression::Path(mut names) => {
                        names.push(name);
                        Expression::Path(names)
                    }
                    found => Expression::Field(found.into(), name),
                };
            } else if let Some(Token::Symbol("(")) = self.peek() {
                return Err(self.unexpected());
            } else {
                return Ok(found);
            }
        }
    }
}

// --- Calcolo ---

pub fn evaluate(expression: &Expression, world: &mut impl World) -> Result<Value, String> {
    Ok(match expression {
        Expression::Literal(value) => value.clone(),
        Expression::Path(names) => world.path(names)?,
        Expression::Field(object, name) => {
            let object = evaluate(object, world)?;
            let object = object_of(object, &format!("leggere «{name}»"))?;
            world.field(object, name)?
        }
        Expression::Index(array, index) => {
            let array = evaluate(array, world)?;
            let array = object_of(array, "leggere un elemento")?;
            let index = evaluate(index, world)?;
            match simple(index, world)? {
                Value::Long(_) | Value::Float(_) | Value::Double(_) => {
                    return Err("l'indice deve essere un int".into());
                }
                index => {
                    let index = integer(&index).ok_or("l'indice deve essere un int")?;
                    world.index(array, index)?
                }
            }
        }
        Expression::Unary(operator, inner) => {
            let inner = evaluate(inner, world)?;
            unary(*operator, simple(inner, world)?)?
        }
        Expression::Binary(operator @ ("&&" | "||"), left, right) => {
            let left = truth(evaluate(left, world)?, world)?;
            // Come in Java, la seconda parte si calcola solo se serve.
            if left == (*operator == "||") {
                return Ok(Value::Boolean(left));
            }
            Value::Boolean(truth(evaluate(right, world)?, world)?)
        }
        Expression::Binary(operator, left, right) => {
            let left = evaluate(left, world)?;
            let right = evaluate(right, world)?;
            binary(operator, left, right, world)?
        }
        Expression::Choice(parts) => {
            let [condition, yes, no] = &**parts;
            let chosen = truth(evaluate(condition, world)?, world)?;
            evaluate(if chosen { yes } else { no }, world)?
        }
    })
}

/// Una condizione, che dev'essere vera o falsa.
pub fn truth(value: Value, world: &mut impl World) -> Result<bool, String> {
    match simple(value, world)? {
        Value::Boolean(value) => Ok(value),
        _ => Err("serve un valore vero o falso".into()),
    }
}

fn object_of(value: Value, what: &str) -> Result<Object, String> {
    match value {
        Value::Object(object) => Ok(object),
        Value::Null => Err(format!("non si può {what} di null")),
        _ => Err(format!("non si può {what}: non è un oggetto")),
    }
}

/// Toglie l'involucro a `Integer` e simili.
fn simple(value: Value, world: &mut impl World) -> Result<Value, String> {
    match value {
        Value::Object(object) => Ok(world.unbox(object)?.unwrap_or(value)),
        value => Ok(value),
    }
}

fn integer(value: &Value) -> Option<i64> {
    Some(match *value {
        Value::Byte(value) => value.into(),
        Value::Short(value) => value.into(),
        Value::Char(value) => value.into(),
        Value::Int(value) => value.into(),
        Value::Long(value) => value,
        _ => return None,
    })
}

fn double(value: &Value) -> Option<f64> {
    match *value {
        Value::Float(value) => Some(value.into()),
        Value::Double(value) => Some(value),
        _ => integer(value).map(|value| value as f64),
    }
}

fn unary(operator: char, value: Value) -> Result<Value, String> {
    let wrong = || format!("«{operator}» non si applica a questo valore");
    Ok(match (operator, &value) {
        ('!', Value::Boolean(value)) => Value::Boolean(!value),
        ('-', Value::Float(value)) => Value::Float(-value),
        ('-', Value::Double(value)) => Value::Double(-value),
        ('+', Value::Float(_) | Value::Double(_)) => value,
        ('-' | '+' | '~', _) => {
            let number = integer(&value).ok_or_else(wrong)?;
            let number = match operator {
                '-' => number.wrapping_neg(),
                '~' => !number,
                _ => number,
            };
            match value {
                Value::Long(_) => Value::Long(number),
                _ => Value::Int(number as i32),
            }
        }
        _ => return Err(wrong()),
    })
}

/// Il testo di una stringa, scritta nell'espressione o del programma.
fn text_of(value: &Value, world: &mut impl World) -> Result<Option<String>, String> {
    match value {
        Value::Text(text) => Ok(Some(text.clone())),
        Value::Object(object) => world.text(*object),
        _ => Ok(None),
    }
}

fn shown(value: &Value, world: &mut impl World) -> Result<String, String> {
    match value {
        Value::Object(object) => match world.unbox(*object)? {
            Some(value) => Ok(plain(&value)),
            None => world.show(*object),
        },
        value => Ok(plain(value)),
    }
}

/// Un valore che non è un oggetto, scritto come farebbe Java.
pub fn plain(value: &Value) -> String {
    match value {
        Value::Null | Value::Object(_) => "null".into(),
        Value::Boolean(value) => value.to_string(),
        Value::Char(value) => String::from_utf16_lossy(&[*value]),
        Value::Byte(value) => value.to_string(),
        Value::Short(value) => value.to_string(),
        Value::Int(value) => value.to_string(),
        Value::Long(value) => value.to_string(),
        Value::Float(value) => decimal(format!("{value:?}")),
        Value::Double(value) => decimal(format!("{value:?}")),
        Value::Text(text) => text.clone(),
    }
}

/// Rust scrive `inf` e `1e20`, Java `Infinity` e `1.0E20`.
fn decimal(text: String) -> String {
    match text.split_once('e') {
        _ if text.ends_with("inf") => text.replace("inf", "Infinity"),
        Some((digits, exponent)) if digits.contains('.') => format!("{digits}E{exponent}"),
        Some((digits, exponent)) => format!("{digits}.0E{exponent}"),
        None => text,
    }
}

fn binary(
    operator: &str,
    left: Value,
    right: Value,
    world: &mut impl World,
) -> Result<Value, String> {
    if operator == "+" {
        let is_text = text_of(&left, world)?.is_some() || text_of(&right, world)?.is_some();
        if is_text {
            return Ok(Value::Text(shown(&left, world)? + &shown(&right, world)?));
        }
    }
    if matches!(operator, "==" | "!=") {
        let equal = equal(left, right, world)?;
        return Ok(Value::Boolean(equal == (operator == "==")));
    }
    let (left, right) = (simple(left, world)?, simple(right, world)?);
    let wrong = || format!("«{operator}» non si applica a questi valori");
    if let (Value::Boolean(left), Value::Boolean(right)) = (&left, &right) {
        return Ok(Value::Boolean(match operator {
            "&" => left & right,
            "|" => left | right,
            "^" => left ^ right,
            _ => return Err(wrong()),
        }));
    }
    if let "<" | ">" | "<=" | ">=" = operator {
        let order = order(&left, &right).ok_or_else(wrong)?;
        return Ok(Value::Boolean(match (operator, order) {
            // Con NaN ogni confronto è falso.
            (_, None) => false,
            ("<", Some(order)) => order == Ordering::Less,
            (">", Some(order)) => order == Ordering::Greater,
            ("<=", Some(order)) => order != Ordering::Greater,
            (_, Some(order)) => order != Ordering::Less,
        }));
    }
    let shift = operator.starts_with("<<") || operator.starts_with(">>");
    let long = matches!(left, Value::Long(_)) || matches!(right, Value::Long(_)) && !shift;
    if let (Some(first), Some(second)) = (integer(&left), integer(&right)) {
        return whole(operator, first, second, long);
    }
    let (Some(first), Some(second)) = (double(&left), double(&right)) else {
        return Err(wrong());
    };
    let result = match operator {
        "+" => first + second,
        "-" => first - second,
        "*" => first * second,
        "/" => first / second,
        "%" => first % second,
        _ => return Err(wrong()),
    };
    // Per queste operazioni, da due float il double arrotondato è il risultato giusto.
    match matches!(left, Value::Double(_)) || matches!(right, Value::Double(_)) {
        true => Ok(Value::Double(result)),
        false => Ok(Value::Float(result as f32)),
    }
}

fn whole(operator: &str, left: i64, right: i64, long: bool) -> Result<Value, String> {
    if matches!(operator, "/" | "%") && right == 0 {
        return Err("divisione per zero".into());
    }
    let bits = if long { 63 } else { 31 };
    let result = match operator {
        "+" => left.wrapping_add(right),
        "-" => left.wrapping_sub(right),
        "*" => left.wrapping_mul(right),
        "/" => left.wrapping_div(right),
        "%" => left.wrapping_rem(right),
        "&" => left & right,
        "|" => left | right,
        "^" => left ^ right,
        "<<" => left << (right & bits),
        ">>" => left >> (right & bits),
        ">>>" if long => (left as u64 >> (right & bits)) as i64,
        ">>>" => (left as u32 >> (right & bits)).into(),
        _ => return Err(format!("«{operator}» non si applica a questi valori")),
    };
    Ok(match long {
        true => Value::Long(result),
        false => Value::Int(result as i32),
    })
}

/// `None` se non si confrontano, `Some(None)` se uno è NaN.
fn order(left: &Value, right: &Value) -> Option<Option<Ordering>> {
    match (integer(left), integer(right)) {
        (Some(left), Some(right)) => Some(Some(left.cmp(&right))),
        _ => Some(double(left)?.partial_cmp(&double(right)?)),
    }
}

fn equal(left: Value, right: Value, world: &mut impl World) -> Result<bool, String> {
    if let (Value::Object(left), Value::Object(right)) = (&left, &right)
        && left.id == right.id
    {
        return Ok(true);
    }
    if left == Value::Null || right == Value::Null {
        return Ok(left == right);
    }
    if let Some(left) = text_of(&left, world)?
        && let Some(right) = text_of(&right, world)?
    {
        return Ok(left == right);
    }
    let (left, right) = (simple(left, world)?, simple(right, world)?);
    match (&left, &right) {
        (Value::Boolean(left), Value::Boolean(right)) => Ok(left == right),
        (Value::Object(_), Value::Object(_)) => Ok(false),
        (left, right) => match order(left, right) {
            Some(order) => Ok(order == Some(Ordering::Equal)),
            None => Err("questi valori non si possono confrontare".into()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARRAY: Object = Object { tag: b'[', id: 1 };
    const NAME: Object = Object { tag: b's', id: 2 };
    const BOX: Object = Object { tag: b'L', id: 3 };

    struct Fake;

    impl World for Fake {
        fn path(&mut self, names: &[String]) -> Result<Value, String> {
            Ok(match names.join(".").as_str() {
                "n" => Value::Int(41),
                "c" => Value::Char(97),
                "altro" => Value::Long(5),
                "nome" | "this.nome" => Value::Object(NAME),
                "numeri" => Value::Object(ARRAY),
                "scatola" => Value::Object(BOX),
                "niente" => Value::Null,
                other => return Err(format!("«{other}» non esiste qui")),
            })
        }

        fn field(&mut self, _: Object, name: &str) -> Result<Value, String> {
            Ok(Value::Text(name.into()))
        }

        fn index(&mut self, array: Object, index: i64) -> Result<Value, String> {
            assert_eq!(array, ARRAY);
            Ok(Value::Int(index as i32 * 10))
        }

        fn text(&mut self, object: Object) -> Result<Option<String>, String> {
            Ok((object == NAME).then(|| "Ada".into()))
        }

        fn unbox(&mut self, object: Object) -> Result<Option<Value>, String> {
            Ok((object == BOX).then_some(Value::Int(7)))
        }

        fn show(&mut self, _: Object) -> Result<String, String> {
            Ok("Ada".into())
        }
    }

    fn run(text: &str) -> Result<Value, String> {
        evaluate(&parse(text)?, &mut Fake)
    }

    #[test]
    fn expressions_follow_the_rules_of_java() {
        for (text, expected) in [
            ("n + 1", "42"),
            ("2 + 3 * 4 - 10 / 3", "11"),
            ("(2 + 3) * 4 % 7", "6"),
            ("-7 / 2 + -7 % 2", "-4"),
            ("2147483647 + 1", "-2147483648"),
            ("-2147483648", "-2147483648"),
            ("0x7fff_ffffL + 1", "2147483648"),
            ("0xffffffff", "-1"),
            ("0b101 + 010", "13"),
            ("n / 2.0", "20.5"),
            ("1.5f + 1", "2.5"),
            ("1e3 + .5", "1000.5"),
            ("1e300 * 10", "1.0E301"),
            ("1.0 / 0", "Infinity"),
            ("c + 1", "98"),
            ("~0 >>> 28", "15"),
            ("1L << 40 | 1", "1099511627777"),
            ("-8 >> 1 ^ 1", "-3"),
            ("numeri[1 + 1] + numeri[0]", "20"),
            ("scatola * 2", "14"),
            ("scatola == 7", "true"),
            ("n > 40 && !(n >= 42)", "true"),
            ("n < 0 || altro != 5L", "false"),
            ("true ? 'a' : 'b'", "a"),
            ("nome == \"Ada\"", "true"),
            ("this.nome != \"Ida\"", "true"),
            ("niente == null", "true"),
            ("nome == null", "false"),
            ("\"è \" + nome + 1 + 'c' + null + 2.0", "è Ada1cnull2.0"),
            ("\"\\u00e8\\n\"", "è\n"),
            // Il secondo non si calcola.
            ("false && ignoto", "false"),
            ("n == 41 || 1 / 0 == 0", "true"),
            ("(true ? nome : niente).cognome", "cognome"),
            ("0.0 / 0 == 0.0 / 0", "false"),
        ] {
            let value = run(text).unwrap_or_else(|error| panic!("{text}: {error}"));
            assert_eq!(plain(&value), expected, "{text}");
        }
    }

    #[test]
    fn what_is_not_possible_is_explained() {
        for (text, expected) in [
            ("", "incompleta"),
            ("n +", "incompleta"),
            ("(n", "manca «)»"),
            ("n = 3", "usa =="),
            ("n++", "assegnazioni"),
            ("nome.length()", "chiamate di metodo"),
            ("new Object()", "creare oggetti"),
            ("(int) n", "conversioni di tipo"),
            ("x -> x", "lambda"),
            ("ignoto", "«ignoto» non esiste"),
            ("1 / 0", "divisione per zero"),
            ("3000000000", "aggiungi L"),
            ("08", "non è un numero"),
            ("1x", "non è un numero"),
            ("'ab'", "un carattere"),
            ("\"ab", "virgolette"),
            ("n && true", "vero o falso"),
            ("nome - 1", "non si applica"),
            ("nome == 1", "non si possono confrontare"),
            ("niente.nome.x[0]", "non esiste"),
            ("(true ? niente : nome).x", "di null"),
            ("numeri[1L]", "deve essere un int"),
            ("n # 1", "«#»"),
            ("n 1", "«1»"),
        ] {
            let error = run(text).unwrap_err();
            assert!(error.contains(expected), "{text}: {error}");
        }
        // Senza esaurire lo stack.
        for text in [
            "(".repeat(900),
            "!".repeat(900),
            "1".to_owned() + &"+1".repeat(4000),
        ] {
            assert!(
                run(&text).unwrap_err().contains("troppo complessa"),
                "{text}"
            );
        }
        assert!(run(&"a".repeat(LONGEST + 1)).unwrap_err().contains("lunga"));
    }
}
