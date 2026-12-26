//! La parte del plugin che parla con l'editor, dentro il file `.wasm`.

use std::{cell::RefCell, path::Path, sync::Once};

use developme_plugin_api::{
    Plugin,
    external::{Call, Description, Permission, Reply},
};

mod host {
    #[link(wasm_import_module = "fucina")]
    unsafe extern "C" {
        /// Prepara un `Result<Option<String>, String>` in JSON e ne restituisce la lunghezza.
        pub fn read_file(path: *const u8, length: usize) -> usize;
        /// Copia in `target` ciò che ha preparato `read_file`.
        pub fn take(target: *mut u8);
        pub fn is_macos() -> u32;
        /// Il motivo per cui il plugin sta per fermarsi.
        pub fn panicked(message: *const u8, length: usize);
    }
}

thread_local! {
    static PLUGIN: RefCell<Option<Box<dyn Plugin>>> = const { RefCell::new(None) };
    static INPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Lo spazio in cui l'editor scrive il prossimo messaggio.
pub fn allocate(length: usize) -> *mut u8 {
    INPUT.with_borrow_mut(|input| {
        *input = vec![0; length];
        input.as_mut_ptr()
    })
}

/// Esegue il messaggio appena ricevuto: `json` byte di JSON, poi il testo del documento. Restituisce posizione e lunghezza della risposta,
/// nei 32 bit alti e in quelli bassi.
pub fn call(
    json: usize,
    create: impl FnOnce() -> Box<dyn Plugin>,
    permissions: &[Permission],
) -> u64 {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let message = info.to_string();
            // SAFETY: il puntatore e la lunghezza sono quelli di `message`.
            unsafe { host::panicked(message.as_ptr(), message.len()) }
        }))
    });
    let mut input = INPUT.take();
    let text = input.split_off(json);
    let mut call: Call = serde_json::from_slice(&input).expect("messaggio non valido");
    if let Some(document) = call.document_mut() {
        document.text = String::from_utf8(text).expect("testo non valido");
    }
    let reply = PLUGIN.with_borrow_mut(|plugin| {
        let plugin = plugin.get_or_insert_with(create);
        reply(plugin.as_mut(), call, permissions)
    });
    let output = serde_json::to_vec(&reply).expect("risposta non rappresentabile in JSON");
    OUTPUT.with_borrow_mut(|stored| {
        *stored = output;
        (stored.as_ptr() as u64) << 32 | stored.len() as u64
    })
}

fn reply(plugin: &mut dyn Plugin, call: Call, permissions: &[Permission]) -> Reply {
    let mut description = None;
    let result = match call {
        Call::Describe => {
            description = Some(Description {
                manifest: plugin.manifest(),
                permissions: permissions.to_vec(),
            });
            Ok(Vec::new())
        }
        Call::Restore(memory) => {
            plugin.restore(&memory);
            Ok(Vec::new())
        }
        Call::Typing(document) => plugin.on_typing(&document),
        Call::Command { command, document } => plugin.run_command(&command, &document),
        Call::Event { event, document } => plugin.on_event(event, &document),
        Call::Response {
            callback,
            response,
            document,
        } => plugin.on_response(&callback, response, &document),
        Call::Task { text, document } => plugin.on_task(&text, &document),
        Call::Panel {
            panel,
            event,
            document,
        } => plugin.on_panel(&panel, event, &document),
    };
    Reply {
        description,
        result,
        wants_typing: plugin.wants_typing(),
    }
}

pub fn read_file(path: &Path) -> Result<Option<String>, String> {
    let path = path.to_str().ok_or("percorso non valido")?;
    // SAFETY: il puntatore e la lunghezza sono quelli di `path`. Poi l'editor scrive proprio
    // `length` byte, quanti ne ha `answer`.
    let answer = unsafe {
        let length = host::read_file(path.as_ptr(), path.len());
        let mut answer = vec![0; length];
        host::take(answer.as_mut_ptr());
        answer
    };
    serde_json::from_slice(&answer).map_err(|error| error.to_string())?
}

pub fn is_macos() -> bool {
    // SAFETY: non riceve nulla e restituisce un numero.
    unsafe { host::is_macos() != 0 }
}
