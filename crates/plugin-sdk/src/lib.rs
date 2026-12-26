//! Per scrivere un plugin che si può sia includere nell'editor sia compilare in un file
//! `.wasm`, da installare in Impostazioni, Plugin.
//!
//! Il plugin implementa [`Plugin`] e si dichiara con [`export_plugin!`], insieme ai permessi
//! che gli servono:
//!
//! ```
//! use developme_plugin_sdk::{Action, DocumentSnapshot, Manifest, Plugin, export_plugin};
//!
//! #[derive(Default)]
//! struct Saluto;
//!
//! impl Plugin for Saluto {
//!     fn manifest(&self) -> Manifest {
//!         todo!()
//!     }
//!
//!     fn run_command(&mut self, _: &str, _: &DocumentSnapshot) -> Result<Vec<Action>, String> {
//!         Ok(vec![Action::ShowMessage("Ciao".into())])
//!     }
//! }
//!
//! export_plugin!(Saluto::default(), []);
//! ```
//!
//! Un file `.wasm` non può usare `std::fs`, `std::net`, `std::process` né `std::time`: i file
//! del progetto si leggono con [`read_file`], tutto il resto si chiede con le [`Action`].

use std::path::Path;

pub use developme_plugin_api::*;

#[doc(hidden)]
#[cfg(target_arch = "wasm32")]
pub mod runtime;

/// Legge un file di testo. `None` se non esiste.
///
/// In un plugin esterno serve [`external::Permission::ReadProject`], il file deve stare nel
/// progetto e un percorso relativo parte da lì.
#[cfg(target_arch = "wasm32")]
pub fn read_file(path: &Path) -> Result<Option<String>, String> {
    runtime::read_file(path)
}

/// Legge un file di testo. `None` se non esiste.
///
/// In un plugin esterno serve [`external::Permission::ReadProject`], il file deve stare nel
/// progetto e un percorso relativo parte da lì.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_file(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// Se l'editor gira su macOS, dove le scorciatoie usano cmd. In un file `.wasm`
/// `cfg!(target_os)` non lo dice.
pub fn is_macos() -> bool {
    #[cfg(target_arch = "wasm32")]
    return runtime::is_macos();
    #[cfg(not(target_arch = "wasm32"))]
    return cfg!(target_os = "macos");
}

/// Rende il plugin caricabile da un file `.wasm`. Compilato insieme all'editor non fa nulla.
///
/// Il primo argomento crea il plugin, il secondo elenca i permessi: nomi di
/// [`external::Permission`], per esempio `[ReadProject, Assign]`.
#[macro_export]
macro_rules! export_plugin {
    ($plugin:expr, [$($permission:ident),* $(,)?]) => {
        #[cfg(target_arch = "wasm32")]
        const _: () = {
            #[unsafe(no_mangle)]
            extern "C" fn fucina_api_version() -> u32 {
                $crate::API_VERSION
            }

            #[unsafe(no_mangle)]
            extern "C" fn fucina_alloc(length: usize) -> *mut u8 {
                $crate::runtime::allocate(length)
            }

            #[unsafe(no_mangle)]
            extern "C" fn fucina_call(json: usize) -> u64 {
                $crate::runtime::call(
                    json,
                    || ::std::boxed::Box::new($plugin),
                    &[$($crate::external::Permission::$permission),*],
                )
            }
        };
        // Così gli errori si vedono anche senza compilare in WebAssembly.
        #[cfg(not(target_arch = "wasm32"))]
        const _: (
            fn() -> ::std::boxed::Box<dyn $crate::Plugin>,
            &[$crate::external::Permission],
        ) = (
            || ::std::boxed::Box::new($plugin),
            &[$($crate::external::Permission::$permission),*],
        );
    };
}
