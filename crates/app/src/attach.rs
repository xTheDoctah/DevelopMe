//! Il debug di un programma già avviato: l'elenco dei processi, e perché il sistema può
//! impedire di collegarsi.

use std::path::{Path, PathBuf};

use gpui::{Context, Window};

use crate::{
    commands::{AttachProcess, ChooseProcess, EditRunConfigurations},
    debug_adapter,
    docks::DEBUG,
    palette::PaletteItem,
    run,
    workspace::Workspace,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub id: u32,
    /// Il programma, senza cartella.
    pub name: String,
    pub command: String,
}

impl Found {
    fn new(id: u32, program: &str, command: String) -> Self {
        // Su Windows i percorsi hanno le barre rovesciate, altrove possono far parte del nome.
        let name = match cfg!(windows) {
            true => program.rsplit(['/', '\\']).next(),
            false => program.rsplit('/').next(),
        };
        Self {
            id,
            name: name.unwrap_or(program).to_owned(),
            command,
        }
    }

    /// Il tipo di debug adatto.
    pub fn adapter(&self) -> &'static str {
        let name = self.name.to_lowercase();
        match name.starts_with("python") || name.starts_with("pypy") {
            true => run::PYTHON,
            false => run::NATIVE,
        }
    }
}

/// I processi dell'utente, dal più recente. Può metterci qualche secondo.
pub fn processes() -> Vec<Found> {
    let mut found = list();
    found.retain(|found| found.id != std::process::id());
    found.sort_by_key(|found| std::cmp::Reverse(found.id));
    found
}

#[cfg(target_os = "linux")]
fn list() -> Vec<Found> {
    use std::{fs, os::unix::fs::MetadataExt};
    // SAFETY: legge soltanto l'utente del processo.
    let user = unsafe { libc::geteuid() };
    let entries = fs::read_dir("/proc").into_iter().flatten().flatten();
    let processes = entries.filter_map(|entry| {
        let id = entry.file_name().to_str()?.parse().ok()?;
        if entry.metadata().ok()?.uid() != user {
            return None;
        }
        // I thread del kernel non hanno un comando, e non si possono esaminare.
        let words = fs::read(entry.path().join("cmdline")).ok()?;
        let words = String::from_utf8_lossy(&words);
        let words = words.trim_end_matches('\0');
        let program = words.split('\0').next().filter(|word| !word.is_empty())?;
        Some(Found::new(id, program, words.replace('\0', " ")))
    });
    processes.collect()
}

#[cfg(not(target_os = "linux"))]
fn list() -> Vec<Found> {
    use crate::process::{self, Limited};
    use developme_plugin_api::Process;
    use std::time::Duration;

    let (program, arguments) = if cfg!(windows) {
        // Di quelli di altri utenti, o avviati come amministratore, non si legge il comando.
        let script = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
            Get-CimInstance Win32_Process | Where-Object CommandLine | \
            ForEach-Object { \"$($_.ProcessId)`t$($_.Name)`t$($_.CommandLine)\" }";
        ("powershell", vec!["-NoProfile", "-Command", script])
    } else {
        // Senza `-a` sono solo quelli dell'utente.
        ("ps", vec!["-x", "-ww", "-o", "pid=,command="])
    };
    let process = Process {
        program: program.into(),
        arguments: arguments.into_iter().map(str::to_owned).collect(),
        directory: std::env::temp_dir(),
        ..Process::default()
    };
    let Ok(Limited::Finished { stdout, .. }) = process::run_for(&process, Duration::from_secs(15))
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&stdout);
    text.lines().filter_map(parse_line).collect()
}

/// `numero comando` oppure, con le tabulazioni, `numero programma comando`.
#[cfg(any(test, not(target_os = "linux")))]
fn parse_line(line: &str) -> Option<Found> {
    let line = line.trim();
    if let Some((id, rest)) = line.split_once('\t') {
        let (program, command) = rest.split_once('\t')?;
        return Some(Found::new(id.parse().ok()?, program, command.to_owned()));
    }
    let (id, command) = line.split_once(' ')?;
    let command = command.trim();
    // `ps` non distingue gli spazi del percorso da quelli tra gli argomenti: nelle app di macOS
    // il programma sta dopo `/Contents/MacOS/`.
    let start = command.find("/Contents/MacOS/").unwrap_or(0);
    let end = command[start..].find(' ').map(|end| start + end);
    let program = &command[..end.unwrap_or(command.len())];
    Some(Found::new(id.parse().ok()?, program, command.to_owned()))
}

