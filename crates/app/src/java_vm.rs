//! Ciò che si può chiedere a una JVM ferma o in esecuzione, con i comandi di [`crate::jdwp`].
//!
//! Le classi non cambiano dopo il caricamento: ciò che si sa di loro si conserva.

use std::{collections::HashMap, rc::Rc};

use crate::jdwp::{
    ABSENT_INFORMATION, Connection, Error, Location, Object, Reader, Sizes, Value, Writer,
};

// I gruppi di comandi.
const MACHINE: u8 = 1;
const TYPE: u8 = 2;
const CLASS: u8 = 3;
const METHOD: u8 = 6;
const OBJECT: u8 = 9;
const STRING: u8 = 10;
const THREAD: u8 = 11;
const GROUP: u8 = 12;
const ARRAY: u8 = 13;
const REQUEST: u8 = 15;
const FRAME: u8 = 16;

// Gli eventi che si possono chiedere.
pub const STEP: u8 = 1;
pub const BREAKPOINT: u8 = 2;
pub const EXCEPTION: u8 = 4;
pub const THREAD_START: u8 = 6;
pub const THREAD_DEATH: u8 = 7;
pub const CLASS_PREPARE: u8 = 8;
pub const VM_START: u8 = 90;
pub const VM_DEATH: u8 = 99;

// Chi si ferma quando arriva un evento.
pub const NOBODY: u8 = 0;
pub const EVENT_THREAD: u8 = 1;
pub const EVERYBODY: u8 = 2;

pub const STATIC: i32 = 0x8;
/// La classe ha già i suoi metodi.
const PREPARED: i32 = 2;
/// Una gerarchia più lunga non può che essere sbagliata.
const MOST_ANCESTORS: usize = 200;
/// Con i thread virtuali i loro inizi e le loro fini sarebbero troppi.
const FIRST_VIRTUAL: i32 = 21;

/// Le classi in cui un passo non entra.
const LIBRARIES: [&str; 5] = ["java.*", "javax.*", "jdk.*", "sun.*", "com.sun.*"];

#[derive(Debug, Clone, Copy)]
pub enum Depth {
    Into = 0,
    Over = 1,
    Out = 2,
}

#[derive(Debug)]
pub struct Class {
    /// Per esempio `Lit/prova/Main$Interna;`.
    pub signature: String,
    /// Dalla classe stessa a `Object`.
    pub ancestors: Vec<u64>,
    /// Solo i suoi, non quelli ereditati.
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub id: u64,
    pub name: String,
    pub signature: String,
    pub modifiers: i32,
}

impl Field {
    pub fn is_static(&self) -> bool {
        self.modifiers & STATIC != 0
    }
}

#[derive(Debug)]
pub struct Method {
    pub id: u64,
    pub name: String,
    pub signature: String,
}

#[derive(Debug)]
pub struct Loaded {
    pub kind: u8,
    pub id: u64,
    pub signature: String,
    pub prepared: bool,
}

/// Una variabile di un metodo, visibile solo in una parte del suo codice.
#[derive(Debug, Clone)]
pub struct Local {
    pub name: String,
    pub signature: String,
    pub slot: i32,
    start: u64,
    length: u64,
}

impl Local {
    pub fn visible(&self, index: u64) -> bool {
        index
            .checked_sub(self.start)
            .is_some_and(|inside| inside < self.length)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub thread: u64,
    pub id: u64,
    pub location: Location,
}

type Lines = Rc<Vec<(u64, i32)>>;

pub struct Vm {
    connection: Connection,
    version: i32,
    by_source_name: bool,
    classes: HashMap<u64, Rc<Class>>,
    methods: HashMap<u64, Rc<Vec<Method>>>,
    lines: HashMap<(u64, u64), Lines>,
    sources: HashMap<u64, Option<String>>,
    /// Se la classe ha i nomi delle variabili.
    described: HashMap<u64, bool>,
}

impl Vm {
    pub fn new(mut connection: Connection) -> Result<Self, Error> {
        let sizes = Sizes::read(&mut connection.request(MACHINE, 7, |_| {})?)?;
        connection.sizes = sizes;
        let mut version = connection.request(MACHINE, 1, |_| {})?;
        version.string()?;
        let version = version.i32()?;
        // Il diciannovesimo di un elenco di sì e no: `canUseSourceNameFilters`.
        let by_source_name = connection.request(MACHINE, 17, |_| {}).and_then(|mut can| {
            for _ in 0..18 {
                can.u8()?;
            }
            Ok(can.u8()? != 0)
        });
        Ok(Self {
            connection,
            version,
            by_source_name: by_source_name.unwrap_or(false),
            classes: HashMap::new(),
            methods: HashMap::new(),
            lines: HashMap::new(),
            sources: HashMap::new(),
            described: HashMap::new(),
        })
    }

