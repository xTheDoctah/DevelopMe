//! I plugin esterni installati: i file `.wasm` nella cartella `plugins` e, in
//! `installed.json`, ciò che l'utente ha accettato di ciascuno.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use developme_plugin_api::{Manifest, Plugin, PluginHost, external::Permission};
use developme_plugin_wasm::{Health, MAX_MODULE, WasmPlugin, check_reserved};
use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::settings::{Settings, read_json, write_json};

/// Altri nomi che un plugin esterno non può prendere: l'editor, i suoi menu e i suoi pannelli.
const RESERVED: [&str; 12] = [
    "Fucina",
    "DevelopMe",
    "File",
    "Modifica",
    "Esegui",
    "Vista",
    "Plugin",
    "Impostazioni",
    "Progetto",
    "Cerca",
    "Esecuzione",
    "Terminale",
];

/// Ciò che l'utente ha accettato. Vale solo per il file con questa impronta.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Accepted {
    pub name: String,
    pub version: String,
    sha256: String,
    pub permissions: Vec<Permission>,
}

/// Un file esaminato, in attesa che l'utente lo accetti.
pub struct Candidate {
    pub manifest: Manifest,
    pub permissions: Vec<Permission>,
    /// Cosa sostituisce.
    pub installed: Option<Accepted>,
    /// Il contenuto già letto: è proprio questo che si installa, qualunque cosa succeda
    /// intanto al file.
    module: Vec<u8>,
    source: PathBuf,
}

#[derive(Default)]
pub struct ExternalPlugins {
    configuration: PathBuf,
    /// Nomi e identificatori dei plugin inclusi.
    reserved: Vec<String>,
    installed: BTreeMap<String, Accepted>,
    /// `installed.json` esiste ma non si legge: non va sovrascritto.
    unreadable: Option<String>,
    /// Perché un plugin installato non è partito.
    problems: BTreeMap<String, String>,
    /// Lo stato di quelli in esecuzione.
    running: BTreeMap<String, Health>,
}

impl Global for ExternalPlugins {}

/// Una riga dell'elenco nelle impostazioni.
pub struct Listed {
    pub id: String,
    pub accepted: Accepted,
    pub running: bool,
    pub problem: Option<String>,
    /// Il file non è quello accettato: si può esaminare e accettare di nuovo.
    pub changed: bool,
}

/// Carica i plugin installati e attivi. Richiede che [`Settings`] sia già caricato.
pub fn start(host: &mut PluginHost, cx: &mut App) {
    let settings = cx.global::<Settings>();
    let included = settings.plugins.iter();
    let mut reserved: Vec<_> = included
        .flat_map(|(id, name)| [id.clone(), name.clone()])
        .collect();
    reserved.extend(RESERVED.map(str::to_owned));
    let mut this = ExternalPlugins {
        configuration: settings.directory().to_owned(),
        reserved,
        ..ExternalPlugins::default()
    };
    match read_json(&this.index()) {
        Ok(installed) => this.installed = installed.unwrap_or_default(),
        Err(error) => this.unreadable = Some(format!("plugins/installed.json: {error}")),
    }
    let problems: Vec<_> = this.unreadable.clone().into_iter().collect();
    let ids: Vec<_> = this.installed.keys().cloned().collect();
    cx.set_global(this);
    cx.global_mut::<Settings>().problems.extend(problems);
    for id in ids {
        activate(&id, host, cx);
        let this = cx.global::<ExternalPlugins>();
        if let Some(problem) = this.problems.get(&id) {
            let problem = format!("{}: {problem}", this.installed[&id].name);
            cx.global_mut::<Settings>().problems.push(problem);
        }
    }
}

/// Avvia un plugin installato, se non è disattivato. Vero se è partito.
pub fn activate(id: &str, host: &mut PluginHost, cx: &mut App) -> bool {
    let preferences = cx.global::<Settings>().preferences();
    let disabled = preferences.disabled_plugins.contains(id);
    let memory = preferences.plugin_settings.get(id).cloned();
    let this = cx.global_mut::<ExternalPlugins>();
    this.running.remove(id);
    this.problems.remove(id);
    if disabled || !this.installed.contains_key(id) {
        return false;
    }
    let started = this.load(id).and_then(|mut plugin| {
        if let Some(memory) = memory {
            plugin.restore(&memory);
        }
        let health = plugin.health();
        host.register(Box::new(plugin))
            .map_err(|error| error.to_string())?;
        Ok(health)
    });
    match started {
        Ok(health) => {
            this.running.insert(id.to_owned(), health);
            true
        }
        Err(problem) => {
            this.problems.insert(id.to_owned(), problem);
            false
        }
    }
}

impl ExternalPlugins {
    fn directory(&self) -> PathBuf {
        self.configuration.join("plugins")
    }

