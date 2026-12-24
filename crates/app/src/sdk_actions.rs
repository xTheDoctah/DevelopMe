//! Scegliere e scaricare le versioni di Node e di Java del progetto.

use std::path::Path;

use gpui::{Context, Window};

use crate::{
    commands::{ChooseSdk, InstallSdk, UseSdk},
    console::ConsoleSpec,
    palette::PaletteItem,
    project::{self, ProjectFile},
    run::RunConfiguration,
    sdk::{self, JdkRelease, Kind, SYSTEM},
    workspace::Workspace,
};

/// Riconosce la fine di un download nel pannello Esecuzione.
pub const INSTALLED: &str = "sdk-installed";

/// Un'installazione in corso nel pannello Esecuzione.
pub struct Installing {
    kind: Kind,
    version: String,
    release: Option<JdkRelease>,
}

impl Workspace {
    /// Esegue un comando con le versioni volute dal progetto. Se ne manca una, propone
    /// di installarla invece di usare quella sbagliata.
    pub fn launch(
        &mut self,
        configuration: &RunConfiguration,
        project: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = project.join(&configuration.directory);
        let found = self
            .sdks
            .environment(project, &directory, &configuration.command);
        match found {
            Ok(environment) => {
                let spec = configuration.console(project, environment);
                self.run_in_console(spec, window, cx)
            }
            Err(missing) => {
                let kind = missing.kind;
                self.choose_sdk(&ChooseSdk { kind }, window, cx);
                let message = format!(
                    "{} chiede {} {}, che non è installato",
                    missing.file,
                    kind.title(),
                    missing.version
                );
                self.show(message, true, cx);
            }
        }
    }

    pub fn choose_sdk(&mut self, action: &ChooseSdk, window: &mut Window, cx: &mut Context<Self>) {
        let kind = action.kind;
        let Some(root) = self.project(cx) else {
            self.show("Apri prima un progetto", true, cx);
            return;
        };
        let file = ProjectFile::load(&root).unwrap_or_default();
        let wanted = sdk::wanted(kind, &file, &root, &root);
        let title = kind.title();
        let installed = self.sdks.installed(kind);
        let mut items = Vec::new();
        // La versione chiesta dal progetto è la prima da proporre, se manca.
        let missing = wanted.as_ref().filter(|(version, _)| {
            version != SYSTEM
                && self
                    .sdks
                    .environment(&root, &root, &title.to_lowercase())
                    .is_err()
        });
        if let Some((version, file)) = missing {
            items.push(PaletteItem {
                title: format!("Scarica {title} {version}").into(),
                source: format!("chiesto da {file}").into(),
                action: Box::new(InstallSdk {
                    kind,
                    version: version.clone(),
                }),
            });
        }
        items.extend(installed.iter().map(|sdk| {
            let chosen = wanted
                .as_ref()
                .is_some_and(|(version, _)| *version == sdk.version);
            PaletteItem {
                title: format!("{title} {}", sdk.version).into(),
                source: match chosen {
                    true => format!("{}, scelto", sdk.source).into(),
                    false => sdk.source.clone().into(),
                },
                action: Box::new(UseSdk {
                    kind,
                    version: Some(sdk.version.clone()),
                }),
            }
        }));
        items.push(PaletteItem {
            title: "Quello del sistema".into(),
            source: "ignora i file del progetto".into(),
            action: Box::new(UseSdk {
                kind,
                version: Some(SYSTEM.into()),
            }),
        });
        if file.node.is_some() && kind == Kind::Node || file.java.is_some() && kind == Kind::Java {
            items.push(PaletteItem {
                title: "Nessuna scelta".into(),
                source: format!("toglie la versione da {}", project::FILE).into(),
                action: Box::new(UseSdk {
                    kind,
                    version: None,
                }),
            });
        }
        self.close_overlays(window, cx);
        let palette = self.show_palette(items, format!("Versione di {title}"), window, cx);
        if kind == Kind::Node && !self.sdks.has_nvm() {
            self.show(
                "nvm non è installato: le istruzioni sono su github.com/nvm-sh/nvm",
                false,
                cx,
            );
            return;
        }
        // L'elenco di quelle scaricabili arriva dalla rete: intanto si sceglie tra le altre.
        cx.spawn(async move |this, cx| {
            let available = cx
                .background_executor()
                .spawn(async move { sdk::available(kind) });
            match available.await {
                Ok(available) => {
                    let items = available.into_iter().map(|(major, lts)| PaletteItem {
                        title: match kind {
                            Kind::Java => format!("Scarica Java {major}").into(),
                            Kind::Node => format!("Scarica Node {major}").into(),
                        },
                        source: match (kind, lts) {
                            (Kind::Java, true) => "Eclipse Temurin, LTS".into(),
                            (Kind::Java, false) => "Eclipse Temurin".into(),
                            (Kind::Node, true) => "nvm, LTS".into(),
                            (Kind::Node, false) => "nvm".into(),
                        },
                        action: Box::new(InstallSdk {
                            kind,
                            version: major.to_string(),
                        }) as _,
                    });
                    let items = items.collect();
                    palette
                        .update(cx, |palette, cx| palette.extend(items, cx))
                        .ok();
                }
                Err(error) => {
                    this.update(cx, |this, cx| {
                        let text = format!("Elenco dei download non disponibile: {error}");
                        this.show(text, true, cx)
                    })
                    .ok();
                }
            }
        })
        .detach();
    }