/// La cartella in cui lavora il processo, dove il sistema lo dice.
pub fn directory(id: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{id}/cwd")).ok()
}

/// Perché il sistema può aver impedito di collegarsi al processo, e cosa si può fare.
pub fn obstacle(id: u32) -> Option<String> {
    if cfg!(target_os = "linux") {
        return linux_obstacle(Path::new("/proc"), Path::new("/sys/fs/selinux"), id);
    }
    let text = if cfg!(target_os = "macos") {
        "macOS permette il debug dei programmi compilati da te, non di quelli di Apple o \
         distribuiti da altri. Se il programma è tuo, abilita gli strumenti di sviluppo con \
         `sudo DevToolsSecurity -enable`, oppure avvialo con Debug."
    } else {
        "Windows non lo permette se il programma è di un altro utente o avviato come \
         amministratore: avvialo senza quei permessi, oppure con Debug."
    };
    Some(text.into())
}

fn linux_obstacle(proc: &Path, selinux: &Path, id: u32) -> Option<String> {
    let read = |path: PathBuf| std::fs::read_to_string(path).unwrap_or_default();
    let process = proc.join(id.to_string());
    let status = read(process.join("status"));
    if status.is_empty() {
        return Some(format!("Il processo {id} non c'è più."));
    }
    let tracer = status
        .lines()
        .find_map(|line| line.strip_prefix("TracerPid:"));
    let tracer = tracer.map(str::trim).filter(|tracer| *tracer != "0");
    if let Some(tracer) = tracer {
        return Some(format!(
            "Lo sta già esaminando un altro debugger, il processo {tracer}: chiudilo e riprova."
        ));
    }
    let scope = read(proc.join("sys/kernel/yama/ptrace_scope"));
    let start = "Puoi avviare il programma con Debug.";
    match scope.trim() {
        "1" => {
            return Some(format!(
                "Il sistema permette di esaminare solo i programmi avviati dal debugger \
                 (kernel.yama.ptrace_scope vale 1). {start} Altrimenti, fino al riavvio, un \
                 amministratore può permetterlo con `sudo sysctl kernel.yama.ptrace_scope=0`: \
                 vale per tutti i programmi, che potranno leggere la memoria degli altri dello \
                 stesso utente."
            ));
        }
        "2" => {
            return Some(format!(
                "Il sistema permette solo agli amministratori di collegarsi a un programma \
                 (kernel.yama.ptrace_scope vale 2). {start}"
            ));
        }
        "3" => {
            return Some(
                "Il sistema vieta a tutti di esaminare i programmi, e fino al riavvio non si può \
                 cambiare (kernel.yama.ptrace_scope vale 3)."
                    .into(),
            );
        }
        _ => {}
    }
    // Il valore attuale e quello in attesa di conferma.
    if read(selinux.join("booleans/deny_ptrace")).starts_with('1') {
        return Some(
            "SELinux vieta di esaminare i programmi (deny_ptrace): un amministratore può \
             permetterlo, fino al riavvio, con `sudo setsebool deny_ptrace off`."
                .into(),
        );
    }
    // Aprirla richiede gli stessi permessi del debug.
    let memory = std::fs::File::open(process.join("mem"));
    let denied = memory.is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied);
    denied.then(|| {
        format!(
            "Il sistema non permette di esaminare questo processo: è di un altro utente, è in un \
             contenitore o si protegge da solo. {start}"
        )
    })
}

