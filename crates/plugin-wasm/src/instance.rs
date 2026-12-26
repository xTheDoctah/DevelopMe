//! Un modulo WebAssembly in esecuzione, con i suoi limiti.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use developme_plugin_api::{
    API_VERSION,
    external::{Call, Reply},
};
use wasmi::{
    Caller, Config, Engine, Error, Extern, Linker, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder, TrapCode, TypedFunc, TypedResumableCall, WasmParams, WasmResults,
};

use crate::actions;

/// Il file `.wasm` più grande accettato.
pub const MAX_MODULE: usize = 32 << 20;
/// La memoria che il modulo può occupare.
const MAX_MEMORY: usize = 128 << 20;
const MAX_TABLE: usize = 100_000;
/// La risposta più lunga, e il file più grande che si può leggere.
const MAX_MESSAGE: usize = 8 << 20;
/// Quanto può durare una chiamata.
const MAX_TIME: Duration = Duration::from_secs(2);
/// Istruzioni eseguite tra un controllo dell'orologio e l'altro: pochi millisecondi.
const STEP: u64 = 2_000_000;
/// Un'istruzione sola non può costare di più: riempire tutta la memoria costa meno.
const MAX_STEP: u64 = 50_000_000;
/// Nome del modulo da cui il plugin importa le funzioni dell'editor.
const HOST: &str = "fucina";

struct State {
    limits: StoreLimits,
    deadline: Instant,
    /// Il progetto in cui si possono leggere i file.
    project: Option<PathBuf>,
    /// La cartella in cui non si legge mai.
    forbidden: PathBuf,
    /// La risposta di `read_file`, finché il modulo non la prende con `take`.
    answer: Vec<u8>,
    /// Il messaggio di un panico del plugin.
    panic: Option<String>,
}

pub struct Instance {
    store: Store<State>,
    memory: Memory,
    allocate: TypedFunc<u32, u32>,
    call: TypedFunc<u32, u64>,
}

pub fn incompatible(version: u32) -> String {
    let advice = if version < API_VERSION {
        "serve una versione più recente del plugin"
    } else {
        "serve una versione più recente di Fucina"
    };
    format!("usa la versione {version} dell'API dei plugin, Fucina la {API_VERSION}: {advice}")
}

impl Instance {
    pub fn new(module: &[u8]) -> Result<Self, String> {
        if module.len() > MAX_MODULE {
            let limit = MAX_MODULE >> 20;
            return Err(format!("il file supera i {limit} MB"));
        }
        let mut config = Config::default();
        config
            .consume_fuel(true)
            // Verrebbe eseguita durante il caricamento, fuori dai controlli sul tempo.
            .allow_start_fn(false)
            .ignore_custom_sections(true);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, module)
            .map_err(|error| format!("non è un plugin valido: {error}"))?;
        let limits = StoreLimitsBuilder::new()
            .memory_size(MAX_MEMORY)
            .table_elements(MAX_TABLE)
            .instances(1)
            .memories(1)
            .tables(1)
            .trap_on_grow_failure(true)
            .build();
        let state = State {
            limits,
            deadline: Instant::now() + MAX_TIME,
            project: None,
            forbidden: PathBuf::new(),
            answer: Vec::new(),
            panic: None,
        };
        let mut store = Store::new(&engine, state);
        store.limiter(|state| &mut state.limits);
        store.set_fuel(STEP).map_err(|error| error.to_string())?;
        let instance = linker(&engine)
            .map_err(|error| error.to_string())?
            .instantiate_and_start(&mut store, &module)
            .map_err(|error| format!("non si può caricare: {error}"))?;
        // Prima di tutto: con un'altra versione potrebbe essere diverso anche il resto.
        let version = instance
            .get_typed_func::<(), u32>(&store, "fucina_api_version")
            .map_err(|_| "non è un plugin di Fucina")?;
        let missing = |_| "non è un plugin di Fucina completo".to_owned();
        let mut this = Self {
            memory: instance
                .get_memory(&store, "memory")
                .ok_or("non è un plugin di Fucina completo")?,
            allocate: instance
                .get_typed_func(&store, "fucina_alloc")
                .map_err(missing)?,
            call: instance
                .get_typed_func(&store, "fucina_call")
                .map_err(missing)?,
            store,
        };
        match this.run(version, ())? {
            API_VERSION => Ok(this),
            version => Err(incompatible(version)),
        }
    }

    /// Da dove può leggere la prossima chiamata.
    pub fn allow_reading(&mut self, project: Option<PathBuf>, forbidden: PathBuf) {
        let state = self.store.data_mut();
        state.project = project;
        state.forbidden = forbidden;
    }

    /// Manda un messaggio, con il testo del documento, e aspetta la risposta. Dopo un errore il modulo non si può più
    /// usare: la sua memoria può essere in uno stato qualsiasi.
    pub fn exchange(&mut self, call: &Call, text: &str) -> Result<Reply, String> {
        let mut message = serde_json::to_vec(call).map_err(|error| error.to_string())?;
        let json = message.len() as u32;
        message.extend_from_slice(text.as_bytes());
        self.store.data_mut().deadline = Instant::now() + MAX_TIME;
        let length = u32::try_from(message.len()).map_err(|error| error.to_string())?;
        let target = self.run(self.allocate, length)?;
        const OUTSIDE: &str = "ha indicato una zona di memoria che non esiste";
        self.memory
            .write(&mut self.store, target as usize, &message)
            .map_err(|_| OUTSIDE)?;
        let answer = self.run(self.call, json)?;
        let (start, length) = ((answer >> 32) as usize, answer as u32 as usize);
        if length > MAX_MESSAGE {
            return Err(format!(
                "ha dato una risposta oltre i {} MB",
                MAX_MESSAGE >> 20
            ));
        }
        let answer = (self.memory.data(&self.store))
            .get(start..start + length)
            .ok_or(OUTSIDE)?;
        serde_json::from_slice(answer)
            .map_err(|error| format!("ha dato una risposta non valida ({error})"))
    }

    /// Esegue una funzione un passo alla volta, controllando l'orologio.
    fn run<P: WasmParams, R: WasmResults>(
        &mut self,
        function: TypedFunc<P, R>,
        parameters: P,
    ) -> Result<R, String> {
        let store = &mut self.store;
        let started = store
            .set_fuel(STEP)
            .and_then(|()| function.call_resumable(&mut *store, parameters));
        let mut state = started.map_err(|error| describe(&error, store))?;
        loop {
            let paused = match state {
                TypedResumableCall::Finished(result) => return Ok(result),
                TypedResumableCall::HostTrap(trap) => {
                    return Err(describe(trap.host_error(), store));
                }
                TypedResumableCall::OutOfFuel(paused) => paused,
            };
            let needed = paused.required_fuel();
            if needed > MAX_STEP || Instant::now() >= store.data().deadline {
                return Err(too_long());
            }
            let resumed = store
                .set_fuel(STEP.max(needed))
                .and_then(|()| paused.resume(&mut *store));
            state = resumed.map_err(|error| describe(&error, store))?;
        }
    }
}