    /// Per leggere un evento.
    pub fn reader(&self, data: Vec<u8>) -> Reader {
        Reader::new(data, self.connection.sizes)
    }

    fn ask(
        &mut self,
        set: u8,
        command: u8,
        write: impl FnOnce(&mut Writer),
    ) -> Result<Reader, Error> {
        self.connection.request(set, command, write)
    }

    // --- Esecuzione ---

    pub fn suspend(&mut self) -> Result<(), Error> {
        self.ask(MACHINE, 8, |_| {}).map(drop)
    }

    pub fn resume(&mut self) -> Result<(), Error> {
        self.ask(MACHINE, 9, |_| {}).map(drop)
    }

    pub fn resume_thread(&mut self, thread: u64) -> Result<(), Error> {
        let write = |data: &mut Writer| {
            data.object(thread);
        };
        self.ask(THREAD, 3, write).map(drop)
    }

    // --- Eventi ---

    fn request(
        &mut self,
        event: u8,
        policy: u8,
        filters: i32,
        write: impl FnOnce(&mut Writer),
    ) -> Result<i32, Error> {
        let write = |data: &mut Writer| {
            data.u8(event).u8(policy).i32(filters);
            write(data);
        };
        self.ask(REQUEST, 1, write)?.i32()
    }

    pub fn clear(&mut self, event: u8, request: i32) -> Result<(), Error> {
        let write = |data: &mut Writer| {
            data.u8(event).i32(request);
        };
        self.ask(REQUEST, 2, write).map(drop)
    }

    pub fn request_breakpoint(&mut self, location: &Location) -> Result<i32, Error> {
        self.request(BREAKPOINT, EVERYBODY, 1, |data| {
            data.u8(7).location(location);
        })
    }

    /// Fino alla prossima riga che non sia del JDK.
    pub fn request_step(&mut self, thread: u64, depth: Depth) -> Result<i32, Error> {
        let filters = LIBRARIES.len() as i32 + 2;
        self.request(STEP, EVERYBODY, filters, |data| {
            data.u8(10).object(thread).i32(1).i32(depth as i32);
            for pattern in LIBRARIES {
                data.u8(6).string(pattern);
            }
            // Ultimo: deve contare solo ciò che passa dagli altri.
            data.u8(1).i32(1);
        })
    }

    pub fn request_uncaught(&mut self) -> Result<i32, Error> {
        self.request(EXCEPTION, EVERYBODY, 1, |data| {
            data.u8(8).class(0).u8(0).u8(1);
        })
    }

    pub fn request_threads(&mut self) -> Result<(), Error> {
        let only_platform = self.version >= FIRST_VIRTUAL;
        for event in [THREAD_START, THREAD_DEATH] {
            self.request(event, NOBODY, only_platform.into(), |data| {
                if only_platform {
                    data.u8(13);
                }
            })?;
        }
        Ok(())
    }

    /// Le classi che nascono da un file, quando si caricano.
    pub fn request_classes(&mut self, file: &str, package: &str) -> Result<i32, Error> {
        let by_name = self.by_source_name;
        let filters = i32::from(by_name || !package.is_empty());
        self.request(CLASS_PREPARE, EVENT_THREAD, filters, |data| {
            if by_name {
                data.u8(12).string(file);
            } else if !package.is_empty() {
                data.u8(5).string(&format!("{package}.*"));
            }
        })
    }

    // --- Classi ---

    pub fn loaded(&mut self) -> Result<Vec<Loaded>, Error> {
        let mut data = self.ask(MACHINE, 3, |_| {})?;
        let mut found = Vec::new();
        for _ in 0..data.count()? {
            found.push(Loaded {
                kind: data.u8()?,
                id: data.class()?,
                signature: data.string()?,
                prepared: data.i32()? & PREPARED != 0,
            });
        }
        Ok(found)
    }