impl Workspace {
    /// Elenca i processi a cui ci si può collegare.
    pub fn choose_process(
        &mut self,
        _: &ChooseProcess,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project(cx).is_none() {
            self.show("Apri prima un progetto", true, cx);
            return;
        }
        self.close_overlays(window, cx);
        let network = PaletteItem {
            title: "Programma Python in ascolto su un indirizzo…".into(),
            source: "nelle configurazioni, alla voce Debug".into(),
            action: Box::new(EditRunConfigurations),
        };
        let title = "A quale processo vuoi collegarti?";
        let palette = self.show_palette(vec![network], title, window, cx);
        cx.spawn(async move |_, cx| {
            let found = cx.background_executor().spawn(async { processes() }).await;
            let items = found.into_iter().map(|found| PaletteItem {
                title: format!("{}  {}", found.id, found.name).into(),
                source: found.command.clone().into(),
                action: Box::new(AttachProcess {
                    id: found.id,
                    name: found.name.clone(),
                    adapter: found.adapter(),
                }),
            });
            let items = items.collect();
            palette
                .update(cx, |palette, cx| {
                    palette.extend(items, cx);
                    // L'indirizzo in fondo: di solito si cerca un processo.
                    palette.items.rotate_left(1);
                })
                .ok();
        })
        .detach();
    }

    pub fn attach_process(
        &mut self,
        action: &AttachProcess,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.project(cx) else {
            return;
        };
        self.save_quietly(window, cx);
        self.open_tool(DEBUG, window, cx);
        let (sdks, folders) = (self.sdks.clone(), self.formatters.clone());
        let AttachProcess { id, name, adapter } = action.clone();
        let find = move || {
            debug_adapter::find_process(&root, adapter, id, &sdks, &folders)
                .map_err(|error| format!("Collegamento a {name} non riuscito: {error}"))
        };
        (self.debugger).update(cx, |debugger, cx| debugger.start(find, cx));
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn processes_have_a_name_and_a_kind() {
        let found = |line| parse_line(line).unwrap();
        let python = found("  12 /usr/bin/python3.12 -m http.server");
        assert_eq!((python.id, python.name.as_str()), (12, "python3.12"));
        assert_eq!(python.command, "/usr/bin/python3.12 -m http.server");
        assert_eq!(python.adapter(), run::PYTHON);
        let app = found("7 /Applications/Una App.app/Contents/MacOS/una --x");
        assert_eq!((app.name.as_str(), app.adapter()), ("una", run::NATIVE));
        let windows = found("9\tprova.exe\t\"C:\\a b\\prova.exe\" x");
        assert_eq!(windows.name, "prova.exe");
        assert_eq!(windows.command, "\"C:\\a b\\prova.exe\" x");
        assert_eq!(parse_line("PID COMMAND"), None);
    }

    #[cfg(unix)]
    #[test]
    fn own_programs_are_listed() {
        let mut child = std::process::Command::new("sleep");
        let mut child = child.arg("61").spawn().unwrap();
        // Appena creato, il processo può non avere ancora il suo comando.
        let start = std::time::Instant::now();
        let (all, found) = loop {
            let all = processes();
            let found = all.iter().any(|found| found.id == child.id());
            if found || start.elapsed() > std::time::Duration::from_secs(20) {
                break (all, found);
            }
        };
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(found);
        assert!(!all.iter().any(|found| found.id == std::process::id()));
    }

    #[test]
    fn obstacles_are_explained() {
        let folder = tempfile::tempdir().unwrap();
        let (proc, selinux) = (folder.path().join("proc"), folder.path().join("selinux"));
        let write = |path: PathBuf, text: &str| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let explain = || linux_obstacle(&proc, &selinux, 5).unwrap_or_default();
        assert!(explain().contains("non c'è più"));
        let status = proc.join("5/status");
        write(status.clone(), "Name:\ta\nTracerPid:\t77\n");
        assert!(explain().contains("processo 77"));
        write(status, "Name:\ta\nTracerPid:\t0\n");
        write(proc.join("5/mem"), "");
        assert_eq!(explain(), "");
        write(selinux.join("booleans/deny_ptrace"), "1 1");
        assert!(explain().contains("setsebool"));
        for (scope, expected) in [
            ("1\n", "ptrace_scope=0"),
            ("2\n", "vale 2"),
            ("3\n", "vale 3"),
        ] {
            write(proc.join("sys/kernel/yama/ptrace_scope"), scope);
            assert!(explain().contains(expected), "{}", explain());
        }
    }
}
