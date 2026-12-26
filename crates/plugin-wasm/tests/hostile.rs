//! Moduli scritti a mano, che il crate SDK non produrrebbe mai.

use std::path::PathBuf;

use developme_plugin_api::{
    API_VERSION, Command, DockSide, Manifest, Panel,
    external::{Description, Reply},
};
use developme_plugin_wasm::{MAX_MODULE, WasmPlugin, check_reserved};

/// Un modulo che risponde sempre `answer`.
fn module(version: u32, answer: &str, extra: &str) -> Vec<u8> {
    let data: String = answer.bytes().map(|byte| format!("\\{byte:02x}")).collect();
    let length = answer.len();
    let text = format!(
        r#"(module {extra}
            (memory (export "memory") 2)
            (data (i32.const 65536) "{data}")
            (func (export "fucina_api_version") (result i32) i32.const {version})
            (func (export "fucina_alloc") (param i32) (result i32) i32.const 0)
            (func (export "fucina_call") (param i32) (result i64)
                i64.const 65536 i64.const 32 i64.shl i64.const {length} i64.or))"#
    );
    wat::parse_str(text).unwrap()
}

fn load(module: &[u8]) -> Result<WasmPlugin, String> {
    WasmPlugin::load(module, PathBuf::new())
}

fn refused(module: &[u8], reason: &str) {
    let error = load(module).err().expect("il modulo è stato accettato");
    assert!(error.contains(reason), "{error}");
}

fn manifest() -> Manifest {
    Manifest {
        api_version: API_VERSION,
        id: "altro".into(),
        name: "Altro".into(),
        version: "1.0".into(),
        menu: false,
        commands: Vec::new(),
        panels: Vec::new(),
    }
}

fn described(change: impl FnOnce(&mut Manifest)) -> Vec<u8> {
    let mut manifest = manifest();
    change(&mut manifest);
    let reply = Reply {
        description: Some(Description {
            manifest,
            permissions: Vec::new(),
        }),
        result: Ok(Vec::new()),
        wants_typing: false,
    };
    module(API_VERSION, &serde_json::to_string(&reply).unwrap(), "")
}

#[test]
fn only_complete_modules_are_loaded() {
    assert!(load(&described(|_| {})).is_ok());
    refused(b"testo", "non è un plugin valido");
    refused(
        &wat::parse_str("(module)").unwrap(),
        "non è un plugin di Fucina",
    );
    refused(&vec![0; MAX_MODULE + 1], "32 MB");
    let version = module(API_VERSION + 1, "{}", "");
    refused(&version, "serve una versione più recente di Fucina");
    let version = module(API_VERSION - 1, "{}", "");
    refused(&version, "serve una versione più recente del plugin");
}

#[test]
fn invalid_answers_are_explained() {
    refused(&module(API_VERSION, "{ rotto", ""), "risposta non valida");
    refused(
        &module(API_VERSION, r#"{"altro": 1}"#, ""),
        "risposta non valida",
    );
    let far = r#"(module (memory (export "memory") 1)
        (func (export "fucina_api_version") (result i32) i32.const VERSION)
        (func (export "fucina_alloc") (param i32) (result i32) i32.const WHERE)
        (func (export "fucina_call") (param i32) (result i64) i64.const ANSWER))"#
        .replace("VERSION", &API_VERSION.to_string());
    for (place, answer, reason) in [
        ("-1", "0", "memoria che non esiste"),
        ("0", "0xffffffff00000010", "memoria che non esiste"),
        ("0", "0x00000000ffffffff", "8 MB"),
    ] {
        let text = far.replace("WHERE", place).replace("ANSWER", answer);
        refused(&wat::parse_str(text).unwrap(), reason);
    }
}

#[test]
fn modules_get_nothing_beyond_the_plugin_functions() {
    let wasi =
        r#"(import "wasi_snapshot_preview1" "random_get" (func (param i32 i32) (result i32)))"#;
    refused(&module(API_VERSION, "{}", wasi), "wasi_snapshot_preview1");
    let start = "(func $start (loop (br 0))) (start $start)";
    refused(&module(API_VERSION, "{}", start), "plugin");
    let memory = r#"(module (memory (export "memory") 65536))"#;
    refused(&wat::parse_str(memory).unwrap(), "non si può caricare");
}

#[test]
fn misleading_identities_are_refused() {
    refused(&described(|m| m.id = "a.b".into()), "identificatore");
    refused(&described(|m| m.name = "Gіt".into()), "lettere latine");
    refused(&described(|m| m.name = " ".into()), "nome");
    refused(&described(|m| m.version = "1\n2".into()), "versione");
    let command = |id: &str, title: &str| Command {
        id: id.into(),
        title: title.into(),
        default_keys: None,
        for_files: false,
    };
    let twice = vec![command("a", "A"), command("a", "B")];
    refused(&described(|m| m.commands = twice), "due volte");
    let hidden = vec![command("a", "A\u{202e}B")];
    refused(&described(|m| m.commands = hidden), "invisibili");
    let panel = |title: &str, icon: &str| Panel {
        id: "a".into(),
        title: title.into(),
        icon: icon.into(),
        side: DockSide::Left,
        default_keys: None,
    };
    let icon = r#"<svg><image href="/etc/passwd"/></svg>"#;
    refused(&described(|m| m.panels = vec![panel("A", icon)]), "icona");

    let reserved = ["git", "Claude", "Modello locale"].map(str::to_owned);
    let check = |change: fn(&mut Manifest)| {
        let mut manifest = manifest();
        change(&mut manifest);
        check_reserved(&manifest, &reserved)
    };
    assert!(check(|m| m.id = "git".into()).is_err());
    assert!(check(|m| m.name = "CIaude".into()).is_err());
    assert!(check(|m| m.name = "Clàude.".into()).is_err());
    assert!(check(|m| m.name = "Modello-Locale".into()).is_err());
    assert!(check(|m| m.name = "Git esteso".into()).is_ok());
}