    pub fn class(&mut self, id: u64) -> Result<Rc<Class>, Error> {
        if let Some(class) = self.classes.get(&id) {
            return Ok(class.clone());
        }
        let write = |data: &mut Writer| {
            data.class(id);
        };
        let signature = self.ask(TYPE, 1, write)?.string()?;
        let mut data = self.ask(TYPE, 4, write)?;
        let mut fields = Vec::new();
        for _ in 0..data.count()? {
            fields.push(Field {
                id: data.field()?,
                name: data.string()?,
                signature: data.string()?,
                modifiers: data.i32()?,
            });
        }
        let mut ancestors = vec![id];
        let mut next = id;
        while ancestors.len() < MOST_ANCESTORS {
            // Le interfacce non ne hanno, e lo dicono con un errore.
            let parent = self.ask(CLASS, 1, |data| {
                data.class(next);
            });
            next = match parent {
                Ok(mut data) => data.class()?,
                Err(Error::Refused(_)) => 0,
                Err(error) => return Err(error),
            };
            if next == 0 {
                break;
            }
            ancestors.push(next);
        }
        let class = Rc::new(Class {
            signature,
            ancestors,
            fields,
        });
        self.classes.insert(id, class.clone());
        Ok(class)
    }

    pub fn methods(&mut self, class: u64) -> Result<Rc<Vec<Method>>, Error> {
        if let Some(methods) = self.methods.get(&class) {
            return Ok(methods.clone());
        }
        let mut data = self.ask(TYPE, 5, |data| {
            data.class(class);
        })?;
        let mut found = Vec::new();
        for _ in 0..data.count()? {
            found.push(Method {
                id: data.method()?,
                name: data.string()?,
                signature: data.string()?,
            });
            // Se è pubblico, statico e così via.
            data.i32()?;
        }
        let found = Rc::new(found);
        self.methods.insert(class, found.clone());
        Ok(found)
    }

    /// Il nome del file, se la classe lo ricorda.
    pub fn source_name(&mut self, class: u64) -> Result<Option<String>, Error> {
        if let Some(name) = self.sources.get(&class) {
            return Ok(name.clone());
        }
        let answer = self.ask(TYPE, 7, |data| {
            data.class(class);
        });
        let name = match answer {
            Ok(mut data) => Some(data.string()?),
            Err(Error::Refused(_)) => None,
            Err(error) => return Err(error),
        };
        self.sources.insert(class, name.clone());
        Ok(name)
    }

    /// Dove comincia ogni riga di un metodo. Vuoto se non si sa.
    pub fn lines(&mut self, class: u64, method: u64) -> Result<Lines, Error> {
        if let Some(lines) = self.lines.get(&(class, method)) {
            return Ok(lines.clone());
        }
        let answer = self.ask(METHOD, 1, |data| {
            data.class(class).method(method);
        });
        let mut lines = Vec::new();
        match answer {
            Ok(mut data) => {
                data.u64()?;
                data.u64()?;
                for _ in 0..data.count()? {
                    lines.push((data.u64()?, data.i32()?));
                }
            }
            // I metodi nativi e astratti non ne hanno.
            Err(Error::Refused(_)) => {}
            Err(error) => return Err(error),
        }
        lines.sort_unstable();
        let lines = Rc::new(lines);
        self.lines.insert((class, method), lines.clone());
        Ok(lines)
    }

    /// Zero se non si sa.
    pub fn line(&mut self, location: &Location) -> Result<i32, Error> {
        let lines = self.lines(location.class, location.method)?;
        // Nei metodi nativi il punto è -1, cioè oltre la fine: ma non hanno righe.
        let before = lines
            .iter()
            .rev()
            .find(|(index, _)| *index <= location.index);
        Ok(before.map_or(0, |(_, line)| *line))
    }

    /// I punti in cui comincia il codice di una riga. Più d'uno se sta in più metodi, come le
    /// lambda, o se il compilatore l'ha ripetuta, come nei `finally`.
    pub fn places(&mut self, kind: u8, class: u64, line: i32) -> Result<Vec<Location>, Error> {
        let mut found = Vec::new();
        for method in self.methods(class)?.iter() {
            let lines = self.lines(class, method.id)?;
            let mut before = None;
            for &(index, current) in lines.iter() {
                if current == line && before != Some(line) {
                    found.push(Location {
                        kind,
                        class,
                        method: method.id,
                        index,
                    });
                }
                before = Some(current);
            }
        }
        Ok(found)
    }

    // --- Thread e stack ---

    pub fn threads(&mut self) -> Result<Vec<u64>, Error> {
        let mut data = self.ask(MACHINE, 4, |_| {})?;
        (0..data.count()?).map(|_| data.object()).collect()
    }

    pub fn thread_name(&mut self, thread: u64) -> Result<String, Error> {
        let mut data = self.ask(THREAD, 1, |data| {
            data.object(thread);
        })?;
        data.string()
    }

