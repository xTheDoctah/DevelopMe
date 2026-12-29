//! Con js-debug. `FUCINA_JS_DEBUG` è la cartella in cui Fucina lo avrebbe scaricato.

use super::*;

/// Un progetto con questi file, che esegue `program`; i breakpoint vanno nel primo.
pub fn project<'a>(
    files: &[(&str, &str)],
    program: &str,
    cx: &'a mut TestAppContext,
) -> (Real, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    let (config, project) = (temporary(), temporary());
    let root = fs::canonicalize(project.path()).unwrap().join("a b");
    for (name, text) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let configuration = RunConfiguration {
        name: "Prova".into(),
        debug: Some(DebugConfiguration {
            adapter: run::NODE.into(),
            program: program.into(),
            arguments: vec!["due parole".into()],
            ..DebugConfiguration::default()
        }),
        ..RunConfiguration::default()
    };
    run::save(&root, vec![configuration]).unwrap();
    let (workspace, cx) = open(Some(&root), all_plugins(), &config, cx);
    workspace.update(cx, |workspace, _| {
        workspace.sdks.js_debug = env::var_os("FUCINA_JS_DEBUG").unwrap().into();
    });
    let real = Real {
        workspace,
        id: root.join("id"),
        path: root.join(files[0].0),
        _folders: [config, project],
    };
    (real, cx)
}

const JAVASCRIPT: &str = "const fs = require('fs');
function cresci(m) {
  m++;
  return m;
}
let n = 41;
function main() {
  let n = 41;
  fs.writeFileSync('id', String(process.pid));
  n = cresci(n);
  process.stdout.write(process.argv[2] + '\\n');
  setInterval(() => {
    n++;
  }, 10);
}
main();
";

#[gpui::test]
#[ignore = "servono Node e js-debug"]
fn a_javascript_program(cx: &mut TestAppContext) {
    let (real, cx) = project(&[("prova.js", JAVASCRIPT)], "prova.js", cx);
    // In V8 uscendo dalla funzione si arriva già alla riga dopo la chiamata.
    real.exercise([9, 2, 11, 12], cx);
    close(real, cx);
}

/// Il tipo delle variabili sparisce, le righe no.
#[gpui::test]
#[ignore = "servono Node 22.18 o successivo e js-debug"]
fn a_typescript_program(cx: &mut TestAppContext) {
    let code = JAVASCRIPT.replace("(m)", "(m: number): number");
    let (real, cx) = project(&[("prova.ts", &code)], "prova.ts", cx);
    // In V8 uscendo dalla funzione si arriva già alla riga dopo la chiamata.
    real.exercise([9, 2, 11, 12], cx);
    close(real, cx);
}

/// `src/main.ts` compilato da `tsc`, con una riga in più all'inizio.
#[gpui::test]
#[ignore = "servono Node e js-debug"]
fn compiled_code_stops_in_its_source(cx: &mut TestAppContext) {
    let source =
        "enum Colore { Rosso = 7 }\nconst n: number = 41;\nconsole.log(n + Colore.Rosso);\n";
    let compiled = "\"use strict\";\nvar Colore;\n(function (Colore) {\n    \
        Colore[Colore[\"Rosso\"] = 7] = \"Rosso\";\n})(Colore || (Colore = {}));\nconst n = 41;\n\
        console.log(n + Colore.Rosso);\n//# sourceMappingURL=main.js.map\n";
    let map = r#"{"version":3,"file":"main.js","sourceRoot":"","sources":["../src/main.ts"],"names":[],"mappings":";AAAA,IAAK,MAAoB;AAAzB,WAAK,MAAM;IAAG,qCAAS,CAAA;AAAC,CAAC,EAApB,MAAM,KAAN,MAAM,QAAc;AACzB,MAAM,CAAC,GAAW,EAAE,CAAC;AACrB,OAAO,CAAC,GAAG,CAAC,CAAC,GAAG,MAAM,CAAC,KAAK,CAAC,CAAC"}"#;
    let files = [
        ("src/main.ts", source),
        ("dist/main.js", compiled),
        ("dist/main.js.map", map),
    ];
    let (real, cx) = project(&files, "dist/main.js", cx);
    toggle(&real.workspace, &real.path, 2, cx);
    press("run.debug", cx);
    real.wait_stop(2, cx);
    press("run.resume", cx);
    let output = finish(&real, cx);
    assert!(
        output.contains("48\n") && output.contains("Terminato"),
        "{output}"
    );
}

