//! Compila un plugin del workspace come file `.wasm`. Usato anche dai test dell'app.

use std::{
    fs,
    path::Path,
    process::Command,
    sync::{Mutex, PoisonError},
};

/// `name` è il nome del pacchetto.
pub fn build(name: &str, features: &[&str]) -> Vec<u8> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|folder| folder.join("rust-toolchain.toml").exists())
        .unwrap();
    // Una cartella propria: quella principale può essere occupata da un altro cargo.
    let target = root.join("target/plugins").join(features.join("-"));
    let status = Command::new(env!("CARGO"))
        .current_dir(root)
        .args(["rustc", "--quiet", "--locked", "--lib"])
        .args(["--crate-type", "cdylib", "--release"])
        .args(["--target", "wasm32-unknown-unknown"])
        .args(["--package", name, "--features", &features.join(",")])
        .arg("--target-dir")
        .arg(&target)
        // Opzioni pensate per il computer su cui girano i test.
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("CARGO_BUILD_TARGET")
        .status()
        .unwrap();
    assert!(status.success(), "{name} non si compila in WebAssembly");
    let file = format!("{}.wasm", name.replace('-', "_"));
    fs::read(target.join("wasm32-unknown-unknown/release").join(file)).unwrap()
}
