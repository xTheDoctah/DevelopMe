//! Scegliere, scaricare e aggiungere le versioni di Java, Node e npm.

use std::path::Path;

use gpui::{
    Context, Entity, FocusHandle, Focusable, PathPromptOptions, Subscription, Window, prelude::*,
};

use crate::{
    commands::{AddSdk, ChooseSdk, DownloadSdk, OpenSdks, UseSdk},
    dropdown::Row,
    palette::PaletteItem,
    project::{self, ProjectFile},
    run::RunConfiguration,
    sdk::{self, Installed, Kind, SYSTEM, Sdks},
    sdk_dialog::{SdkDialog, SdkDialogEvent},
    workspace::Workspace,
};

/// I valori delle azioni in fondo alla tendina delle versioni.
pub const DOWNLOAD: &str = "download";
pub const ADD: &str = "add";

/// La finestra del download, e dove torna il cursore quando si chiude.
pub struct Downloading {
    pub view: Entity<SdkDialog>,
    back: Option<FocusHandle>,
    _subscription: Subscription,
}

/// Le voci di una tendina: ciò che varrebbe senza scegliere, le versioni trovate e le azioni. Il
/// valore vuoto non scrive niente nel progetto.
pub fn rows(kind: Kind, sdks: &Sdks, system: Option<&Installed>) -> Vec<Row> {
    let system = |value: &str| {
        let detail = system.map(|sdk| format!("{} · {}", sdk.version, sdk.home.display()));
        Row::choice(value, "Quello del sistema", detail.unwrap_or_default())
    };
    let mut rows = match sdks.registry().chosen(kind) {
        Some(version) => vec![
            Row::choice("", "Predefinito", version.to_owned()),
            system(SYSTEM),
        ],
        None => vec![system("")],
    };
    for sdk in sdks.installed(kind) {
        let value = sdks.choice(kind, &sdk);
        if !rows.iter().any(|row| row.value == value) {
            let detail = format!("{} · {}", sdk.source, sdk.home.display());
            rows.push(Row::choice(value, sdk.version, detail));
        }
    }
    rows.extend(actions(kind));
    rows
}

