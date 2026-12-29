//! Il programma nel terminale, i moduli e il collegamento a programmi già avviati: con un
//! adapter finto e con quelli veri.

use std::{fs, path::Path, sync::mpsc};

use async_channel::Sender;
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{
    dap::{Client, Incoming},
    debug_adapter::Start,
    debug_session::State,
    run::{self, Attach, DebugConfiguration, RunConfiguration},
    tests::{all_plugins, click, open, press, temporary},
    workspace::Workspace,
};

fn state(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> State {
    workspace.read_with(cx, |workspace, cx| workspace.debugger.read(cx).state())
}

fn output(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> String {
    workspace.read_with(cx, |workspace, cx| {
        workspace.debug_panel.read(cx).output(cx)
    })
}

fn message(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> String {
    workspace.read_with(cx, |workspace, _| {
        workspace.message_text().unwrap_or_default()
    })
}

fn save(root: &Path, debug: DebugConfiguration) {
    let configuration = RunConfiguration {
        name: "Prova".into(),
        command: "true".into(),
        debug: Some(debug),
        ..RunConfiguration::default()
    };
    run::save(root, vec![configuration]).unwrap();
}

/// Una sessione con un adapter finto, che ha appena ricevuto `initialize`.
struct Bench {
    workspace: Entity<Workspace>,
    sent: mpsc::Receiver<Value>,
    adapter: Sender<Incoming>,
    _folders: [TempDir; 2],
}

impl Bench {
    fn new(
        prepare: impl FnOnce(&mut Client),
        cx: &mut TestAppContext,
    ) -> (Self, &mut VisualTestContext) {
        let (config, folder) = (temporary(), temporary());
        let (workspace, cx) = open(Some(folder.path()), all_plugins(), &config, cx);
        let (mut client, sent) = Client::fake();
        prepare(&mut client);
        let (adapter, events) = async_channel::unbounded();
        workspace.update_in(cx, |workspace, _, cx| {
            workspace.debugger.update(cx, |debugger, cx| {
                debugger.connect("prova", json!({"x": 1}), client, events, cx)
            });
        });
        let bench = Self {
            workspace,
            sent,
            adapter,
            _folders: [config, folder],
        };
        (bench, cx)
    }

    fn next(&self, command: &str, cx: &mut VisualTestContext) -> Value {
        cx.run_until_parked();
        let message = self.sent.try_recv();
        let message = message.unwrap_or_else(|_| panic!("manca {command}"));
        assert_eq!(message["command"], command, "{message}");
        message
    }

    fn say(&self, message: Value, cx: &mut VisualTestContext) {
        self.adapter.try_send(Incoming::Message(message)).unwrap();
        cx.run_until_parked();
    }

    fn event(&self, name: &str, body: Value, cx: &mut VisualTestContext) {
        self.say(json!({"type": "event", "event": name, "body": body}), cx);
    }

    fn answer(&self, request: &Value, success: bool, body: Value, cx: &mut VisualTestContext) {
        let answer = json!({"type": "response", "request_seq": request["seq"],
            "success": success, "body": body, "message": body});
        self.say(answer, cx);
    }

    fn ask_terminal(&self, arguments: Value, cx: &mut VisualTestContext) -> Value {
        let request = json!({"type": "request", "seq": 7, "command": "runInTerminal",
            "arguments": arguments});
        self.say(request, cx);
        let answer = self.next("runInTerminal", cx);
        assert_eq!(answer["request_seq"], 7);
        answer
    }
}

#[gpui::test]
fn terminals_are_opened_only_if_the_user_chose_them(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::new(|_| {}, cx);
    let hello = bench.next("initialize", cx);
    assert_eq!(hello["arguments"]["supportsRunInTerminalRequest"], false);
    let answer = bench.ask_terminal(json!({"args": ["true"]}), cx);
    assert_eq!(answer["success"], false);
    let empty = bench
        .workspace
        .read_with(cx, |workspace, cx| workspace.terminals.read(cx).is_empty());
    assert!(empty);
}

#[gpui::test]
fn wrong_terminal_requests_are_refused(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::new(|client| client.terminal = true, cx);
    let hello = bench.next("initialize", cx);
    assert_eq!(hello["arguments"]["supportsRunInTerminalRequest"], true);
    for arguments in [json!({}), json!({"args": ["/non/esiste/davvero"]})] {
        let answer = bench.ask_terminal(arguments, cx);
        assert_eq!(answer["success"], false, "{answer}");
        assert!(!answer["message"].as_str().unwrap().is_empty());
    }
    let empty = bench
        .workspace
        .read_with(cx, |workspace, cx| workspace.terminals.read(cx).is_empty());
    assert!(empty);
}

#[gpui::test]
fn attached_programs_continue(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::new(|client| client.start = Start::Attach(None), cx);
    let hello = bench.next("initialize", cx);
    let can = json!({"supportsConfigurationDoneRequest": true});
    bench.answer(&hello, true, can, cx);
    let attach = bench.next("attach", cx);
    assert_eq!(attach["arguments"], json!({"x": 1}));
    bench.event("initialized", Value::Null, cx);
    let done = bench.next("configurationDone", cx);
    bench.answer(&done, true, Value::Null, cx);
    bench.answer(&attach, true, Value::Null, cx);
    // gdb lo ferma collegandosi: riparte subito.
    bench.event("stopped", json!({"reason": "attach", "threadId": 4}), cx);
    let go = bench.next("continue", cx);
    assert_eq!(go["arguments"]["threadId"], 4);
    assert_eq!(state(&bench.workspace, cx), State::Running);
    // Continuano anche i suoi processi figli.
    let (client, child) = Client::fake();
    let (_adapter, events) = async_channel::unbounded();
    bench.workspace.update(cx, |workspace, cx| {
        (workspace.debugger).update(cx, |debugger, _| debugger.spare((client, events)))
    });
    let arguments = json!({"request": "attach", "configuration": {"name": "figlio"}});
    let request = json!({"type": "request", "seq": 8, "command": "startDebugging",
        "arguments": arguments});
    bench.say(request, cx);
    assert_eq!(bench.next("startDebugging", cx)["success"], true);
    press("run.stop", cx);
    let last = bench.next("disconnect", cx);
    assert_eq!(last["arguments"]["terminateDebuggee"], false);
    let last = child.try_iter().last().unwrap();
    assert_eq!(last["command"], "disconnect");
    assert_eq!(last["arguments"]["terminateDebuggee"], false);
    assert!(output(&bench.workspace, cx).contains("il programma continua"));
}

#[gpui::test]
fn refused_attachments_are_explained(cx: &mut TestAppContext) {
    // Un numero che nessun processo può avere.
    let missing = Start::Attach(Some(u32::MAX));
    let (bench, cx) = Bench::new(|client| client.start = missing, cx);
    let hello = bench.next("initialize", cx);
    let can = json!({"supportsConfigurationDoneRequest": true});
    bench.answer(&hello, true, can, cx);
    let attach = bench.next("attach", cx);
    bench.event("initialized", Value::Null, cx);
    let done = bench.next("configurationDone", cx);
    // lldb-dap rifiuta prima questa, con un motivo che non aiuta.
    bench.answer(&done, false, json!("async thread"), cx);
    bench.answer(&attach, false, json!("vietato"), cx);
    let text = message(&bench.workspace, cx);
    assert!(
        text.contains("Collegamento non riuscito: vietato. "),
        "{text}"
    );
    if cfg!(target_os = "linux") {
        assert!(text.contains("non c'è più"), "{text}");
    }
    assert_eq!(state(&bench.workspace, cx), State::Idle);
    bench.next("disconnect", cx);
}

#[gpui::test]
fn the_window_offers_modules_terminal_and_addresses(cx: &mut TestAppContext) {
    let (config, project) = (temporary(), temporary());
    save(
        project.path(),
        DebugConfiguration {
            adapter: run::PYTHON.into(),
            program: "main.py".into(),
            ..DebugConfiguration::default()
        },
    );
    let path = project.path().join(".devme");
    let before = fs::read_to_string(&path).unwrap();
    let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
    let saved = || {
        let saved = run::load(project.path()).unwrap();
        saved[0].debug.clone().unwrap()
    };
    let edit = |cx: &mut VisualTestContext| {
        cx.dispatch_action(crate::commands::EditRunConfigurations);
        cx.run_until_parked();
    };
    let confirm = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("secondary-enter");
        cx.run_until_parked();
        workspace.read_with(cx, |workspace, _| workspace.run_settings.is_none())
    };
    edit(cx);
    assert!(confirm(cx));
    assert_eq!(fs::read_to_string(&path).unwrap(), before);

    edit(cx);
    click("run-target-1", cx);
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("pytest");
    click("run-terminal-1", cx);
    assert!(confirm(cx));
    let expected = DebugConfiguration {
        adapter: run::PYTHON.into(),
        program: "pytest".into(),
        module: true,
        terminal: true,
        ..DebugConfiguration::default()
    };
    assert_eq!(saved(), expected);

    edit(cx);
    click("run-target-2", cx);
    assert!(cx.debug_bounds("run-terminal-1").is_none());
    assert!(!confirm(cx), "pytest non è un indirizzo");
    click("run-field-4", cx);
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("server:5678");
    cx.simulate_keystrokes("tab tab");
    cx.simulate_input("/app");
    assert!(confirm(cx));
    let expected = DebugConfiguration {
        adapter: run::PYTHON.into(),
        program: "server:5678".into(),
        attach: Some(Attach {
            local: String::new(),
            remote: "/app".into(),
        }),
        ..DebugConfiguration::default()
    };
    assert_eq!(saved(), expected);

    // Le scelte di Python non restano a un altro tipo.
    edit(cx);
    click("run-debug-2", cx);
    assert!(cx.debug_bounds("run-target-0").is_none());
    assert_eq!(cx.debug_bounds("run-terminal-0").is_some(), cfg!(unix));
    assert!(confirm(cx));
    assert_eq!(saved().attach, None);
}

/// Con gli adapter veri.
#[cfg(unix)]
mod real {
    use std::{
        env,
        os::unix::{fs::symlink, process::CommandExt},
        path::PathBuf,
        process::{Child, Command, Stdio},
        time::Duration,
    };

    use super::*;

    fn wait(
        cx: &mut VisualTestContext,
        what: &str,
        mut done: impl FnMut(&mut VisualTestContext) -> bool,
    ) {
        for _ in 0..4000 {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(10));
            if done(cx) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("attesa troppo lunga: {what}");
    }

    struct Real {
        workspace: Entity<Workspace>,
        root: PathBuf,
        _folders: [TempDir; 2],
    }

    impl Real {
        fn new<'a>(
            files: &[(&str, &str)],
            debug: Option<DebugConfiguration>,
            cx: &'a mut TestAppContext,
        ) -> (Self, &'a mut VisualTestContext) {
            cx.executor().allow_parking();
            let (config, project) = (temporary(), temporary());
            let root = fs::canonicalize(project.path()).unwrap();
            for (name, text) in files {
                let path = root.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, text).unwrap();
                if name.ends_with(".c") {
                    compile(&path);
                } else if name.ends_with(".py") && !root.join(".venv").exists() {
                    symlink(env::var_os("FUCINA_DEBUGPY").unwrap(), root.join(".venv")).unwrap();
                }
            }
            if let Some(debug) = debug {
                save(&root, debug);
            }
            let (workspace, cx) = open(Some(&root), all_plugins(), &config, cx);
            if let Some(folder) = env::var_os("FUCINA_JS_DEBUG") {
                workspace.update(cx, |workspace, _| workspace.sdks.js_debug = folder.into());
            }
            let real = Self {
                workspace,
                root,
                _folders: [config, project],
            };
            (real, cx)
        }

        fn toggle(&self, name: &str, line: usize, cx: &mut VisualTestContext) {
            let path = self.root.join(name);
            self.workspace.update(cx, |workspace, cx| {
                (workspace.breakpoints)
                    .update(cx, |breakpoints, cx| breakpoints.toggle(&path, line, cx))
            });
            cx.run_until_parked();
        }

        fn wait_state(&self, wanted: State, cx: &mut VisualTestContext) {
            wait(cx, &format!("{wanted:?}"), |cx| {
                let now = state(&self.workspace, cx);
                assert!(
                    now == wanted || now != State::Idle,
                    "{}",
                    output(&self.workspace, cx)
                );
                now == wanted
            });
        }

        fn wait_stop(&self, name: &str, line: usize, cx: &mut VisualTestContext) {
            self.wait_state(State::Stopped, cx);
            let place = Some((self.root.join(name), line));
            wait(cx, "riga", |cx| {
                self.workspace.read_with(cx, |workspace, cx| {
                    workspace.debugger.read(cx).location().cloned() == place
                })
            });
        }

        /// Ciò che si legge nel terminale attivo.
        fn terminal(&self, cx: &VisualTestContext) -> String {
            self.workspace.read_with(cx, |workspace, cx| {
                let terminals = workspace.terminals.read(cx);
                let terminal = terminals.terminal();
                terminal.map_or(String::new(), |terminal| terminal.read(cx).text())
            })
        }

        fn is_terminal_running(&self, cx: &VisualTestContext) -> bool {
            self.workspace.read_with(cx, |workspace, cx| {
                let terminals = workspace.terminals.read(cx);
                (terminals.terminal()).is_some_and(|terminal| terminal.read(cx).is_running())
            })
        }

        fn wait_terminal(&self, text: &str, cx: &mut VisualTestContext) {
            wait(cx, text, |cx| {
                let found = self.terminal(cx);
                assert!(
                    found.contains(text) || state(&self.workspace, cx) != State::Idle,
                    "{found}\n{}",
                    output(&self.workspace, cx)
                );
                found.contains(text)
            });
        }

        /// Il numero che il programma ha scritto nel file `id`.
        fn id(&self) -> libc::pid_t {
            let id = fs::read_to_string(self.root.join("id")).unwrap();
            id.trim().parse().unwrap()
        }

        fn close(self, cx: &mut VisualTestContext) -> [TempDir; 2] {
            let Self {
                workspace,
                _folders,
                ..
            } = self;
            drop(workspace);
            cx.update(|window, _| window.remove_window());
            cx.run_until_parked();
            _folders
        }
    }

    fn is_alive(id: libc::pid_t) -> bool {
        // SAFETY: il segnale 0 controlla solo se il processo esiste.
        unsafe { libc::kill(id, 0) == 0 }
    }

    fn compile(path: &Path) {
        let mut compiler = Command::new("cc");
        compiler
            .args(["-g", "-O0", "-o"])
            .arg(path.with_extension(""));
        assert!(compiler.arg(path).status().unwrap().success());
    }

    fn debug(adapter: &str, program: &str) -> Option<DebugConfiguration> {
        Some(DebugConfiguration {
            adapter: adapter.into(),
            program: program.into(),
            arguments: vec!["due  parole; $HOME '\"".into()],
            terminal: true,
            ..DebugConfiguration::default()
        })
    }

    /// Risponde al programma, che poi si ferma alla riga `line` e infine aspetta.
    fn exercise(real: Real, name: &str, line: usize, cx: &mut VisualTestContext) {
        let workspace = &real.workspace;
        real.toggle(name, line, cx);
        press("run.debug", cx);
        real.wait_terminal("nome?", cx);
        assert!(real.terminal(cx).contains("due  parole; $HOME '\""));
        // Il cursore è già nel terminale.
        cx.simulate_input("mondo");
        cx.simulate_keystrokes("enter");
        real.wait_stop(name, line, cx);
        assert!(workspace.read_with(cx, |workspace, _| workspace.is_tool_open("debug")));
        press("run.resume", cx);
        real.wait_terminal("ciao mondo", cx);
        wait(cx, "id", |_| real.root.join("id").exists());
        let id = real.id();
        assert!(is_alive(id));
        press("run.stop", cx);
        assert_eq!(state(workspace, cx), State::Idle);
        wait(cx, "fine", |_| !is_alive(id));
        wait(cx, "scheda", |cx| !real.is_terminal_running(cx));
        assert!(real.terminal(cx).contains("ciao mondo"), "resta leggibile");

        // Di nuovo, nella stessa scheda; poi si chiude la finestra.
        real.toggle(name, line, cx);
        fs::remove_file(real.root.join("id")).unwrap();
        press("run.debug", cx);
        wait(cx, "secondo avvio", |cx| real.is_terminal_running(cx));
        real.wait_terminal("nome?", cx);
        assert!(!real.terminal(cx).contains("ciao"));
        workspace.update_in(cx, |workspace, window, cx| {
            let terminals = workspace.terminals.clone();
            terminals.update(cx, |terminals, cx| terminals.focus(window, cx))
        });
        cx.simulate_input("x");
        cx.simulate_keystrokes("enter");
        wait(cx, "id", |_| {
            fs::read_to_string(real.root.join("id")).is_ok_and(|id| !id.is_empty())
        });
        let id = real.id();
        assert!(is_alive(id));
        let _folders = real.close(cx);
        wait(cx, "fine", |_| !is_alive(id));
    }

    const PYTHON: &str = "import os, sys, time
print(sys.argv[1])
nome = input('nome? ')
print('ciao', nome, sys.stdin.isatty())
with open('id', 'w') as id:
    id.write(str(os.getpid()))
time.sleep(60)
";

    #[gpui::test]
    #[ignore = "serve un ambiente virtuale con debugpy"]
    fn a_python_program_reads_the_keyboard(cx: &mut TestAppContext) {
        let debug = debug(run::PYTHON, "prova.py");
        let (real, cx) = Real::new(&[("prova.py", PYTHON)], debug, cx);
        exercise(real, "prova.py", 3, cx);
    }

    const JAVASCRIPT: &str = "const fs = require('fs');
console.log(process.argv[2]);
process.stdout.write('nome? ');
const testo = Buffer.alloc(99);
const nome = testo.toString('utf8', 0, fs.readSync(0, testo));
console.log('ciao', nome.trim(), process.stdin.isTTY);
fs.writeFileSync('id', String(process.pid));
setInterval(() => {}, 1000);
";

    #[gpui::test]
    #[ignore = "servono Node e js-debug"]
    fn a_node_program_reads_the_keyboard(cx: &mut TestAppContext) {
        let debug = debug(run::NODE, "prova.js");
        let (real, cx) = Real::new(&[("prova.js", JAVASCRIPT)], debug, cx);
        exercise(real, "prova.js", 6, cx);
    }

    const C: &str = r#"#include <stdio.h>
#include <unistd.h>
int main(int count, char **words) {
  char name[99];
  printf("%s\nnome? ", words[1]);
  fflush(stdout);
  if (!fgets(name, 99, stdin)) return 9;
  printf("ciao %s", name);
  fflush(stdout);
  FILE *id = fopen("id", "w");
  fprintf(id, "%d", getpid());
  fclose(id);
  sleep(60);
  return isatty(0);
}
"#;

    #[gpui::test]
    #[ignore = "serve gdb 14 o successivo, oppure lldb-dap, e un compilatore C"]
    fn a_native_program_reads_the_keyboard(cx: &mut TestAppContext) {
        let (real, cx) = Real::new(&[("prova.c", C)], debug(run::NATIVE, "prova"), cx);
        exercise(real, "prova.c", 7, cx);
    }

    /// Le ultime righe di un programma che finisce da sé non si perdono, e chiudere la scheda
    /// di uno che gira ferma il debug.
    #[gpui::test]
    #[ignore = "serve un ambiente virtuale con debugpy"]
    fn terminal_tabs_follow_the_program(cx: &mut TestAppContext) {
        let code = "import sys, time\nprint('riga\\n' * 500 + 'ultima')\n\
            if sys.argv[1] == 'aspetta': time.sleep(60)\n";
        let mut debug = debug(run::PYTHON, "prova.py").unwrap();
        let (real, cx) = Real::new(&[("prova.py", code)], Some(debug.clone()), cx);
        press("run.debug", cx);
        wait(cx, "fine", |cx| state(&real.workspace, cx) == State::Idle);
        wait(cx, "scheda", |cx| !real.is_terminal_running(cx));
        assert!(real.terminal(cx).contains("ultima"));
        assert!(output(&real.workspace, cx).contains("uscita 0"));

        debug.arguments = vec!["aspetta".into()];
        save(&real.root, debug);
        real.workspace
            .update(cx, |workspace, cx| workspace.reload_configurations(cx));
        press("run.debug", cx);
        wait(cx, "avvio", |cx| {
            real.is_terminal_running(cx) && real.terminal(cx).contains("ultima")
        });
        real.wait_state(State::Running, cx);
        click("close-terminal-0", cx);
        cx.run_until_parked();
        assert_eq!(state(&real.workspace, cx), State::Idle);
    }

    #[gpui::test]
    #[ignore = "serve un ambiente virtuale con debugpy"]
    fn a_python_module(cx: &mut TestAppContext) {
        let files = [
            ("pacchetto/__init__.py", ""),
            (
                "pacchetto/avvio.py",
                "import sys\nn = 41\nprint(__name__, sys.argv[1:], n + 1)\n",
            ),
        ];
        let mut debug = debug(run::PYTHON, "pacchetto.avvio").unwrap();
        debug.module = true;
        debug.terminal = false;
        debug.arguments = vec!["a b".into()];
        let (real, cx) = Real::new(&files, Some(debug.clone()), cx);
        real.toggle("pacchetto/avvio.py", 2, cx);
        press("run.debug", cx);
        real.wait_stop("pacchetto/avvio.py", 2, cx);
        press("run.resume", cx);
        wait(cx, "fine", |cx| state(&real.workspace, cx) == State::Idle);
        let text = output(&real.workspace, cx);
        assert!(text.contains("__main__ ['a b'] 42"), "{text}");

        for (name, expected) in [
            ("manca.davvero", "il modulo «manca.davvero» non c'è"),
            ("pacchetto", "senza `__main__`"),
            ("-m pytest", "non è il nome di un modulo"),
        ] {
            debug.program = name.into();
            save(&real.root, debug.clone());
            real.workspace
                .update(cx, |workspace, cx| workspace.reload_configurations(cx));
            press("run.debug", cx);
            wait(cx, name, |cx| state(&real.workspace, cx) == State::Idle);
            let text = output(&real.workspace, cx);
            assert!(text.contains(expected), "{text}");
        }
    }

    #[gpui::test]
    #[ignore = "serve un ambiente virtuale con debugpy"]
    fn the_current_python_file(cx: &mut TestAppContext) {
        let files = [
            ("a b/prova.py", "n = 41\nprint('ciao', n)\n"),
            ("a.txt", ""),
        ];
        let (real, cx) = Real::new(&files, None, cx);
        let show = |name: &str, cx: &mut VisualTestContext| {
            real.workspace.update_in(cx, |workspace, window, cx| {
                workspace.selected_run = Some(crate::workspace::CURRENT_FILE.into());
                workspace.open_path(&real.root.join(name), false, window, cx)
            })
        };
        show("a.txt", cx);
        press("run.debug", cx);
        assert_eq!(state(&real.workspace, cx), State::Idle);
        assert!(message(&real.workspace, cx).contains("bisogno di una configurazione"));
        show("a b/prova.py", cx);
        real.toggle("a b/prova.py", 1, cx);
        press("run.debug", cx);
        real.wait_stop("a b/prova.py", 1, cx);
        press("run.resume", cx);
        wait(cx, "fine", |cx| state(&real.workspace, cx) == State::Idle);
        assert!(output(&real.workspace, cx).contains("ciao 41"));
        assert!(!real.root.join(".devme").exists(), "nessuna configurazione");
    }

    #[gpui::test]
    #[ignore = "servono Node 22.18 o successivo e js-debug"]
    fn the_current_node_file(cx: &mut TestAppContext) {
        let text = "let n = 41;\nconsole.log('ciao', n);\n";
        let typed = text.replace("n =", "n: number =");
        let files = [("a b/prova.js", text), ("prova.ts", typed.as_str())];
        let (real, cx) = Real::new(&files, None, cx);
        for (name, _) in files {
            real.workspace.update_in(cx, |workspace, window, cx| {
                workspace.selected_run = Some(crate::workspace::CURRENT_FILE.into());
                workspace.open_path(&real.root.join(name), false, window, cx)
            });
            real.toggle(name, 1, cx);
            press("run.debug", cx);
            real.wait_stop(name, 1, cx);
            press("run.resume", cx);
            wait(cx, "fine", |cx| state(&real.workspace, cx) == State::Idle);
            let text = output(&real.workspace, cx);
            assert!(text.contains("ciao 41"), "{text}");
        }
    }

    /// Un programma avviato dal test, come farebbe l'utente.
    struct Running(Child);

    impl Running {
        fn new(mut command: Command, root: &Path) -> Self {
            command.current_dir(root).stdin(Stdio::null());
            Self(command.process_group(0).spawn().unwrap())
        }

        /// Il conto che il programma scrive in `conto` va avanti.
        fn assert_working(&mut self, root: &Path, cx: &mut VisualTestContext) {
            let count = || fs::read_to_string(root.join("conto")).unwrap_or_default();
            // La fine del dialogo con il debugger può essere ancora in corso.
            std::thread::sleep(Duration::from_millis(500));
            let before = count();
            wait(cx, "il programma continua", |_| {
                let now = count();
                !now.is_empty() && now != before
            });
            assert!(self.0.try_wait().unwrap().is_none());
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            self.0.kill().ok();
            self.0.wait().ok();
        }
    }

    /// Si collega, si ferma alla riga `line`, si scollega da fermo, poi mentre gira, e infine
    /// chiudendo la finestra. Il programma deve continuare sempre.
    fn attach(
        real: Real,
        mut program: Running,
        start: impl Fn(&Real, &mut VisualTestContext),
        name: &str,
        line: usize,
        cx: &mut VisualTestContext,
    ) {
        let root = real.root.clone();
        program.assert_working(&root, cx);
        start(&real, cx);
        real.wait_state(State::Running, cx);
        real.toggle(name, line, cx);
        real.wait_stop(name, line, cx);
        press("run.stop", cx);
        assert_eq!(state(&real.workspace, cx), State::Idle);
        assert!(output(&real.workspace, cx).contains("il programma continua"));
        crate::dap::wait_closed();
        program.assert_working(&root, cx);

        // Di nuovo, con il breakpoint già messo.
        start(&real, cx);
        real.wait_stop(name, line, cx);
        real.toggle(name, line, cx);
        press("run.resume", cx);
        real.wait_state(State::Running, cx);
        program.assert_working(&root, cx);
        press("run.stop", cx);
        crate::dap::wait_closed();
        program.assert_working(&root, cx);

        // Fermo a un breakpoint mentre si chiude la finestra.
        real.toggle(name, line, cx);
        start(&real, cx);
        real.wait_stop(name, line, cx);
        let _folders = real.close(cx);
        program.assert_working(&root, cx);
    }

    /// Lo sceglie dall'elenco, cercandolo per numero.
    fn choose(real: &Real, id: u32, cx: &mut VisualTestContext) {
        cx.dispatch_action(crate::commands::ChooseProcess);
        wait(cx, "elenco", |cx| {
            real.workspace.read_with(cx, |workspace, cx| {
                let palette = workspace.palette.as_ref().unwrap().0.read(cx);
                palette.items.len() > 1
            })
        });
        cx.simulate_input(&id.to_string());
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    }

    const COUNT: &str = r#"#include <stdio.h>
#include <unistd.h>
int main(void) {
  for (int n = 0;; n++) {
    FILE *file = fopen("conto", "w");
    fprintf(file, "%d", n);
    fclose(file);
    usleep(5000);
  }
}
"#;

    #[gpui::test]
    #[ignore = "serve gdb 14 o successivo, oppure lldb-dap, e un compilatore C"]
    fn a_running_native_program(cx: &mut TestAppContext) {
        let (real, cx) = Real::new(&[("prova.c", COUNT)], None, cx);
        let program = Running::new(Command::new(real.root.join("prova")), &real.root);
        let id = program.0.id();
        attach(
            real,
            program,
            |real, cx| choose(real, id, cx),
            "prova.c",
            6,
            cx,
        );
    }

    const COUNT_PYTHON: &str = "import time
n = 0
while True:
    n += 1
    with open('conto', 'w') as file:
        file.write(str(n))
    time.sleep(0.005)
";

    #[gpui::test]
    #[ignore = "serve un ambiente virtuale con debugpy"]
    fn a_running_python_program(cx: &mut TestAppContext) {
        let (real, cx) = Real::new(&[("prova.py", COUNT_PYTHON)], None, cx);
        let mut command = Command::new(real.root.join(".venv/bin/python"));
        command.arg("prova.py");
        let program = Running::new(command, &real.root);
        let id = program.0.id();
        attach(
            real,
            program,
            |real, cx| choose(real, id, cx),
            "prova.py",
            3,
            cx,
        );
    }

    /// Con i sorgenti in un'altra cartella rispetto a quelli del programma.
    #[gpui::test]
    #[ignore = "serve un ambiente virtuale con debugpy"]
    fn a_listening_python_program(cx: &mut TestAppContext) {
        // Libera, perché il canale si chiude subito.
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let remote = temporary();
        let away = fs::canonicalize(remote.path()).unwrap();
        fs::write(away.join("prova.py"), COUNT_PYTHON).unwrap();
        let debug = DebugConfiguration {
            adapter: run::PYTHON.into(),
            program: format!("127.0.0.1:{port}"),
            attach: Some(Attach {
                local: "src".into(),
                remote: away.display().to_string(),
            }),
            ..DebugConfiguration::default()
        };
        let (real, cx) = Real::new(&[("src/prova.py", COUNT_PYTHON)], Some(debug), cx);
        press("run.debug", cx);
        wait(cx, "rifiuto", |cx| {
            state(&real.workspace, cx) == State::Idle
        });
        let text = output(&real.workspace, cx);
        assert!(text.contains("nessuno risponde"), "{text}");

        let mut command = Command::new(real.root.join(".venv/bin/python"));
        command.args(["-m", "debugpy", "--listen", &port.to_string()]);
        command.arg(away.join("prova.py"));
        let program = Running::new(command, &real.root);
        attach(
            real,
            program,
            |_, cx| press("run.debug", cx),
            "src/prova.py",
            3,
            cx,
        );
    }

    /// Un processo che non si lascia esaminare: il sistema risponde come quando lo vieta.
    #[cfg(target_os = "linux")]
    #[gpui::test]
    #[ignore = "serve gdb, un compilatore C e un ambiente virtuale con debugpy"]
    fn a_protected_program_is_explained(cx: &mut TestAppContext) {
        let code = COUNT.replace(
            "int main(void) {",
            "#include <sys/prctl.h>\nint main(void) { prctl(PR_SET_DUMPABLE, 0);",
        );
        let files = [("prova.c", code.as_str()), ("prova.py", "")];
        let (real, cx) = Real::new(&files, None, cx);
        let mut program = Running::new(Command::new(real.root.join("prova")), &real.root);
        program.assert_working(&real.root, cx);
        for adapter in [run::NATIVE, run::PYTHON] {
            real.workspace.update_in(cx, |workspace, window, cx| {
                let action = crate::commands::AttachProcess {
                    id: program.0.id(),
                    name: "prova".into(),
                    adapter,
                };
                workspace.attach_process(&action, window, cx)
            });
            wait(cx, adapter, |cx| state(&real.workspace, cx) == State::Idle);
            let text = message(&real.workspace, cx);
            assert!(text.contains("Collegamento non riuscito"), "{text}");
            assert!(
                text.contains("Puoi avviare il programma con Debug"),
                "{text}"
            );
            program.assert_working(&real.root, cx);
        }
    }
}
