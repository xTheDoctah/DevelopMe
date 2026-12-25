//! Le shell installate, tra cui scegliere quella del terminale.

use std::{
    env,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq)]
pub struct Shell {
    pub name: String,
    pub program: PathBuf,
}

impl Shell {
    pub fn new(program: &Path) -> Self {
        let name = match cfg!(windows) {
            true => program.file_stem(),
            false => program.file_name(),
        };
        let name = name.map(|name| name.to_string_lossy().into_owned());
        let name = match name.as_deref() {
            // Su Windows "bash" non direbbe quale.
            Some("bash") if cfg!(windows) => "Git Bash".into(),
            Some("powershell") => "Windows PowerShell".into(),
            Some("pwsh") => "PowerShell".into(),
            Some("cmd") => "Prompt dei comandi".into(),
            _ => name.unwrap_or_default(),
        };
        Self {
            name,
            program: program.to_owned(),
        }
    }
}

fn in_path(program: &str) -> Option<PathBuf> {
    let folders = env::var_os("PATH")?;
    env::split_paths(&folders)
        .map(|folder| folder.join(program))
        .find(|path| path.is_file())
}

/// La prima è quella predefinita del sistema.
pub fn installed() -> Vec<Shell> {
    let mut programs: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        let known = ["pwsh.exe", "powershell.exe", "cmd.exe", "wsl.exe"];
        programs.extend(known.into_iter().filter_map(in_path));
        // Il `bash` nel PATH di solito è quello di WSL.
        let folders = ["ProgramFiles", "LOCALAPPDATA"].map(env::var_os);
        let git = ["Git", "Programs/Git"];
        let mut candidates = folders
            .into_iter()
            .zip(git)
            .filter_map(|(folder, git)| Some(Path::new(&folder?).join(git).join("bin/bash.exe")));
        programs.extend(candidates.find(|path| path.is_file()));
    } else {
        programs.extend(env::var_os("SHELL").map(PathBuf::from));
        let listed = std::fs::read_to_string("/etc/shells").unwrap_or_default();
        programs.extend(from_list(&listed));
        programs.extend(in_path("pwsh"));
        programs.retain(|path| path.is_file());
    }
    let mut shells: Vec<Shell> = Vec::new();
    for shell in programs.iter().map(|program| Shell::new(program)) {
        // `/bin/bash` e `/usr/bin/bash` sono quasi sempre lo stesso file.
        if !shells.iter().any(|known| known.name == shell.name) {
            shells.push(shell);
        }
    }
    shells
}

/// Le righe di `/etc/shells`, senza ciò che non è una shell in cui scrivere.
fn from_list(list: &str) -> Vec<PathBuf> {
    let paths = list.lines().map(str::trim);
    paths
        .filter(|line| line.starts_with('/'))
        .filter(|line| {
            !["nologin", "false", "git-shell"]
                .iter()
                .any(|no| line.ends_with(no))
        })
        .map(PathBuf::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_shells_are_listed() {
        let list = "# commento\n/bin/bash\n/usr/sbin/nologin\n\n/usr/bin/fish\n";
        let expected = ["/bin/bash", "/usr/bin/fish"].map(PathBuf::from);
        assert_eq!(from_list(list), expected);
        assert!(!installed().is_empty());
    }
}