pub fn actions(kind: Kind) -> [Row; 2] {
    let package = kind.package();
    let download = Row {
        apart: true,
        ..Row::action(DOWNLOAD, format!("Scarica {package}…"))
    };
    let add = Row::action(ADD, format!("Aggiungi {package} dal disco…"));
    [download, add]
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

    /// Le versioni tra cui scegliere per il progetto. La rete non serve: l'elenco di quelle da
    /// scaricare lo chiede la sua finestra.
    pub fn choose_sdk(&mut self, action: &ChooseSdk, window: &mut Window, cx: &mut Context<Self>) {
        let kind = action.kind;
        let Some(root) = self.project(cx) else {
            self.show("Apri prima un progetto", true, cx);
            return;
        };
        let file = ProjectFile::load(&root).unwrap_or_default();
        let (title, package) = (kind.title(), kind.package());
        let used = self.sdks.used(kind, &file, &root, &root);
        let mut items = Vec::new();
        // La versione chiesta dal progetto è la prima da proporre, se manca.
        if let Err(missing) = &used {
            items.push(PaletteItem {
                title: format!("Scarica {package} {}…", missing.version).into(),
                source: format!("chiesto da: {}", missing.file).into(),
                action: Box::new(DownloadSdk {
                    kind,
                    version: Some(missing.version.clone()),
                }),
            });
        }
        let chosen = match &used {
            Ok(sdk::Used::Version(sdk)) => Some(&sdk.home),
            _ => None,
        };
        items.extend(self.sdks.installed(kind).iter().map(|sdk| {
            let place = format!("{} · {}", sdk.source, sdk.home.display());
            PaletteItem {
                title: format!("{title} {}", sdk.version).into(),
                source: match chosen == Some(&sdk.home) {
                    true => format!("in uso · {place}").into(),
                    false => place.into(),
                },
                action: Box::new(UseSdk {
                    kind,
                    version: Some(self.sdks.choice(kind, sdk)),
                }),
            }
        }));
        items.push(PaletteItem {
            title: match kind {
                Kind::Npm => "Quello incluso in Node".into(),
                _ => "Quello del sistema".into(),
            },
            source: "ignora i file del progetto e il predefinito".into(),
            action: Box::new(UseSdk {
                kind,
                version: Some(SYSTEM.into()),
            }),
        });
        let written = match kind {
            Kind::Java => &file.java,
            Kind::Node => &file.node,
            Kind::Npm => &file.npm,
        };
        if written.is_some() {
            items.push(PaletteItem {
                title: "Nessuna scelta".into(),
                source: format!("toglie la versione da {}", project::FILE).into(),
                action: Box::new(UseSdk {
                    kind,
                    version: None,
                }),
            });
        }
        items.push(PaletteItem {
            title: format!("Scarica {package}…").into(),
            source: "scegli versione e posizione".into(),
            action: Box::new(DownloadSdk {
                kind,
                version: None,
            }),
        });
        if kind != Kind::Npm {
            items.push(PaletteItem {
                title: format!("Aggiungi {package} dal disco…").into(),
                source: "una cartella che c'è già".into(),
                action: Box::new(AddSdk { kind }),
            });
        }
        items.push(PaletteItem {
            title: "Gestisci le versioni…".into(),
            source: "Impostazioni".into(),
            action: Box::new(OpenSdks),
        });
        self.close_overlays(window, cx);
        self.show_palette(items, format!("Versione di {title}"), window, cx);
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
                Kind::Npm => file.npm = action.version.clone(),
            }
            file.save(&root)
        });
        let title = action.kind.title();
        match (saved, action.version.as_deref()) {
            (Err(error), _) => self.show(error, true, cx),
            (Ok(()), None) => self.show(format!("{title}: nessuna versione scelta"), false, cx),
            (Ok(()), Some(SYSTEM)) if action.kind == Kind::Npm => {
                self.show("Il progetto usa npm incluso in Node", false, cx)
            }
            (Ok(()), Some(SYSTEM)) => {
                self.show(format!("Il progetto usa {title} del sistema"), false, cx)
            }
            (Ok(()), Some(version)) => {
                self.show(format!("Il progetto usa {title} {version}"), false, cx)
            }
        }
        self.refresh_tree(cx);
        self.reload_configurations(cx);
        self.refresh_sdks(None, cx);
    }

    /// La pagina delle impostazioni, se è aperta, mostra ciò che è cambiato.
    fn refresh_sdks(&mut self, chosen: Option<&Installed>, cx: &mut Context<Self>) {
        let home = chosen.map(|sdk| sdk.home.clone());
        if let Some((settings, _)) = &self.settings
            && let Some(page) = settings.read(cx).sdks.clone()
        {
            page.update(cx, |page, cx| page.refresh(home, cx));
        }
    }

    // --- Nuove versioni ---

    /// Apre la finestra del download sopra quella da cui la si chiede.
    pub fn download_sdk(
        &mut self,
        action: &DownloadSdk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (self.downloading.as_ref()).is_some_and(|open| open.view.read(cx).is_running()) {
            self.show("Un altro download è già in corso", true, cx);
            return;
        }
        let DownloadSdk { kind, version } = action.clone();
        let sdks = self.sdks.clone();
        let back = window.focused(cx);
        let for_project = self.is_for_project();
        let view = cx.new(|cx| SdkDialog::new(kind, version, sdks, cx));
        window.focus(&view.focus_handle(cx), cx);
        let subscription = cx.subscribe_in(
            &view,
            window,
            move |this, _, event: &SdkDialogEvent, window, cx| {
                let back = this.downloading.take().and_then(|open| open.back);
                if let Some(back) = back {
                    window.focus(&back, cx);
                }
                cx.notify();
                if let SdkDialogEvent::Installed(sdk) = event {
                    this.sdk_ready(kind, sdk, for_project, window, cx);
                }
            },
        );
        self.downloading = Some(Downloading {
            view,
            back,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub fn add_sdk(&mut self, action: &AddSdk, window: &mut Window, cx: &mut Context<Self>) {
        let kind = action.kind;
        let for_project = self.is_for_project();
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let folder = match paths.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Err(error)) => {
                    let text = format!("{error:#}");
                    this.update(cx, |this, cx| this.sdk_problem(text, cx)).ok();
                    None
                }
                Ok(Ok(None)) | Err(_) => None,
            };
            let Some(folder) = folder else { return };
            let Ok(sdks) = this.read_with(cx, |this, _| this.sdks.clone()) else {
                return;
            };
            let found = cx.background_spawn(async move {
                let sdk = sdk::inspect(kind, &folder)?;
                sdks.add(kind, &sdk)?;
                Ok::<_, String>(sdk)
            });
            let found = found.await;
            this.update_in(cx, |this, window, cx| match found {
                Ok(sdk) => this.sdk_ready(kind, &sdk, for_project, window, cx),
                Err(error) => this.sdk_problem(error, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Se la versione serve al progetto aperto, e non a una finestra. Nel frattempo quella finestra
    /// si può essere chiusa: non è un motivo per cambiare il progetto.
    fn is_for_project(&self) -> bool {
        self.new_project.is_none() && self.settings.is_none()
    }

    /// Mostra un errore dove l'utente sta guardando.
    fn sdk_problem(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some((view, _)) = &self.new_project {
            view.update(cx, |view, cx| {
                view.error = Some(error);
                cx.notify();
            });
        } else if let Some((settings, _)) = &self.settings
            && let Some(page) = settings.read(cx).sdks.clone()
        {
            page.update(cx, |page, cx| {
                page.message = Some((error, true));
                cx.notify();
            });
        } else {
            self.show(error, true, cx);
        }
    }

    /// Una versione appena scaricata o aggiunta si sceglie da sola, nella finestra da cui la si è
    /// chiesta. Dalla pagina delle impostazioni si aggiunge e basta.
    fn sdk_ready(
        &mut self,
        kind: Kind,
        sdk: &Installed,
        for_project: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((view, _)) = &self.new_project {
            view.update(cx, |view, cx| view.sdk_ready(kind, sdk, cx));
        } else if self.settings.is_some() {
            self.refresh_sdks(Some(sdk), cx);
        } else if for_project && self.project(cx).is_some() {
            let version = Some(self.sdks.choice(kind, sdk));
            self.use_sdk(&UseSdk { kind, version }, window, cx);
        } else {
            let text = format!("{} {} pronto", kind.package(), sdk.version);
            self.show(text, false, cx);
        }
    }
}
