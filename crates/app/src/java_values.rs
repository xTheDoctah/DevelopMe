//! Come mostrare i valori di un programma Java, cosa contengono e come cambiarli.
//!
//! Le collezioni si leggono dai campi delle classi del JDK, senza chiamare metodi: se una
//! versione futura li cambiasse, si vedrebbero i campi così come sono.

use crate::{
    java_eval::{self, Expression, World},
    java_vm::{Class, Field, Frame, Loaded, Local, Vm},
    jdwp::{Error, Object, Value},
};

/// Quanti elementi leggere al massimo in una volta.
pub const MOST_CHILDREN: usize = 1000;
/// Oltre, una stringa non si legge comunque.
const LONGEST_TEXT: usize = 1000;
/// Quante collezioni si avvolgono l'una nell'altra, e quante classi una dentro l'altra.
const DEEPEST: usize = 8;

/// L'inizio del nome dei campi in cui una classe interna copia le variabili che usa.
const CAPTURED: &str = "val$";

/// Qualcosa da aprire nell'albero delle variabili.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Handle {
    /// Le variabili locali di un punto dello stack.
    Locals(Frame),
    /// I campi statici di una classe.
    Statics(u64),
    Object(Object),
}

/// Un valore come appare all'utente.
#[derive(Debug, Default, PartialEq)]
pub struct Shown {
    pub text: String,
    pub kind: String,
    /// Presente se si può aprire.
    pub inside: Option<Object>,
    /// Quanti elementi ha, se è un array o una collezione.
    pub count: usize,
}