fn too_long() -> String {
    format!("non ha risposto entro {} secondi", MAX_TIME.as_secs())
}

fn describe(error: &Error, store: &mut Store<State>) -> String {
    if let Some(message) = store.data_mut().panic.take() {
        return message;
    }
    match error.as_trap_code() {
        Some(TrapCode::GrowthOperationLimited) => {
            format!("ha chiesto più di {} MB di memoria", MAX_MEMORY >> 20)
        }
        Some(TrapCode::StackOverflow) => "si è richiamato all'infinito".into(),
        Some(TrapCode::OutOfFuel) => too_long(),
        _ => error.to_string(),
    }
}

/// Tutto ciò che un modulo può chiedere direttamente. Se importa altro non si carica.
fn linker(engine: &Engine) -> Result<Linker<State>, Error> {
    let mut linker = Linker::new(engine);
    linker.func_wrap(HOST, "is_macos", || u32::from(cfg!(target_os = "macos")))?;
    linker.func_wrap(
        HOST,
        "read_file",
        |mut caller: Caller<State>, start: u32, length: u32| -> Result<u32, Error> {
            let answer = match received(&caller, start, length)? {
                Some(path) => read(caller.data(), Path::new(&path)),
                None => Err("percorso non valido".into()),
            };
            let answer = serde_json::to_vec(&answer).map_err(|e| Error::new(e.to_string()))?;
            let state = caller.data_mut();
            // Leggere non consuma istruzioni: il tempo va controllato anche qui.
            if Instant::now() >= state.deadline {
                return Err(Error::new(too_long()));
            }
            state.answer = answer;
            Ok(state.answer.len() as u32)
        },
    )?;
    linker.func_wrap(
        HOST,
        "take",
        |mut caller: Caller<State>, target: u32| -> Result<(), Error> {
            let memory = memory(&caller)?;
            let answer = std::mem::take(&mut caller.data_mut().answer);
            memory
                .write(&mut caller, target as usize, &answer)
                .map_err(|error| Error::new(error.to_string()))
        },
    )?;
    linker.func_wrap(
        HOST,
        "panicked",
        |mut caller: Caller<State>, start: u32, length: u32| -> Result<(), Error> {
            let message = received(&caller, start, length.min(1000))?;
            caller.data_mut().panic = message;
            Ok(())
        },
    )?;
    Ok(linker)
}

fn memory(caller: &Caller<State>) -> Result<Memory, Error> {
    caller
        .get_export("memory")
        .and_then(Extern::into_memory)
        .ok_or_else(|| Error::new("il modulo non ha memoria"))
}

/// Un testo passato dal modulo. `None` se non è UTF-8.
fn received(caller: &Caller<State>, start: u32, length: u32) -> Result<Option<String>, Error> {
    let start = start as usize;
    let bytes = memory(caller)?
        .data(caller)
        .get(start..start + length as usize)
        .ok_or_else(|| Error::new("zona di memoria inesistente"))?;
    Ok(str::from_utf8(bytes).ok().map(str::to_owned))
}

fn read(state: &State, path: &Path) -> Result<Option<String>, String> {
    let project = (state.project.as_deref())
        .ok_or("non si può leggere: manca un progetto aperto, o il permesso di leggerlo")?;
    let path = actions::resolve(project, path, &state.forbidden)?;
    let metadata = match fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    // Aprire altro, per esempio una pipe, potrebbe bloccare per sempre.
    if !metadata.is_file() {
        return Err("non è un file".into());
    }
    if metadata.len() > MAX_MESSAGE as u64 {
        return Err(format!("supera i {} MB", MAX_MESSAGE >> 20));
    }
    (fs::read_to_string(&path).map(Some)).map_err(|error| error.to_string())
}