    pub fn use_sdk(&mut self, action: &UseSdk, _: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.project(cx) else {
            return;
        };
        let saved = ProjectFile::load(&root).and_then(|mut file| {
            if !project::exists(&root) {
                file.detect(&root);
            }
            match action.kind {
                Kind::Node => file.node = action.version.clone(),
                Kind::Java => file.java = action.version.clone(),
            }
            file.save(&root)
        });
        let title = action.kind.title();
        match (saved, action.version.as_deref()) {
            (Err(error), _) => self.show(error, true, cx),
            (Ok(()), None) => self.show(format!("{title}: nessuna versione scelta"), false, cx),
            (Ok(()), Some(SYSTEM)) => {
                self.show(format!("Il progetto usa {title} del sistema"), false, cx)
            }
            (Ok(()), Some(version)) => {
                self.show(format!("Il progetto usa {title} {version}"), false, cx)
            }
        }
        self.refresh_tree(cx);
        self.reload_configurations(cx);
    }

    pub fn install_sdk(
        &mut self,
        action: &InstallSdk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.installing.is_some() && self.console.read(cx).is_running() {
            self.show("Un'altra installazione è già in corso", true, cx);
            return;
        }
        let version = action.version.clone();
        if action.kind == Kind::Node {
            match self.sdks.install_node(&version) {
                Ok(process) => {
                    self.installing = Some(Installing {
                        kind: Kind::Node,
                        version: version.clone(),
                        release: None,
                    });
                    self.install_in_console(format!("Node {version}"), process, window, cx);
                }
                Err(error) => self.show(error, true, cx),
            }
            return;
        }
        let Some(major) = sdk::major(&version) else {
            self.show(format!("Versione di Java non valida: {version}"), true, cx);
            return;
        };
        let folder = self.sdks.jdks[0].clone();
        self.show(format!("Cerco l'ultimo JDK {major}…"), false, cx);
        cx.spawn_in(window, async move |this, cx| {
            let found = cx.background_executor().spawn({
                let folder = folder.clone();
                async move {
                    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
                    sdk::jdk_release(major)
                }
            });
            let found = found.await;
            this.update_in(cx, |this, window, cx| match found {
                Ok(release) => {
                    let title = format!("JDK {} ({} MB)", release.version, release.megabytes);
                    let process = release.download(&folder);
                    this.installing = Some(Installing {
                        kind: Kind::Java,
                        version: release.version.clone(),
                        release: Some(release),
                    });
                    this.install_in_console(title, process, window, cx);
                }
                Err(error) => this.show(format!("JDK non scaricato: {error}"), true, cx),
            })
            .ok();
        })
        .detach();
    }

    fn install_in_console(
        &mut self,
        title: String,
        mut process: developme_plugin_api::Process,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        process.callback = INSTALLED.into();
        let spec = ConsoleSpec {
            description: format!("Installazione di {title}"),
            title,
            process,
            plugin: None,
        };
        self.run_in_console(spec, window, cx);
    }

    /// Il download è finito: installa il JDK, se lo era, e sceglie la nuova versione.
    pub fn sdk_installed(&mut self, success: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(installing) = self.installing.take() else {
            return;
        };
        let title = installing.kind.title();
        let folder = self.sdks.jdks[0].clone();
        if !success {
            if let Some(release) = &installing.release {
                std::fs::remove_file(release.archive(&folder)).ok();
            }
            self.show(format!("{title} non installato"), true, cx);
            return;
        }
        let chosen = UseSdk {
            kind: installing.kind,
            version: Some(installing.version),
        };
        let Some(release) = installing.release else {
            self.use_sdk(&chosen, window, cx);
            return;
        };
        self.show("Controllo ed estraggo il JDK…", false, cx);
        cx.spawn_in(window, async move |this, cx| {
            let installed = cx
                .background_executor()
                .spawn(async move { release.install(&folder) });
            let installed = installed.await;
            this.update_in(cx, |this, window, cx| match installed {
                Ok(_) => this.use_sdk(&chosen, window, cx),
                Err(error) => this.show(error, true, cx),
            })
            .ok();
        })
        .detach();
    }
}