    fn index(&self) -> PathBuf {
        self.directory().join("installed.json")
    }

    pub fn file(&self, id: &str) -> PathBuf {
        self.directory().join(format!("{id}.wasm"))
    }

    fn load(&self, id: &str) -> Result<WasmPlugin, String> {
        let accepted = &self.installed[id];
        let module = read_module(&self.file(id))?;
        if fingerprint(&module) != accepted.sha256 {
            return Err(CHANGED.into());
        }
        let mut plugin = WasmPlugin::load(&module, self.configuration.clone())?;
        if plugin.manifest().id != id {
            return Err("ora ha un altro identificatore".into());
        }
        // Un plugin incluso può essere arrivato dopo.
        check_reserved(&plugin.manifest(), &self.reserved)?;
        plugin.grant(&accepted.permissions)?;
        Ok(plugin)
    }

    pub fn list(&self) -> Vec<Listed> {
        let row = |(id, accepted): (&String, &Accepted)| {
            let health = self.running.get(id);
            let stopped = health.and_then(|health| health.borrow().clone());
            let stopped = stopped.map(|reason| format!("si è fermato: {reason}"));
            let problem = self.problems.get(id).cloned();
            Listed {
                id: id.clone(),
                accepted: accepted.clone(),
                running: health.is_some() && stopped.is_none(),
                changed: problem.as_deref() == Some(CHANGED),
                problem: problem.or(stopped),
            }
        };
        self.installed.iter().map(row).collect()
    }

    /// I file messi a mano nella cartella, che nessuno ha accettato.
    pub fn unknown(&self) -> Vec<PathBuf> {
        let entries = fs::read_dir(self.directory()).into_iter().flatten();
        let mut files: Vec<_> = entries
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "wasm")
            })
            .filter(|path| {
                let name = path.file_stem().and_then(|name| name.to_str());
                name.is_none_or(|name| !self.installed.contains_key(name))
            })
            .collect();
        files.sort();
        files
    }

    /// Esamina un file senza installarlo.
    pub fn inspect(&self, source: &Path) -> Result<Candidate, String> {
        let module = read_module(source)?;
        let plugin = WasmPlugin::load(&module, self.configuration.clone())?;
        let manifest = plugin.manifest();
        check_reserved(&manifest, &self.reserved)?;
        Ok(Candidate {
            permissions: plugin.permissions().to_vec(),
            installed: self.installed.get(&manifest.id).cloned(),
            manifest,
            module,
            source: source.to_owned(),
        })
    }

    /// Installa ciò che l'utente ha appena accettato.
    pub fn install(&mut self, candidate: Candidate) -> Result<(), String> {
        let id = candidate.manifest.id;
        let accepted = Accepted {
            name: candidate.manifest.name,
            version: candidate.manifest.version,
            sha256: fingerprint(&candidate.module),
            permissions: candidate.permissions,
        };
        let target = self.file(&id);
        let replace = || {
            fs::create_dir_all(self.directory())?;
            let temporary = target.with_extension("tmp");
            fs::write(&temporary, &candidate.module)?;
            fs::rename(&temporary, &target)
        };
        if let Some(error) = &self.unreadable {
            return Err(error.clone());
        }
        replace().map_err(|error| format!("{}: {error}", target.display()))?;
        // Se da qui qualcosa va storto l'impronta non corrisponde, e il plugin non parte.
        self.change(|installed| {
            installed.insert(id, accepted);
        })?;
        // Un file messo a mano nella cartella con un altro nome resterebbe tra gli sconosciuti.
        if candidate.source.parent() == target.parent() && candidate.source != target {
            fs::remove_file(&candidate.source).ok();
        }
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        let file = self.file(id);
        self.change(|installed| {
            installed.remove(id);
        })?;
        match fs::remove_file(&file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("{}: {error}", file.display()))
            }
            _ => Ok(()),
        }
    }

    fn change(
        &mut self,
        change: impl FnOnce(&mut BTreeMap<String, Accepted>),
    ) -> Result<(), String> {
        if let Some(error) = &self.unreadable {
            return Err(error.clone());
        }
        let mut installed = self.installed.clone();
        change(&mut installed);
        write_json(&self.index(), &installed)?;
        self.installed = installed;
        Ok(())
    }
}

const CHANGED: &str = "il file è cambiato da quando lo hai accettato";

fn read_module(path: &Path) -> Result<Vec<u8>, String> {
    let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("non è un file".into());
    }
    if metadata.len() > MAX_MODULE as u64 {
        return Err(format!("supera i {} MB", MAX_MODULE >> 20));
    }
    fs::read(path).map_err(|error| error.to_string())
}

fn fingerprint(module: &[u8]) -> String {
    let digest = Sha256::digest(module);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}
