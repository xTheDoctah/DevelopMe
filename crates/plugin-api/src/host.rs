use std::{collections::HashSet, fmt};

use crate::{
    API_VERSION, Action, Command, DocumentSnapshot, Event, Manifest, Panel, PanelEvent, Plugin,
    Response,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterError {
    IncompatibleApi { plugin: String, version: u32 },
    DuplicatePlugin(String),
    DuplicateCommand { plugin: String, command: String },
}

impl fmt::Display for RegisterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IncompatibleApi { plugin, version } => write!(
                f,
                "il plugin {plugin} usa l'API {version}, l'editor la {API_VERSION}"
            ),
            Self::DuplicatePlugin(plugin) => write!(f, "plugin già registrato: {plugin}"),
            Self::DuplicateCommand { plugin, command } => {
                write!(
                    f,
                    "il plugin {plugin} dichiara due volte il comando {command}"
                )
            }
        }
    }
}

impl std::error::Error for RegisterError {}

#[derive(Default)]
pub struct PluginHost {
    plugins: Vec<(Manifest, Box<dyn Plugin>)>,
}

impl PluginHost {
    pub fn register(&mut self, plugin: Box<dyn Plugin>) -> Result<(), RegisterError> {
        let manifest = plugin.manifest();
        if manifest.api_version != API_VERSION {
            return Err(RegisterError::IncompatibleApi {
                plugin: manifest.id,
                version: manifest.api_version,
            });
        }
        if self
            .plugins
            .iter()
            .any(|(known, _)| known.id == manifest.id)
        {
            return Err(RegisterError::DuplicatePlugin(manifest.id));
        }
        let mut seen = HashSet::new();
        if let Some(command) = manifest
            .commands
            .iter()
            .find(|command| !seen.insert(&command.id))
        {
            return Err(RegisterError::DuplicateCommand {
                command: command.id.clone(),
                plugin: manifest.id.clone(),
            });
        }
        self.plugins.push((manifest, plugin));
        Ok(())
    }

    /// Toglie un plugin. Falso se non c'era.
    pub fn unregister(&mut self, plugin: &str) -> bool {
        let before = self.plugins.len();
        self.plugins.retain(|(manifest, _)| manifest.id != plugin);
        self.plugins.len() < before
    }

    pub fn contains(&self, plugin: &str) -> bool {
        self.plugins
            .iter()
            .any(|(manifest, _)| manifest.id == plugin)
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// I comandi di tutti i plugin, ciascuno con il manifest di chi lo offre.
    pub fn commands(&self) -> impl Iterator<Item = (&Manifest, &Command)> {
        self.plugins.iter().flat_map(|(manifest, _)| {
            manifest
                .commands
                .iter()
                .map(move |command| (manifest, command))
        })
    }

    pub fn run_command(
        &mut self,
        plugin: &str,
        command: &str,
        document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        let (manifest, plugin) = self.find(plugin)?;
        if !manifest.commands.iter().any(|known| known.id == command) {
            return Err(format!("{}: comando sconosciuto: {command}", manifest.name));
        }
        plugin
            .run_command(command, document)
            .map_err(|error| format!("{}: {error}", manifest.name))
    }

    pub fn panels(&self) -> impl Iterator<Item = (&Manifest, &Panel)> {
        self.plugins
            .iter()
            .flat_map(|(manifest, _)| manifest.panels.iter().map(move |panel| (manifest, panel)))
    }

    pub fn panel_event(
        &mut self,
        plugin: &str,
        panel: &str,
        event: PanelEvent,
        document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        let (manifest, plugin) = self.find(plugin)?;
        plugin
            .on_panel(panel, event, document)
            .map_err(|error| format!("{}: {error}", manifest.name))
    }

    pub fn wants_typing(&self) -> bool {
        self.plugins.iter().any(|(_, plugin)| plugin.wants_typing())
    }

    /// Le risposte di ogni plugin interessato, con il suo identificatore.
    pub fn typing(
        &mut self,
        document: &DocumentSnapshot,
    ) -> Vec<(String, Result<Vec<Action>, String>)> {
        let interested = self.plugins.iter_mut();
        let interested = interested.filter(|(_, plugin)| plugin.wants_typing());
        interested
            .map(|(manifest, plugin)| {
                let response = plugin.on_typing(document);
                let response = response.map_err(|error| format!("{}: {error}", manifest.name));
                (manifest.id.clone(), response)
            })
            .collect()
    }

    fn find(&mut self, plugin: &str) -> Result<&mut (Manifest, Box<dyn Plugin>), String> {
        self.plugins
            .iter_mut()
            .find(|(manifest, _)| manifest.id == plugin)
            .ok_or_else(|| format!("plugin sconosciuto: {plugin}"))
    }

    pub fn respond(
        &mut self,
        plugin: &str,
        callback: &str,
        response: Response,
        document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        let (manifest, plugin) = self.find(plugin)?;
        plugin
            .on_response(callback, response, document)
            .map_err(|error| format!("{}: {error}", manifest.name))
    }

    /// Consegna a `assistant` un compito deciso da un altro plugin.
    pub fn assign(
        &mut self,
        assistant: &str,
        text: &str,
        document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        let (manifest, plugin) = self.find(assistant).map_err(|_| {
            format!("l'assistente {assistant} non è attivo: si attiva in Impostazioni, Plugin")
        })?;
        plugin
            .on_task(text, document)
            .map_err(|error| format!("{}: {error}", manifest.name))
    }

    /// Consegna l'evento a un solo plugin.
    pub fn emit_to(
        &mut self,
        plugin: &str,
        event: Event,
        document: &DocumentSnapshot,
    ) -> Result<Vec<Action>, String> {
        let (manifest, plugin) = self.find(plugin)?;
        plugin
            .on_event(event, document)
            .map_err(|error| format!("{}: {error}", manifest.name))
    }

    /// Consegna l'evento a un plugin alla volta. `apply` riceve ogni risposta e
    /// restituisce il documento aggiornato, che è quello visto dal plugin successivo.
    pub fn emit(
        &mut self,
        event: Event,
        mut document: DocumentSnapshot,
        mut apply: impl FnMut(&Manifest, Result<Vec<Action>, String>) -> DocumentSnapshot,
    ) {
        for (manifest, plugin) in &mut self.plugins {
            let response = plugin
                .on_event(event, &document)
                .map_err(|error| format!("{}: {error}", manifest.name));
            if response.as_ref().is_ok_and(Vec::is_empty) {
                continue;
            }
            document = apply(manifest, response);
        }
    }
}
