//! js-debug, il debugger di Microsoft per JavaScript e TypeScript: dove sta e come si scarica.
//!
//! È lo stesso di Visual Studio Code, nella forma che si avvia da sola. La versione è fissata
//! con la sua impronta: per cambiarla vanno aggiornate insieme.

use std::{
    fs,
    path::{Path, PathBuf},
};

use developme_plugin_api::Process;
use gpui::{Context, PromptButton, PromptLevel, Window};

use crate::{commands::DebugSelected, console::ConsoleSpec, sdk, workspace::Workspace};

const VERSION: &str = "1.151.0";
/// Quella pubblicata da GitHub per il file della release.
const CHECKSUM: &str = "e106f4b93e28240a6d02587709c9b243b866f0fa4a2db3fc44d6e7f69bef27d4";
const SIZE: &str = "1,3 MB";

/// Riconosce la fine del download nel pannello Esecuzione.
pub const DOWNLOADED: &str = "js-debug-downloaded";

/// Avvia il server indicato dal primo argomento, che da solo resterebbe in ascolto per sempre:
/// finisce quando si chiude l'ingresso, e quindi anche se l'editor si interrompe.
pub const START: &str = "process.stdin.on('end', () => process.exit()).resume(); \
                         require(process.argv[1])";

pub fn folder() -> PathBuf {
    let data = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir);
    data.join("developme").join("js-debug")
}

fn installed(folder: &Path) -> PathBuf {
    folder.join(format!("js-debug-{VERSION}"))
}

/// Il programma da avviare con Node, se c'è.
pub fn server(folder: &Path) -> Option<PathBuf> {
    let server = installed(folder).join("src/dapDebugServer.js");
    server.is_file().then_some(server)
}

fn archive(folder: &Path) -> PathBuf {
    folder.join(format!(".js-debug-{VERSION}.download"))
}

fn link() -> String {
    format!(
        "https://github.com/microsoft/vscode-js-debug/releases/download/v{VERSION}/\
         js-debug-dap-v{VERSION}.tar.gz"
    )
}

/// Controlla ed estrae l'archivio scaricato. Va chiamata in background.
fn install(folder: &Path) -> Result<(), String> {
    let target = installed(folder);
    sdk::install_archive(&archive(folder), CHECKSUM, &target, "js-debug")?;
    match server(folder) {
        Some(_) => Ok(()),
        None => Err("js-debug non installato: l'archivio non contiene il server".into()),
    }
}

impl Workspace {
    /// Chiede se scaricare js-debug. Alla fine il debug parte da solo.
    pub fn offer_js_debug(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompting {
            return;
        }
        let folder = self.sdks.js_debug.clone();
        if archive(&folder).exists() && self.console.read(cx).is_running() {
            self.show("js-debug si sta già scaricando", true, cx);
            return;
        }
        self.prompting = true;
        let detail = format!(
            "Per JavaScript e TypeScript serve js-debug {VERSION} di Microsoft, {SIZE} da \
             github.com/microsoft/vscode-js-debug. Fucina ne controlla l'impronta e lo mette in {}.",
            folder.display()
        );
        let buttons = [
            PromptButton::Ok("Scarica".into()),
            PromptButton::Cancel("Annulla".into()),
        ];
        let title = "Scaricare il debugger?";
        let answer = window.prompt(PromptLevel::Info, title, Some(&detail), &buttons, cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            this.update_in(cx, |this, window, cx| {
                this.prompting = false;
                if answer == Ok(0) {
                    this.download_js_debug(&folder, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn download_js_debug(&mut self, folder: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = fs::create_dir_all(folder) {
            self.show(format!("js-debug non scaricato: {error}"), true, cx);
            return;
        }
        let process = Process {
            callback: DOWNLOADED.into(),
            ..sdk::download(&link(), &archive(folder), folder)
        };
        let spec = ConsoleSpec {
            title: format!("js-debug {VERSION}"),
            description: format!("Installazione di js-debug {VERSION} ({SIZE})"),
            process,
            plugin: None,
        };
        self.run_in_console(spec, window, cx);
    }

    pub fn js_debug_downloaded(
        &mut self,
        success: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = self.sdks.js_debug.clone();
        if !success {
            fs::remove_file(archive(&folder)).ok();
            self.show("js-debug non scaricato", true, cx);
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let installed = cx
                .background_executor()
                .spawn(async move { install(&folder) });
            let installed = installed.await;
            this.update_in(cx, |this, window, cx| match installed {
                Ok(()) => this.debug_selected(&DebugSelected, window, cx),
                Err(error) => this.show(error, true, cx),
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_known_archive_is_installed() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        fs::write(archive(folder), "altro").unwrap();
        assert!(install(folder).unwrap_err().contains("danneggiato"));
        assert_eq!(server(folder), None);
        // Non restano file di lavoro.
        assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
    }

    #[test]
    #[ignore = "scarica js-debug da GitHub"]
    fn the_real_archive_is_installed() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let output = crate::process::run(&sdk::download(&link(), &archive(folder), folder));
        assert!(output.success, "{}", output.stderr);
        install(folder).unwrap();
        assert!(server(folder).is_some());
        assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
    }
}