/// Un breakpoint nel figlio e uno nel padre, che si fermano insieme.
#[gpui::test]
#[ignore = "servono Node e js-debug"]
fn child_processes_are_followed(cx: &mut TestAppContext) {
    let code = "const { fork } = require('child_process');
if (process.argv[2] === 'figlio') {
  const f = 6 * 7;
  setInterval(() => {}, 1000);
} else {
  require('fs').writeFileSync('id', String(process.pid));
  const figlio = fork(__filename, ['figlio']);
  figlio.on('spawn', () => {
    const p = 5;
    setInterval(() => {}, 1000);
  });
}
";
    let (real, cx) = project(&[("prova.js", code)], "prova.js", cx);
    let workspace = &real.workspace;
    toggle(workspace, &real.path, 3, cx);
    toggle(workspace, &real.path, 9, cx);
    press("run.debug", cx);
    wait(cx, "fermi tutti e due", |cx| {
        workspace.read_with(cx, |workspace, cx| {
            let session = workspace.debugger.read(cx).session();
            session.is_some_and(|session| session.threads.len() == 2)
        })
    });
    let first = execution(workspace, cx).1.unwrap();
    press("run.resume", cx);
    real.wait_stop(12 - first, cx);
    real.wait_row(if first == 3 { "p=5" } else { "f=42" }, cx);
    assert!(real.alive());
    press("run.stop", cx);
    wait(cx, "fine", |_| !real.alive());
    press("run.debug", cx);
    wait(cx, "di nuovo", |cx| state(workspace, cx) == State::Stopped);
    close(real, cx);
}

#[gpui::test]
#[ignore = "servono Node e js-debug"]
fn a_program_that_fails_is_reported(cx: &mut TestAppContext) {
    let code = "console.log('ciao', { a: 1 });\nthrow new Error('guasto');\n";
    let (real, cx) = project(&[("prova.mjs", code)], "prova.mjs", cx);
    press("run.debug", cx);
    let output = finish(&real, cx);
    assert!(output.contains("ciao { a: 1 }"), "{output}");
    assert!(output.contains("Error: guasto"), "{output}");
    assert!(!output.contains("Debugger attached"), "{output}");
}

/// `FUCINA_TSX` è una cartella `node_modules` con tsx. Le enum senza di lui non funzionano.
#[gpui::test]
#[ignore = "servono Node, js-debug e tsx"]
fn tsx_is_used_if_the_project_has_it(cx: &mut TestAppContext) {
    let code = "enum Colore { Rosso = 7 }\nconst n: number = 41;\nconsole.log(n + Colore.Rosso);\n";
    let (real, cx) = project(&[("prova.ts", code)], "prova.ts", cx);
    let modules = env::var_os("FUCINA_TSX").unwrap();
    symlink(modules, real.path.with_file_name("node_modules")).unwrap();
    toggle(&real.workspace, &real.path, 2, cx);
    press("run.debug", cx);
    real.wait_stop(2, cx);
    press("run.resume", cx);
    let output = finish(&real, cx);
    assert!(output.contains("48\n"), "{output}");
}

/// Ferma premuto in momenti diversi dell'avvio.
#[gpui::test]
#[ignore = "servono Node e js-debug"]
fn stopping_early_leaves_nothing_behind(cx: &mut TestAppContext) {
    let (real, cx) = project(&[("prova.js", JAVASCRIPT)], "prova.js", cx);
    for pause in [0, 60, 150, 250, 400] {
        fs::remove_file(&real.id).ok();
        press("run.debug", cx);
        wait(cx, "sessione", |cx| {
            real.workspace.read_with(cx, |workspace, cx| {
                workspace.debugger.read(cx).session().is_some()
            })
        });
        std::thread::sleep(Duration::from_millis(pause));
        cx.run_until_parked();
        press("run.stop", cx);
        assert_eq!(state(&real.workspace, cx), State::Idle);
        crate::dap::wait_closed();
        if real.id.exists() {
            wait(cx, "fine del programma", |_| !real.alive());
        }
    }
}