/// Le collezioni riconosciute, secondo dove tengono gli elementi.
#[derive(Clone, Copy)]
enum Shape {
    /// Un array e il campo con il numero di elementi; senza, sono tutti.
    Array(&'static str, Option<&'static str>),
    /// Un array in cui i posti vuoti non contano, con il numero di elementi.
    Sparse(&'static str, &'static str),
    /// Come sopra, con chiavi e valori alternati.
    SparsePairs(&'static str, &'static str),
    /// Uno o due elementi, ciascuno in un campo.
    Few(&'static [&'static str]),
    /// Una sola coppia.
    Pair(&'static str, &'static str),
    Deque,
    Linked,
    Hash,
    LinkedHash,
    Concurrent,
    Tree,
    /// Un'altra collezione, in un campo.
    Wrapped(&'static str),
    /// Le chiavi di un'altra collezione.
    Keys(&'static str),
    Empty,
}

fn shape(signature: &str) -> Option<Shape> {
    use Shape::*;
    let name = signature.strip_prefix("Ljava/util/")?.strip_suffix(';')?;
    Some(match name {
        "ArrayList" => Array("elementData", Some("size")),
        "Vector" => Array("elementData", Some("elementCount")),
        "PriorityQueue" => Array("queue", Some("size")),
        "Arrays$ArrayList" => Array("a", None),
        "ImmutableCollections$ListN" => Array("elements", None),
        "concurrent/CopyOnWriteArrayList" => Array("array", None),
        "concurrent/CopyOnWriteArraySet" => Wrapped("al"),
        "ImmutableCollections$SetN" => Sparse("elements", "size"),
        "ImmutableCollections$MapN" => SparsePairs("table", "size"),
        "ImmutableCollections$List12" | "ImmutableCollections$Set12" => Few(&["e0", "e1"]),
        "Collections$SingletonList" | "Collections$SingletonSet" => Few(&["element"]),
        "ImmutableCollections$Map1" => Pair("k0", "v0"),
        "Collections$SingletonMap" => Pair("k", "v"),
        "ArrayDeque" => Deque,
        "LinkedList" => Linked,
        "LinkedHashMap" => LinkedHash,
        "HashMap" => Hash,
        "concurrent/ConcurrentHashMap" => Concurrent,
        "TreeMap" => Tree,
        "HashSet" => Keys("map"),
        "TreeSet" => Keys("m"),
        "concurrent/ConcurrentHashMap$KeySetView" => Keys("map"),
        "Collections$UnmodifiableCollection" | "Collections$SynchronizedCollection" => Wrapped("c"),
        "Collections$UnmodifiableMap" | "Collections$SynchronizedMap" => Wrapped("m"),
        "Collections$EmptyList" | "Collections$EmptySet" | "Collections$EmptyMap" => Empty,
        _ => return None,
    })
}

const WRAPPERS: [&str; 8] = [
    "Ljava/lang/Integer;",
    "Ljava/lang/Long;",
    "Ljava/lang/Short;",
    "Ljava/lang/Byte;",
    "Ljava/lang/Character;",
    "Ljava/lang/Boolean;",
    "Ljava/lang/Float;",
    "Ljava/lang/Double;",
];

/// Un elemento, con la chiave se viene da una mappa.
type Element = (Option<Value>, Value);

fn object(value: Value) -> Option<Object> {
    match value {
        Value::Object(object) if object.id != 0 => Some(object),
        _ => None,
    }
}

fn whole(value: Option<Value>) -> usize {
    match value {
        Some(Value::Int(value)) => value.max(0) as usize,
        Some(Value::Long(value)) => value.max(0) as usize,
        _ => 0,
    }
}

impl Vm {
    fn class_of_object(&mut self, object: Object) -> Result<std::rc::Rc<Class>, Error> {
        let class = self.class_of(object.id)?;
        self.class(class)
    }

    /// I campi di un oggetto, anche ereditati. Prima quelli della sua classe.
    fn fields_of(&mut self, object: Object, is_static: bool) -> Result<Vec<Field>, Error> {
        let mut found = Vec::new();
        for id in self.class_of_object(object)?.ancestors.clone() {
            let fields = &self.class(id)?.fields;
            let wanted = fields.iter().filter(|field| field.is_static() == is_static);
            found.extend(wanted.cloned());
        }
        Ok(found)
    }

    /// Il campo di un oggetto. `None` se non c'è.
    fn member(&mut self, object: Object, name: &str) -> Result<Option<Value>, Error> {
        if object.tag == b'[' {
            return Ok(None);
        }
        let fields = self.fields_of(object, false)?;
        let Some(field) = fields.iter().find(|field| field.name == name) else {
            return Ok(None);
        };
        let values = self.field_values(object.id, &[field.id])?;
        Ok(values.first().copied())
    }

    /// Come [`Self::member`], per i campi che portano a un altro oggetto.
    fn link(&mut self, from: Object, name: &str) -> Result<Option<Object>, Error> {
        Ok(self.member(from, name)?.and_then(object))
    }

    fn shape_of(&mut self, object: Object) -> Result<Option<Shape>, Error> {
        if object.tag != b'L' {
            return Ok(None);
        }
        // Anche per chi estende una collezione.
        for id in self.class_of_object(object)?.ancestors.clone() {
            let found = shape(&self.class(id)?.signature);
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    /// Quanti elementi ha una collezione. `None` se non lo è, o se non si sa leggere.
    fn size(&mut self, collection: Object, depth: usize) -> Result<Option<usize>, Error> {
        let Some(shape) = self.shape_of(collection)?.filter(|_| depth < DEEPEST) else {
            return Ok(None);
        };
        let field = match shape {
            Shape::Empty => return Ok(Some(0)),
            Shape::Pair(..) => return Ok(Some(1)),
            Shape::Few(_) => return Ok(Some(self.elements(collection, 2, depth)?.len())),
            Shape::Array(items, None) => {
                return match self.link(collection, items)? {
                    Some(items) => self.array_length(items.id).map(Some),
                    None => Ok(None),
                };
            }
            Shape::Wrapped(inner) | Shape::Keys(inner) => {
                return match self.link(collection, inner)? {
                    Some(inner) => self.size(inner, depth + 1),
                    None => Ok(None),
                };
            }
            Shape::Deque => {
                let ends = (
                    self.member(collection, "head")?,
                    self.member(collection, "tail")?,
                );
                let Some(items) = self.link(collection, "elements")? else {
                    return Ok(None);
                };
                let length = self.array_length(items.id)?.max(1);
                let (head, tail) = (whole(ends.0), whole(ends.1));
                return Ok(Some((tail + length - head.min(length)) % length));
            }
            Shape::Concurrent => {
                let mut count = whole(self.member(collection, "baseCount")?);
                if let Some(cells) = self.link(collection, "counterCells")? {
                    let length = self.array_length(cells.id)?.min(MOST_CHILDREN);
                    for cell in self.array_values(cells.id, 0, length)? {
                        if let Some(cell) = object(cell) {
                            count += whole(self.member(cell, "value")?);
                        }
                    }
                }
                return Ok(Some(count));
            }
            Shape::Array(_, Some(size)) | Shape::Sparse(_, size) | Shape::SparsePairs(_, size) => {
                size
            }
            Shape::Linked | Shape::Hash | Shape::LinkedHash | Shape::Tree => "size",
        };
        let size = self.member(collection, field)?;
        Ok(size.is_some().then(|| whole(size)))
    }

    /// I primi `limit` elementi di una collezione.
    fn elements(
        &mut self,
        collection: Object,
        limit: usize,
        depth: usize,
    ) -> Result<Vec<Element>, Error> {
        let mut found = Vec::new();
        let Some(shape) = self.shape_of(collection)?.filter(|_| depth < DEEPEST) else {
            return Ok(found);
        };
        let null = Value::Object(Object { tag: b'L', id: 0 });
        match shape {
            Shape::Empty => {}
            Shape::Array(items, size) => {
                let size = match size {
                    Some(size) => whole(self.member(collection, size)?),
                    None => usize::MAX,
                };
                if let Some(items) = self.link(collection, items)? {
                    let count = self.array_length(items.id)?.min(size).min(limit);
                    let values = self.array_values(items.id, 0, count)?;
                    found.extend(values.into_iter().map(|value| (None, value)));
                }
            }
            Shape::Sparse(items, _) => {
                self.scan(collection, items, |_, value| {
                    found.push((None, value));
                    Ok(found.len() < limit)
                })?;
            }
            Shape::SparsePairs(items, _) => {
                let mut key = None;
                // Le chiavi mancanti lasciano vuoti due posti.
                self.scan(collection, items, |_, value| {
                    match key.take() {
                        None => key = Some(value),
                        key => found.push((key, value)),
                    }
                    Ok(found.len() < limit)
                })?;
            }
            Shape::Few(names) => {
                for name in names {
                    let Some(value) = self.link(collection, name)? else {
                        continue;
                    };
                    // Il JDK segna con un `Object` qualsiasi il secondo posto vuoto.
                    let class = self.class_of_object(value)?;
                    if *name != "e1" || class.signature != "Ljava/lang/Object;" {
                        found.push((None, Value::Object(value)));
                    }
                }
            }
            Shape::Pair(key, value) => {
                let key = self.member(collection, key)?.unwrap_or(null);
                found.push((Some(key), self.member(collection, value)?.unwrap_or(null)));
            }
            Shape::Deque => {
                let size = self.size(collection, depth)?.unwrap_or(0).min(limit);
                let head = whole(self.member(collection, "head")?);
                if let Some(items) = self.link(collection, "elements")? {
                    let length = self.array_length(items.id)?;
                    let first = size.min(length.saturating_sub(head));
                    let mut values = Vec::new();
                    if first > 0 {
                        values = self.array_values(items.id, head, first)?;
                    }
                    values.extend(self.array_values(items.id, 0, size - first)?);
                    found.extend(values.into_iter().map(|value| (None, value)));
                }
            }
            Shape::Linked => {
                let mut next = self.link(collection, "first")?;
                while let Some(node) = next.filter(|_| found.len() < limit) {
                    found.push((None, self.member(node, "item")?.unwrap_or(null)));
                    next = self.link(node, "next")?;
                }
            }
            Shape::LinkedHash => {
                let mut next = self.link(collection, "head")?;
                while let Some(node) = next.filter(|_| found.len() < limit) {
                    let key = self.member(node, "key")?.unwrap_or(null);
                    found.push((Some(key), self.member(node, "value")?.unwrap_or(null)));
                    next = self.link(node, "after")?;
                }
            }
            Shape::Hash | Shape::Concurrent => {
                let value = match shape {
                    Shape::Hash => "value",
                    _ => "val",
                };
                self.scan(collection, "table", |this, slot| {
                    let mut next = object(slot);
                    if let Some(node) = next {
                        // Un gruppo affollato è un albero, che resta anche una catena.
                        let signature = this.class_of_object(node)?.signature.clone();
                        if signature.ends_with("$TreeBin;") {
                            next = this.link(node, "first")?;
                        }
                    }
                    while let Some(node) = next.filter(|_| found.len() < limit) {
                        let key = this.member(node, "key")?.unwrap_or(null);
                        found.push((Some(key), this.member(node, value)?.unwrap_or(null)));
                        next = this.link(node, "next")?;
                    }
                    Ok(found.len() < limit)
                })?;
            }
            Shape::Tree => {
                // In ordine: prima tutto ciò che sta a sinistra.
                let mut above = Vec::new();
                let mut next = self.link(collection, "root")?;
                while found.len() < limit && above.len() <= MOST_CHILDREN {
                    if let Some(node) = next {
                        above.push(node);
                        next = self.link(node, "left")?;
                    } else if let Some(node) = above.pop() {
                        let key = self.member(node, "key")?.unwrap_or(null);
                        found.push((Some(key), self.member(node, "value")?.unwrap_or(null)));
                        next = self.link(node, "right")?;
                    } else {
                        break;
                    }
                }
            }
            Shape::Wrapped(inner) => {
                if let Some(inner) = self.link(collection, inner)? {
                    found = self.elements(inner, limit, depth + 1)?;
                }
            }
            Shape::Keys(inner) => {
                if let Some(inner) = self.link(collection, inner)? {
                    let all = self.elements(inner, limit, depth + 1)?;
                    let keys = all.into_iter().filter_map(|(key, _)| Some((None, key?)));
                    found = keys.collect();
                }
            }
        }
        Ok(found)
    }

    /// Passa a `each` i posti occupati di un array, finché risponde vero.
    fn scan(
        &mut self,
        owner: Object,
        field: &str,
        mut each: impl FnMut(&mut Self, Value) -> Result<bool, Error>,
    ) -> Result<(), Error> {
        let Some(items) = self.link(owner, field)? else {
            return Ok(());
        };
        let length = self.array_length(items.id)?;
        let mut start = 0;
        while start < length {
            let count = (length - start).min(MOST_CHILDREN);
            for value in self.array_values(items.id, start, count)? {
                if object(value).is_some() && !each(self, value)? {
                    return Ok(());
                }
            }
            start += count;
        }
        Ok(())
    }

    /// `declared` è il tipo della variabile, che conta quando il valore è `null`.
    pub fn show(&mut self, value: Value, declared: &str) -> Result<Shown, Error> {
        let Value::Object(found) = value else {
            let (value, kind) = primitive(value);
            let text = java_eval::plain(&value);
            return Ok(Shown {
                text: match value {
                    java_eval::Value::Char(_) => quote(&text, '\''),
                    _ => text,
                },
                kind: kind.into(),
                ..Shown::default()
            });
        };
        if found.id == 0 {
            return Ok(Shown {
                text: "null".into(),
                kind: type_name(declared),
                ..Shown::default()
            });
        }
        if found.tag == b's' {
            return Ok(Shown {
                text: quote(&self.string(found.id)?, '"'),
                kind: "String".into(),
                ..Shown::default()
            });
        }
        let class = self.class_of_object(found)?;
        let kind = type_name(&class.signature);
        if found.tag == b'[' {
            let count = self.array_length(found.id)?;
            // Le parentesi vuote sono quelle della prima dimensione.
            let text = kind.replacen("[]", &format!("[{count}]"), 1);
            return Ok(Shown {
                text,
                kind,
                inside: Some(found),
                count,
            });
        }
        if let Some(value) = self.unwrap(found, &class)? {
            return Ok(Shown {
                text: self.show(value, "")?.text,
                kind,
                ..Shown::default()
            });
        }
        if let Some(count) = self.size(found, 0)? {
            let noun = if count == 1 { "elemento" } else { "elementi" };
            return Ok(Shown {
                text: format!("{kind}, {count} {noun}"),
                kind,
                inside: Some(found),
                count,
            });
        }
        let mut text = format!("{kind}@{}", found.id);
        for id in class.ancestors.clone() {
            let field = match self.class(id)?.signature.as_str() {
                "Ljava/lang/Enum;" => "name",
                "Ljava/lang/Throwable;" => "detailMessage",
                _ => continue,
            };
            let content = self.link(found, field)?;
            text = match content {
                Some(content) if content.tag == b's' => {
                    let content = shorten(self.string(content.id)?);
                    match field {
                        "name" => content,
                        _ => format!("{kind}: {content}"),
                    }
                }
                _ => kind.clone(),
            };
            break;
        }
        Ok(Shown {
            text,
            kind,
            inside: Some(found),
            count: 0,
        })
    }

    /// Se ciò che contiene sono elementi, e non campi da poter cambiare.
    pub fn is_collection(&mut self, object: Object) -> Result<bool, Error> {
        Ok(self.size(object, 0)?.is_some())
    }

    fn unwrap(&mut self, object: Object, class: &Class) -> Result<Option<Value>, Error> {
        match WRAPPERS.contains(&class.signature.as_str()) {
            true => self.member(object, "value"),
            false => Ok(None),
        }
    }

    // --- Ciò che contengono ---

    /// I nomi e i valori sotto una riga dell'albero, a partire dal numero `start`.
    pub fn children(
        &mut self,
        handle: Handle,
        start: usize,
        count: usize,
    ) -> Result<Vec<(String, Shown)>, Error> {
        let count = count.min(MOST_CHILDREN);
        let mut found = Vec::new();
        match handle {
            Handle::Locals(frame) => {
                if let Some(this) = self.this(&frame)? {
                    found.push(("this".to_owned(), self.entry(Value::Object(this), "")?));
                }
                let Some(locals) = self.visible(&frame)? else {
                    let shown = Shown {
                        text: "non disponibili: la classe è compilata senza -g".into(),
                        ..Shown::default()
                    };
                    found.push(("Variabili locali".into(), shown));
                    return Ok(found);
                };
                let values = self.local_values(&frame, &locals)?;
                for (local, value) in locals.into_iter().zip(values) {
                    found.push((local.name, self.entry(value, &local.signature)?));
                }
            }
            Handle::Statics(class) => {
                let class_fields = self.class(class)?;
                let fields: Vec<_> = visible_statics(&class_fields).cloned().collect();
                let ids: Vec<_> = fields.iter().map(|field| field.id).collect();
                let values = self.static_values(class, &ids)?;
                for (field, value) in fields.into_iter().zip(values) {
                    found.push((field.name, self.entry(value, &field.signature)?));
                }
            }
            Handle::Object(array) if array.tag == b'[' => {
                let length = self.array_length(array.id)?;
                let start = start.min(length);
                let values = self.array_values(array.id, start, count.min(length - start))?;
                let signature = self.class_of_object(array)?.signature.clone();
                let inner = signature.strip_prefix('[').unwrap_or_default();
                for (index, value) in values.into_iter().enumerate() {
                    found.push((format!("[{}]", start + index), self.entry(value, inner)?));
                }
            }
            Handle::Object(object) if self.size(object, 0)?.is_some() => {
                let elements = self.elements(object, start.saturating_add(count), 0)?;
                for (index, (key, value)) in elements.into_iter().enumerate().skip(start) {
                    let name = match key {
                        Some(key) => self.entry(key, "")?.text,
                        None => format!("[{index}]"),
                    };
                    found.push((name, self.entry(value, "")?));
                }
            }
            Handle::Object(object) => {
                let fields = self.fields_of(object, false)?;
                let ids: Vec<_> = fields.iter().map(|field| field.id).collect();
                let values = self.field_values(object.id, &ids)?;
                let some = fields.into_iter().zip(values).skip(start).take(count);
                for (field, value) in some {
                    found.push((field.name, self.entry(value, &field.signature)?));
                }
            }
        }
        Ok(found)
    }

    /// Come [`Self::show`], ma ciò che non si può leggere non nasconde il resto.
    fn entry(&mut self, value: Value, declared: &str) -> Result<Shown, Error> {
        match self.show(value, declared) {
            Err(error @ (Error::Refused(_) | Error::TooLarge | Error::Malformed)) => Ok(Shown {
                text: format!("({error})"),
                kind: type_name(declared),
                ..Shown::default()
            }),
            shown => shown,
        }
    }

    /// Le variabili che esistono in questo punto. `None` se la classe non ne ha i nomi.
    fn visible(&mut self, frame: &Frame) -> Result<Option<Vec<Local>>, Error> {
        let locals = self.locals(&frame.location)?;
        Ok(locals.map(|mut locals| {
            locals.retain(|local| local.name != "this" && local.visible(frame.location.index));
            locals.sort_by_key(|local| local.slot);
            locals
        }))
    }

    pub fn has_statics(&mut self, class: u64) -> Result<bool, Error> {
        Ok(visible_statics(&*self.class(class)?).next().is_some())
    }

    // --- Modifiche ---

    /// Cambia una delle voci date da [`Self::children`]. `frame` è dove valutare `text`.
    pub fn set(
        &mut self,
        handle: Handle,
        name: &str,
        text: &str,
        frame: Option<Frame>,
    ) -> Result<Shown, String> {
        let missing = || format!("«{name}» non esiste più");
        if name.starts_with(CAPTURED) {
            return Err(
                "è la copia di una variabile di un altro metodo: non si può cambiare".into(),
            );
        }
        let expression = java_eval::parse(text)?;
        let evaluate = |vm: &mut Self| java_eval::evaluate(&expression, &mut Scope { vm, frame });
        let (value, signature) = match handle {
            Handle::Locals(frame) => {
                let locals = self.visible(&frame)?.unwrap_or_default();
                let local = locals.into_iter().find(|local| local.name == name);
                let local = local.ok_or_else(|| match name {
                    "this" => "this non si può cambiare".into(),
                    _ => missing(),
                })?;
                let value = evaluate(self)?;
                let value = self.convert(value, &local.signature)?;
                self.set_local(&frame, local.slot, &value)?;
                (value, local.signature)
            }
            Handle::Statics(class) => {
                let fields = self.class(class)?;
                let field = visible_statics(&fields).find(|field| field.name == name);
                let field = field.ok_or_else(missing)?;
                let value = evaluate(self)?;
                let value = self.convert(value, &field.signature)?;
                self.set_static(class, field.id, &value)?;
                (value, field.signature.clone())
            }
            Handle::Object(array) if array.tag == b'[' => {
                let index = name
                    .strip_prefix('[')
                    .and_then(|name| name.strip_suffix(']'));
                let index = index.and_then(|index| index.parse::<usize>().ok());
                let index = index.ok_or_else(missing)?;
                if index >= self.array_length(array.id)? {
                    return Err(missing());
                }
                let signature = self.class_of_object(array)?.signature.clone();
                let inner = signature.strip_prefix('[').unwrap_or_default();
                let value = evaluate(self)?;
                let value = self.convert(value, inner)?;
                self.set_element(array.id, index, &value)?;
                (value, inner.to_owned())
            }
            Handle::Object(object) => {
                if self.size(object, 0)?.is_some() {
                    return Err("gli elementi di una collezione non si possono cambiare".into());
                }
                let fields = self.fields_of(object, false)?;
                let field = fields.into_iter().find(|field| field.name == name);
                let field = field.ok_or_else(missing)?;
                let value = evaluate(self)?;
                let value = self.convert(value, &field.signature)?;
                self.set_field(object.id, field.id, &value)?;
                (value, field.signature)
            }
        };
        Ok(self.show(value, &signature)?)
    }

    /// Un valore adatto a una variabile di questo tipo, con le conversioni che Java fa da sé
    /// e quelle delle costanti intere.
    fn convert(&mut self, value: java_eval::Value, signature: &str) -> Result<Value, String> {
        use java_eval::Value as Found;
        let text = match &value {
            Found::Text(text) => Some(text.clone()),
            _ => None,
        };
        let value = match value {
            Found::Object(object) if signature.len() == 1 => (Scope {
                vm: self,
                frame: None,
            })
            .unbox(object)?
            .unwrap_or(value),
            value => value,
        };
        let whole = match value {
            Found::Byte(value) => Some(value.into()),
            Found::Short(value) => Some(value.into()),
            Found::Char(value) => Some(value.into()),
            Found::Int(value) => Some(value.into()),
            Found::Long(value) if signature != "I" => Some(value),
            _ => None,
        };
        let wrong = || format!("il valore non è adatto al tipo {}", type_name(signature));
        let found = match (signature, &value) {
            ("Z", Found::Boolean(value)) => Some(Value::Boolean(*value)),
            ("F", Found::Float(value)) => Some(Value::Float(*value)),
            ("F", Found::Double(_)) => None,
            ("F", _) => whole.map(|value| Value::Float(value as f32)),
            ("D", Found::Float(value)) => Some(Value::Double((*value).into())),
            ("D", Found::Double(value)) => Some(Value::Double(*value)),
            ("D", _) => whole.map(|value| Value::Double(value as f64)),
            ("J", _) => whole.map(Value::Long),
            ("I", _) => whole.and_then(|value| Some(Value::Int(value.try_into().ok()?))),
            ("S", _) => whole.and_then(|value| Some(Value::Short(value.try_into().ok()?))),
            ("B", _) => whole.and_then(|value| Some(Value::Byte(value.try_into().ok()?))),
            ("C", _) => whole.and_then(|value| Some(Value::Char(value.try_into().ok()?))),
            (_, Found::Null) if signature.len() > 1 => {
                Some(Value::Object(Object { tag: b'L', id: 0 }))
            }
            ("Ljava/lang/String;" | "Ljava/lang/Object;" | "Ljava/lang/CharSequence;", _) => {
                match (text, &value) {
                    (Some(text), _) => Some(Value::Object(self.new_string(&text)?)),
                    (None, Found::Object(object)) if object.tag == b's' => {
                        Some(Value::Object(*object))
                    }
                    _ => None,
                }
            }
            (other, _) if other.len() > 1 => {
                return Err("si possono cambiare solo i valori primitivi e le stringhe".into());
            }
            _ => None,
        };
        found.ok_or_else(wrong)
    }

    // --- Nomi ---

    /// La classe, tra questa e quelle che estende, con questo campo statico.
    fn static_owner(&mut self, class: u64, name: &str) -> Result<Option<(u64, Field)>, Error> {
        for id in self.class(class)?.ancestors.clone() {
            let fields = self.class(id)?;
            let mut fields = fields.fields.iter().filter(|field| field.is_static());
            if let Some(field) = fields.find(|field| field.name == name) {
                return Ok(Some((id, field.clone())));
            }
        }
        Ok(None)
    }

    fn static_field(&mut self, class: u64, name: &str) -> Result<Option<Value>, Error> {
        match self.static_owner(class, name)? {
            Some((owner, field)) => Ok(self.static_values(owner, &[field.id])?.first().copied()),
            None => Ok(None),
        }
    }

    /// Come indicare un campo statico: il nome da solo, se non lo copre una variabile.
    pub fn static_expression(
        &mut self,
        frame: &Frame,
        class: u64,
        name: &str,
    ) -> Result<Option<String>, Error> {
        if let Some((Handle::Statics(owner), _)) = self.locate(frame, name)?
            && owner == class
        {
            return Ok(Some(name.to_owned()));
        }
        let signature = self.class(class)?.signature.clone();
        let path = signature.trim_start_matches('L').trim_end_matches(';');
        let path = path.replace(['/', '$'], ".");
        // Una classe anonima ha per nome un numero.
        let is_named = |part: &str| part.starts_with(|ch: char| ch.is_alphabetic() || ch == '_');
        Ok((path.split('.').all(is_named)).then(|| format!("{path}.{name}")))
    }

    /// Il valore di un nome da solo.
    fn lookup(&mut self, frame: &Frame, name: &str) -> Result<Option<Value>, Error> {
        if name == "this" {
            return Ok(self.this(frame)?.map(Value::Object));
        }
        match self.locate(frame, name)? {
            Some((Handle::Locals(frame), name)) => {
                let mut locals = self.visible(&frame)?.unwrap_or_default();
                locals.retain(|local| local.name == name);
                Ok(self.local_values(&frame, &locals)?.first().copied())
            }
            Some((Handle::Object(object), name)) => self.member(object, &name),
            Some((Handle::Statics(class), name)) => self.static_field(class, &name),
            None => Ok(None),
        }
    }

    /// Dove sta un nome da solo: una variabile, un campo o ciò che cattura una classe interna.
    fn locate(&mut self, frame: &Frame, name: &str) -> Result<Option<(Handle, String)>, Error> {
        if let Some(locals) = self.visible(frame)?
            && locals.iter().any(|local| local.name == name)
        {
            return Ok(Some((Handle::Locals(*frame), name.to_owned())));
        }
        let mut this = self.this(frame)?;
        let captured = format!("{CAPTURED}{name}");
        for _ in 0..DEEPEST {
            let Some(object) = this else { break };
            for name in [name, &captured] {
                if self.member(object, name)?.is_some() {
                    return Ok(Some((Handle::Object(object), name.to_owned())));
                }
            }
            // L'oggetto della classe che la contiene.
            let fields = self.fields_of(object, false)?;
            let outer = fields.iter().find(|field| field.name.starts_with("this$"));
            this = match outer {
                Some(outer) => {
                    let values = self.field_values(object.id, &[outer.id])?;
                    values.first().copied().and_then(crate::java_values::object)
                }
                None => None,
            };
        }
        if let Some((owner, _)) = self.static_owner(frame.location.class, name)? {
            return Ok(Some((Handle::Statics(owner), name.to_owned())));
        }
        let signature = self.class(frame.location.class)?.signature.clone();
        if !signature.contains('$') {
            return Ok(None);
        }
        // I campi statici delle classi esterne.
        let loaded = self.loaded()?;
        let mut outer = signature.trim_end_matches(';');
        while let Some((shorter, _)) = outer.rsplit_once('$') {
            outer = shorter;
            let wanted = format!("{outer};");
            let class = loaded.iter().find(|class| class.signature == wanted);
            if let Some(class) = class.filter(|class| class.prepared)
                && let Some((owner, _)) = self.static_owner(class.id, name)?
            {
                return Ok(Some((Handle::Statics(owner), name.to_owned())));
            }
        }
        Ok(None)
    }

    /// Una classe scritta come nel sorgente: con il package, oppure solo il nome.
    fn find_class(
        &mut self,
        frame: Option<&Frame>,
        names: &[String],
    ) -> Result<Option<u64>, Error> {
        let own = match frame {
            Some(frame) => self.class(frame.location.class)?.signature.clone(),
            None => String::new(),
        };
        let package = own.rsplit_once('/').map_or("L", |(package, _)| package);
        let outer = own.split(['$', ';']).next().unwrap_or_default().to_owned();
        let separator = if package == "L" { "" } else { "/" };
        let nested = names.join("$");
        let mut wanted = vec![
            format!("{outer}${nested};"),
            format!("{package}{separator}{nested};"),
            format!("Ljava/lang/{nested};"),
        ];
        // `it.prova.Main.Interna`: non si sa dove finisce il package.
        for split in 0..names.len() {
            let mut path = names[..split].join("/");
            if !path.is_empty() {
                path.push('/');
            }
            wanted.push(format!("L{path}{};", names[split..].join("$")));
        }
        let mut loaded = self.loaded()?;
        loaded.retain(|class| class.prepared);
        for wanted in wanted {
            if let Some(class) = loaded.iter().find(|class| class.signature == wanted) {
                return Ok(Some(class.id));
            }
        }
        // Di un altro package: gli `import` non si conoscono, quindi solo se è una sola.
        let end = format!("/{nested};");
        let matches: Vec<&Loaded> = (loaded.iter())
            .filter(|class| class.signature.ends_with(&end))
            .collect();
        Ok(match matches.as_slice() {
            [class] => Some(class.id),
            _ => None,
        })
    }
}

fn visible_statics(class: &Class) -> impl Iterator<Item = &Field> {
    // Per esempio `$assertionsDisabled` e `$VALUES`.
    let fields = class.fields.iter();
    fields.filter(|field| field.is_static() && !field.name.starts_with('$'))
}

fn primitive(value: Value) -> (java_eval::Value, &'static str) {
    use java_eval::Value as To;
    match value {
        Value::Void | Value::Object(_) => (To::Null, "void"),
        Value::Boolean(value) => (To::Boolean(value), "boolean"),
        Value::Byte(value) => (To::Byte(value), "byte"),
        Value::Char(value) => (To::Char(value), "char"),
        Value::Short(value) => (To::Short(value), "short"),
        Value::Int(value) => (To::Int(value), "int"),
        Value::Long(value) => (To::Long(value), "long"),
        Value::Float(value) => (To::Float(value), "float"),
        Value::Double(value) => (To::Double(value), "double"),
    }
}

fn from_vm(value: Value) -> java_eval::Value {
    match value {
        Value::Object(object) if object.id != 0 => java_eval::Value::Object(object),
        value => primitive(value).0,
    }
}

fn shorten(text: String) -> String {
    match text.char_indices().nth(LONGEST_TEXT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

fn quote(text: &str, mark: char) -> String {
    let mut found = String::from(mark);
    let mut chars = text.chars();
    for ch in chars.by_ref().take(LONGEST_TEXT) {
        match ch {
            '\n' => found.push_str("\\n"),
            '\r' => found.push_str("\\r"),
            '\t' => found.push_str("\\t"),
            '\\' => found.push_str("\\\\"),
            ch if ch == mark => {
                found.push('\\');
                found.push(ch);
            }
            ch if ch.is_control() => found.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => found.push(ch),
        }
    }
    found.push(mark);
    if chars.next().is_some() {
        found.push('…');
    }
    found
}

/// Da `[Ljava/util/Map$Entry;` a `Map.Entry[]`, senza package.
pub fn type_name(signature: &str) -> String {
    let inner = signature.trim_start_matches('[');
    let dimensions = signature.len() - inner.len();
    let name = match inner {
        "Z" => "boolean".to_owned(),
        "B" => "byte".into(),
        "C" => "char".into(),
        "S" => "short".into(),
        "I" => "int".into(),
        "J" => "long".into(),
        "F" => "float".into(),
        "D" => "double".into(),
        _ => {
            let name = inner.strip_prefix('L').unwrap_or(inner);
            let name = name.strip_suffix(';').unwrap_or(name);
            // Le classi delle lambda si chiamano `it/prova/Main$$Lambda.0x7f…`.
            if let Some((owner, _)) = name.split_once("$$Lambda") {
                let owner = owner.rsplit('/').next().unwrap_or_default();
                return format!("lambda di {}", owner.replace('$', "."));
            }
            let name = name.rsplit('/').next().unwrap_or_default();
            // `Main$1` è anonima: il numero non si può leggere come un nome.
            let mut readable = String::new();
            for (index, part) in name.split('$').enumerate() {
                if index > 0 {
                    let named = part.starts_with(|ch: char| !ch.is_ascii_digit());
                    readable.push(if named { '.' } else { '$' });
                }
                readable.push_str(part);
            }
            readable
        }
    };
    name + &"[]".repeat(dimensions)
}

/// Il punto del programma in cui si valuta un'espressione.
pub struct Scope<'a> {
    pub vm: &'a mut Vm,
    /// Senza, i nomi non significano nulla.
    pub frame: Option<Frame>,
}

impl World for Scope<'_> {
    fn path(&mut self, names: &[String]) -> Result<java_eval::Value, String> {
        let first = names.first().map(String::as_str).unwrap_or_default();
        let known = match &self.frame {
            Some(frame) => self.vm.lookup(frame, first)?,
            None => None,
        };
        if let Some(value) = known {
            return self.follow(from_vm(value), &names[1..]);
        }
        if first == "this" {
            return Err("qui non c'è this: il metodo è statico".into());
        }
        for end in (1..names.len()).rev() {
            let class = self.vm.find_class(self.frame.as_ref(), &names[..end])?;
            if let Some(class) = class
                && let Some(value) = self.vm.static_field(class, &names[end])?
            {
                return self.follow(from_vm(value), &names[end + 1..]);
            }
        }
        if let Some(frame) = &self.frame
            && self.vm.visible(frame)?.is_none()
        {
            return Err(format!(
                "«{first}» non si trova: la classe è compilata senza -g, che dà i nomi delle \
                 variabili"
            ));
        }
        Err(format!("«{}» non esiste qui", names.join(".")))
    }

    fn field(&mut self, object: Object, name: &str) -> Result<java_eval::Value, String> {
        if object.tag == b'[' && name == "length" {
            let length = self.vm.array_length(object.id)?;
            return Ok(java_eval::Value::Int(length as i32));
        }
        if let Some(value) = self.vm.member(object, name)? {
            return Ok(from_vm(value));
        }
        let class = self.vm.class_of(object.id)?;
        if let Some(value) = self.vm.static_field(class, name)? {
            return Ok(from_vm(value));
        }
        let class = type_name(&self.vm.class(class)?.signature);
        Err(format!("{class} non ha un campo «{name}»"))
    }

    fn index(&mut self, array: Object, index: i64) -> Result<java_eval::Value, String> {
        let outside =
            |length: usize| format!("l'indice {index} è fuori: ci sono {length} elementi");
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        if array.tag == b'[' {
            let length = self.vm.array_length(array.id)?;
            if index >= length {
                return Err(outside(length));
            }
            let values = self.vm.array_values(array.id, index, 1)?;
            return Ok(values
                .first()
                .map_or(java_eval::Value::Null, |v| from_vm(*v)));
        }
        Err(
            "solo gli array hanno un indice; gli elementi delle collezioni si vedono aprendole"
                .into(),
        )
    }

    fn text(&mut self, object: Object) -> Result<Option<String>, String> {
        Ok(match object.tag {
            b's' => Some(self.vm.string(object.id)?),
            _ => None,
        })
    }

    fn unbox(&mut self, object: Object) -> Result<Option<java_eval::Value>, String> {
        if object.tag != b'L' {
            return Ok(None);
        }
        let class = self.vm.class_of_object(object)?;
        Ok(self.vm.unwrap(object, &class)?.map(from_vm))
    }

    fn show(&mut self, object: Object) -> Result<String, String> {
        match object.tag {
            b's' => Ok(self.vm.string(object.id)?),
            _ => Ok(self.vm.show(Value::Object(object), "")?.text),
        }
    }
}

impl Scope<'_> {
    fn follow(
        &mut self,
        mut value: java_eval::Value,
        names: &[String],
    ) -> Result<java_eval::Value, String> {
        for name in names {
            value = match value {
                java_eval::Value::Object(object) => self.field(object, name)?,
                java_eval::Value::Null => {
                    return Err(format!("non si può leggere «{name}» di null"));
                }
                _ => return Err(format!("non si può leggere «{name}»: non è un oggetto")),
            };
        }
        Ok(value)
    }

    /// Cambia ciò che `target` indica.
    pub fn assign(&mut self, target: &str, value: &str) -> Result<Shown, String> {
        let (handle, name) = self.place(java_eval::parse(target)?)?;
        self.vm.set(handle, &name, value, self.frame)
    }

    /// Dove sta il valore che un'espressione indica.
    fn place(&mut self, target: Expression) -> Result<(Handle, String), String> {
        let (owner, name) = match target {
            Expression::Path(mut names) => {
                let name = names.pop().unwrap_or_default();
                let frame = self.frame.ok_or("manca il punto del programma")?;
                if names.is_empty() {
                    let found = self.vm.locate(&frame, &name)?;
                    return found.ok_or_else(|| format!("«{name}» non si può cambiare"));
                }
                if self.vm.lookup(&frame, &names[0])?.is_none()
                    && let Some(class) = self.vm.find_class(Some(&frame), &names)?
                    && let Some((owner, _)) = self.vm.static_owner(class, &name)?
                {
                    return Ok((Handle::Statics(owner), name));
                }
                (self.path(&names)?, name)
            }
            Expression::Field(owner, name) => (java_eval::evaluate(&owner, self)?, name),
            Expression::Index(array, index) => {
                let array = java_eval::evaluate(&array, self)?;
                let index = java_eval::evaluate(&index, self)?;
                (array, format!("[{}]", java_eval::plain(&index)))
            }
            _ => {
                return Err(
                    "solo variabili, campi ed elementi di array si possono cambiare".into(),
                );
            }
        };
        match owner {
            java_eval::Value::Object(object) => {
                if object.tag != b'['
                    && self.vm.member(object, &name)?.is_none()
                    && let class = self.vm.class_of(object.id)?
                    && let Some((owner, _)) = self.vm.static_owner(class, &name)?
                {
                    return Ok((Handle::Statics(owner), name));
                }
                Ok((Handle::Object(object), name))
            }
            java_eval::Value::Null => Err(format!("non si può cambiare «{name}» di null")),
            _ => Err(format!("«{name}» non si può cambiare")),
        }
    }

    /// Valuta e mostra.
    pub fn evaluate(&mut self, text: &str) -> Result<Shown, String> {
        let value = java_eval::evaluate(&java_eval::parse(text)?, self)?;
        Ok(match value {
            java_eval::Value::Object(object) => self.vm.show(Value::Object(object), "")?,
            java_eval::Value::Text(text) => Shown {
                text: quote(&text, '"'),
                kind: "String".into(),
                ..Shown::default()
            },
            java_eval::Value::Null => Shown {
                text: "null".into(),
                ..Shown::default()
            },
            value => {
                let text = java_eval::plain(&value);
                Shown {
                    kind: primitive_name(&value).into(),
                    text: match value {
                        java_eval::Value::Char(_) => quote(&text, '\''),
                        _ => text,
                    },
                    ..Shown::default()
                }
            }
        })
    }
}

fn primitive_name(value: &java_eval::Value) -> &'static str {
    use java_eval::Value::*;
    match value {
        Null | Object(_) | Text(_) => "",
        Boolean(_) => "boolean",
        Char(_) => "char",
        Byte(_) => "byte",
        Short(_) => "short",
        Int(_) => "int",
        Long(_) => "long",
        Float(_) => "float",
        Double(_) => "double",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_are_written_as_in_the_source() {
        for (signature, expected) in [
            ("I", "int"),
            ("[[J", "long[][]"),
            ("Ljava/lang/String;", "String"),
            ("[Ljava/util/Map$Entry;", "Map.Entry[]"),
            ("Lit/prova/Main$1;", "Main$1"),
            ("LMain$1Locale;", "Main$1Locale"),
            ("Lit/prova/Main$$Lambda.0x00007f;", "lambda di Main"),
            (
                "Lit/prova/Main$Interna$$Lambda$14;",
                "lambda di Main.Interna",
            ),
            ("", ""),
        ] {
            assert_eq!(type_name(signature), expected, "{signature}");
        }
    }

    #[test]
    fn texts_are_quoted_and_cut() {
        assert_eq!(quote("è \"a\"\n\0", '"'), "\"è \\\"a\\\"\\n\\u0000\"");
        assert_eq!(quote("'", '\''), "'\\''");
        let long = quote(&"è".repeat(LONGEST_TEXT + 1), '"');
        assert_eq!(long.chars().count(), LONGEST_TEXT + 3);
        assert!(long.ends_with("\"…"));
        assert_eq!(
            shorten("è".repeat(LONGEST_TEXT)).chars().count(),
            LONGEST_TEXT
        );
    }
}