    /// Vuoto se il thread è finito.
    pub fn thread_group(&mut self, thread: u64) -> Result<String, Error> {
        let mut data = self.ask(THREAD, 5, |data| {
            data.object(thread);
        })?;
        let group = data.object()?;
        if group == 0 {
            return Ok(String::new());
        }
        let mut data = self.ask(GROUP, 1, |data| {
            data.object(group);
        })?;
        data.string()
    }

    pub fn frame_count(&mut self, thread: u64) -> Result<usize, Error> {
        let mut data = self.ask(THREAD, 7, |data| {
            data.object(thread);
        })?;
        usize::try_from(data.i32()?).map_err(|_| Error::Malformed)
    }

    /// Chiederne oltre la fine è un errore.
    pub fn frames(&mut self, thread: u64, start: usize, count: usize) -> Result<Vec<Frame>, Error> {
        let mut data = self.ask(THREAD, 6, |data| {
            data.object(thread).i32(start as i32).i32(count as i32);
        })?;
        let mut found = Vec::new();
        for _ in 0..data.count()? {
            found.push(Frame {
                thread,
                id: data.frame()?,
                location: data.location()?,
            });
        }
        Ok(found)
    }

    /// `None` se la classe è compilata senza `-g`.
    pub fn locals(&mut self, location: &Location) -> Result<Option<Vec<Local>>, Error> {
        match self.variable_table(location.class, location.method) {
            Ok(found) => Ok(Some(found)),
            Err(Error::Refused(ABSENT_INFORMATION)) => {
                // Lo stesso errore vale per un metodo che non ha variabili.
                Ok(self.has_names(location.class)?.then(Vec::new))
            }
            // Un metodo nativo.
            Err(Error::Refused(_)) => Ok(Some(Vec::new())),
            Err(error) => Err(error),
        }
    }

    fn variable_table(&mut self, class: u64, method: u64) -> Result<Vec<Local>, Error> {
        let mut data = self.ask(METHOD, 2, |data| {
            data.class(class).method(method);
        })?;
        data.i32()?;
        let mut found = Vec::new();
        for _ in 0..data.count()? {
            found.push(Local {
                start: data.u64()?,
                name: data.string()?,
                signature: data.string()?,
                length: data.i32()?.max(0) as u64,
                slot: data.i32()?,
            });
        }
        Ok(found)
    }

    /// Con `-g` ogni costruttore ha almeno `this`: basta un metodo per saperlo.
    fn has_names(&mut self, class: u64) -> Result<bool, Error> {
        if let Some(known) = self.described.get(&class) {
            return Ok(*known);
        }
        let mut found = false;
        for method in self.methods(class)?.iter() {
            match self.variable_table(class, method.id) {
                Ok(_) => {
                    found = true;
                    break;
                }
                Err(Error::Refused(_)) => {}
                Err(error) => return Err(error),
            }
        }
        self.described.insert(class, found);
        Ok(found)
    }

    pub fn local_values(&mut self, frame: &Frame, locals: &[Local]) -> Result<Vec<Value>, Error> {
        let mut data = self.ask(FRAME, 1, |data| {
            data.object(frame.thread).frame(frame.id);
            data.i32(locals.len() as i32);
            for local in locals {
                let tag = local.signature.bytes().next().unwrap_or(b'L');
                data.i32(local.slot).u8(tag);
            }
        })?;
        values(&mut data, locals.len())
    }

    pub fn set_local(&mut self, frame: &Frame, slot: i32, value: &Value) -> Result<(), Error> {
        let write = |data: &mut Writer| {
            data.object(frame.thread).frame(frame.id).i32(1);
            data.i32(slot).value(value);
        };
        self.ask(FRAME, 2, write).map(drop)
    }

