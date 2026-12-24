//! Esecuzione dei programmi richiesti dai plugin. Blocca: va chiamata in background.

use std::{
    io::{self, Write},
    process::{Command, Output, Stdio},
};

use developme_plugin_api::{Process, ProcessOutput};

pub fn run(process: &Process) -> ProcessOutput {
    match execute(process) {
        Ok(output) => ProcessOutput {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        },
        Err(error) => ProcessOutput {
            success: false,
            stdout: String::new(),
            stderr: format!("{}: {error}", process.program),
        },
    }
}

fn execute(process: &Process) -> io::Result<Output> {
    let mut command = Command::new(&process.program);
    command
        .args(&process.arguments)
        .current_dir(&process.directory)
        .envs(
            process
                .environment
                .iter()
                .map(|(name, value)| (name, value)),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        // Il programma può finire senza leggere tutto: conta il suo esito.
        stdin.write_all(process.input.as_bytes()).ok();
    }
    child.wait_with_output()
}