    /// `None` nei metodi statici e nativi.
    pub fn this(&mut self, frame: &Frame) -> Result<Option<Object>, Error> {
        let answer = self.ask(FRAME, 3, |data| {
            data.object(frame.thread).frame(frame.id);
        });
        match answer {
            Ok(mut data) => match data.value()? {
                Value::Object(object) if object.id != 0 => Ok(Some(object)),
                _ => Ok(None),
            },
            Err(Error::Refused(511)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    // --- Oggetti ---

    pub fn class_of(&mut self, object: u64) -> Result<u64, Error> {
        let mut data = self.ask(OBJECT, 1, |data| {
            data.object(object);
        })?;
        data.u8()?;
        data.class()
    }

    pub fn field_values(&mut self, object: u64, fields: &[u64]) -> Result<Vec<Value>, Error> {
        let mut data = self.ask(OBJECT, 2, |data| {
            data.object(object).i32(fields.len() as i32);
            for &field in fields {
                data.field(field);
            }
        })?;
        values(&mut data, fields.len())
    }

    pub fn static_values(&mut self, class: u64, fields: &[u64]) -> Result<Vec<Value>, Error> {
        let mut data = self.ask(TYPE, 6, |data| {
            data.class(class).i32(fields.len() as i32);
            for &field in fields {
                data.field(field);
            }
        })?;
        values(&mut data, fields.len())
    }

    pub fn set_field(&mut self, object: u64, field: u64, value: &Value) -> Result<(), Error> {
        let write = |data: &mut Writer| {
            data.object(object).i32(1).field(field).untagged(value);
        };
        self.ask(OBJECT, 3, write).map(drop)
    }

    pub fn set_static(&mut self, class: u64, field: u64, value: &Value) -> Result<(), Error> {
        let write = |data: &mut Writer| {
            data.class(class).i32(1).field(field).untagged(value);
        };
        self.ask(CLASS, 2, write).map(drop)
    }

    pub fn string(&mut self, object: u64) -> Result<String, Error> {
        let mut data = self.ask(STRING, 1, |data| {
            data.object(object);
        })?;
        data.string()
    }

    pub fn new_string(&mut self, text: &str) -> Result<Object, Error> {
        let mut data = self.ask(MACHINE, 11, |data| {
            data.string(text);
        })?;
        Ok(Object {
            tag: b's',
            id: data.object()?,
        })
    }

    pub fn array_length(&mut self, array: u64) -> Result<usize, Error> {
        let mut data = self.ask(ARRAY, 1, |data| {
            data.object(array);
        })?;
        usize::try_from(data.i32()?).map_err(|_| Error::Malformed)
    }

    /// Chiederne oltre la fine è un errore.
    pub fn array_values(
        &mut self,
        array: u64,
        start: usize,
        count: usize,
    ) -> Result<Vec<Value>, Error> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut data = self.ask(ARRAY, 2, |data| {
            data.object(array).i32(start as i32).i32(count as i32);
        })?;
        let tag = data.u8()?;
        let found = data.count()?;
        let read = |_| match crate::jdwp::is_object(tag) {
            true => data.value(),
            false => data.untagged(tag),
        };
        (0..found).map(read).collect()
    }

    pub fn set_element(&mut self, array: u64, index: usize, value: &Value) -> Result<(), Error> {
        let write = |data: &mut Writer| {
            data.object(array).i32(index as i32).i32(1).untagged(value);
        };
        self.ask(ARRAY, 3, write).map(drop)
    }

    /// Chiama un metodo senza argomenti, facendo girare solo `thread`, che dev'essere fermo per
    /// un evento. Da usare solo con metodi del JDK che non possono bloccarsi.
    pub fn call(
        &mut self,
        thread: u64,
        object: u64,
        class: u64,
        method: u64,
    ) -> Result<Value, Error> {
        const SINGLE_THREADED: i32 = 1;
        let mut data = self.ask(OBJECT, 6, |data| {
            data.object(object).object(thread);
            data.class(class).method(method);
            data.i32(0).i32(SINGLE_THREADED);
        })?;
        data.value()
    }
}

fn values(data: &mut Reader, expected: usize) -> Result<Vec<Value>, Error> {
    if data.count()? != expected {
        return Err(Error::Malformed);
    }
    (0..expected).map(|_| data.value()).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::jdwp::fake;

    #[test]
    fn classes_are_asked_by_file_only_if_the_jvm_can() {
        // Il diciannovesimo solo, poi tutti gli altri.
        for only in [true, false] {
            let asked = Arc::new(Mutex::new(Vec::new()));
            let filters = asked.clone();
            let connection = fake::connection(move |set, command, data| match (set, command) {
                (MACHINE, 17) => {
                    let can = (1..=32).map(|index| u8::from((index == 19) == only));
                    Ok(can.collect())
                }
                (REQUEST, 1) => {
                    filters.lock().unwrap().extend_from_slice(data);
                    Ok(fake::number(1))
                }
                _ => fake::greet(set, command),
            });
            let mut vm = Vm::new(connection).unwrap();
            assert_eq!(vm.request_classes("Main.java", "it.prova"), Ok(1));
            let (kind, text) = match only {
                true => (12, "Main.java"),
                false => (5, "it.prova.*"),
            };
            let mut expected = vec![CLASS_PREPARE, EVENT_THREAD, 0, 0, 0, 1, kind];
            expected.extend(fake::text(text));
            assert_eq!(*asked.lock().unwrap(), expected);
        }
    }
}
