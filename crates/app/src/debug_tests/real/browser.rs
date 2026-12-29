//! Con js-debug e un browser vero, sempre senza finestre. `FUCINA_BROWSER` è il browser, e
//! `FUCINA_ANGULAR` un progetto di Angular con i suoi pacchetti, che la prova modifica.

use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    thread,
};

use super::*;

fn configuration(command: &str, port: u16) -> RunConfiguration {
    let browser = env::var("FUCINA_BROWSER").unwrap();
    RunConfiguration {
        name: "Prova".into(),
        command: command.into(),
        environment: [
            ("CHROME_PATH".to_owned(), browser),
            ("NG_CLI_ANALYTICS".to_owned(), "false".to_owned()),
        ]
        .into(),
        debug: Some(DebugConfiguration {
            adapter: run::BROWSER.into(),
            program: format!("http://localhost:{port}/"),
            arguments: vec!["--headless=new".into()],
            ..DebugConfiguration::default()
        }),
        ..RunConfiguration::default()
    }
}

fn start<'a>(
    root: &Path,
    configuration: RunConfiguration,
    source: &str,
    cx: &'a mut TestAppContext,
) -> (Real, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    let config = temporary();
    run::save(root, vec![configuration]).unwrap();
    let (workspace, cx) = open(Some(root), all_plugins(), &config, cx);
    workspace.update(cx, |workspace, _| {
        workspace.sdks.js_debug = env::var_os("FUCINA_JS_DEBUG").unwrap().into();
    });
    let real = Real {
        workspace,
        path: root.join(source),
        id: root.join("id"),
        _folders: [config, temporary()],
    };
    (real, cx)
}

/// Una prova per volta: [`profiles`] vede quelli di tutto il processo.
static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// I profili di questa prova.
fn profiles() -> Vec<PathBuf> {
    let name = format!("fucina-browser-{}-", std::process::id());
    let entries = fs::read_dir(env::temp_dir()).unwrap().flatten();
    let entries = entries.map(|entry| entry.path());
    entries
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&name)
        })
        .collect()
}

fn is_browser_open(profile: &Path) -> bool {
    let mut search = Command::new("pgrep");
    search
        .arg("-f")
        .arg(format!("user-data-dir={}", profile.display()));
    search.output().unwrap().status.success()
}

/// Il profilo della sessione in corso, che ha un browser.
fn profile() -> PathBuf {
    let found = profiles();
    assert_eq!(found.len(), 1);
    assert!(is_browser_open(&found[0]));
    found[0].clone()
}

fn assert_closed(profile: &Path) {
    crate::dap::wait_closed();
    assert!(!is_browser_open(profile));
    assert!(!profile.exists());
}

fn evaluate(real: &Real, expression: &str, cx: &mut VisualTestContext) {
    real.workspace.update(cx, |workspace, cx| {
        (workspace.debugger).update(cx, |debugger, _| debugger.evaluate(expression))
    });
}

/// Una pagina con `dist/main.js`, compilato da `src/main.ts` da `tsc`.
fn serve(root: PathBuf) -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = move |mut stream: TcpStream| -> std::io::Result<()> {
        let mut request = String::new();
        let mut reader = BufReader::new(stream.try_clone()?);
        if reader.read_line(&mut request)? == 0 {
            // I browser aprono connessioni in anticipo.
            return Ok(());
        }
        let mut line = String::new();
        while reader.read_line(&mut line)? > 2 {
            line.clear();
        }
        let path = request.split(' ').nth(1).unwrap_or_default();
        let path = if path == "/" { "/index.html" } else { path };
        let kind = match path.rsplit('.').next() {
            Some("html") => "text/html",
            Some("js") => "text/javascript",
            _ => "application/json",
        };
        let (status, body) = match fs::read(root.join(&path[1..])) {
            Ok(body) => ("200 OK", body),
            Err(_) => ("404 Not Found", Vec::new()),
        };
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n",
            body.len()
        )?;
        stream.write_all(&body)
    };
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            answer(stream).ok();
        }
    });
    port
}

/// Il server c'è già, e resta.
#[gpui::test]
#[ignore = "servono Node, js-debug e un browser"]
fn a_typescript_page(cx: &mut TestAppContext) {
    let _alone = ALONE.lock().unwrap_or_else(|error| error.into_inner());
    let source =
        "enum Colore { Rosso = 7 }\nconst n: number = 41;\nconsole.log(n + Colore.Rosso);\n";
    let compiled = "\"use strict\";\nvar Colore;\n(function (Colore) {\n    \
        Colore[Colore[\"Rosso\"] = 7] = \"Rosso\";\n})(Colore || (Colore = {}));\nconst n = 41;\n\
        console.log(n + Colore.Rosso);\n//# sourceMappingURL=main.js.map\n";
    let map = r#"{"version":3,"file":"main.js","sourceRoot":"","sources":["../src/main.ts"],"names":[],"mappings":";AAAA,IAAK,MAAoB;AAAzB,WAAK,MAAM;IAAG,qCAAS,CAAA;AAAC,CAAC,EAApB,MAAM,KAAN,MAAM,QAAc;AACzB,MAAM,CAAC,GAAW,EAAE,CAAC;AACrB,OAAO,CAAC,GAAG,CAAC,CAAC,GAAG,MAAM,CAAC,KAAK,CAAC,CAAC"}"#;
    let folder = temporary();
    let root = fs::canonicalize(folder.path()).unwrap().join("a b");
    let page = "<!doctype html><script src=\"dist/main.js\"></script>\
        <script>console.error('male', {a: 1}); setTimeout(() => { throw new Error('guasto') })</script>";
    for (name, text) in [
        ("sito/src/main.ts", source),
        ("sito/dist/main.js", compiled),
        ("sito/dist/main.js.map", map),
        ("sito/index.html", page),
    ] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let port = serve(root.join("sito"));
    let mut configuration = configuration("exit 1", port);
    configuration.debug.as_mut().unwrap().web_root = "sito".into();
    let (real, cx) = start(&root, configuration, "sito/src/main.ts", cx);
    toggle(&real.workspace, &real.path, 2, cx);
    press("run.debug", cx);
    real.wait_stop(2, cx);
    let first = profile();
    press("run.resume", cx);
    wait(cx, "console", |cx| {
        let output = output(&real.workspace, cx);
        output.contains("48\n") && output.contains("male {a: 1}") && output.contains("guasto")
    });
    // La pagina resta aperta: la sessione finisce solo con Ferma.
    assert_eq!(state(&real.workspace, cx), State::Running);
    press("run.stop", cx);
    assert_eq!(state(&real.workspace, cx), State::Idle);
    assert_closed(&first);
    assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());

    // Chiudendo la finestra dell'editor.
    press("run.debug", cx);
    real.wait_stop(2, cx);
    let second = profile();
    drop(real);
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
    assert_closed(&second);
}

const COMPONENT: &str = "import { Component, signal } from '@angular/core';
import { RouterOutlet } from '@angular/router';

@Component({
  imports: [RouterOutlet],
  selector: 'app-root',
  styles: [],
  template: `<h1>Ciao da {{ title() }}!</h1><router-outlet />`,
})
export class App {
  protected readonly title = signal('prova');
  protected giri = 0;

  constructor() {
    const saluto = 'ciao ' + this.title();
    console.log(saluto);
    setInterval(() => this.conta(), 200);
  }

  conta() {
    this.giri++;
    if (this.giri === 5) console.log('cinque', { giri: this.giri });
  }
}
";

/// Il server lo avvia il debug, che alla fine lo ferma.
#[gpui::test]
#[ignore = "servono Node, js-debug, un browser e un progetto di Angular"]
fn an_angular_component(cx: &mut TestAppContext) {
    let _alone = ALONE.lock().unwrap_or_else(|error| error.into_inner());
    let root = fs::canonicalize(env::var_os("FUCINA_ANGULAR").unwrap()).unwrap();
    fs::write(root.join("src/app/app.ts"), COMPONENT).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let command = format!("npm start -- --port {port}");
    let (real, cx) = start(&root, configuration(&command, port), "src/app/app.ts", cx);
    // Prima che la pagina si carichi: la riga dopo `const saluto`.
    toggle(&real.workspace, &real.path, 15, cx);
    press("run.debug", cx);
    real.wait_stop(15, cx);
    let profile = profile();
    real.wait_row("saluto='ciao prova'", cx);
    // A pagina caricata.
    toggle(&real.workspace, &real.path, 20, cx);
    press("run.resume", cx);
    real.wait_stop(20, cx);
    let refused = real.workspace.read_with(cx, |workspace, cx| {
        let session = workspace.debugger.read(cx).session().unwrap();
        session.rejected().count()
    });
    assert_eq!(refused, 0);
    // Dopo una ricarica valgono ancora tutti e due.
    evaluate(&real, "location.reload()", cx);
    // Riprendendo prima della risposta, js-debug la annulla.
    real.wait_row("location.reload()=undefined", cx);
    press("run.resume", cx);
    real.wait_stop(15, cx);
    press("run.resume", cx);
    real.wait_stop(20, cx);
    // Un passo non deve finire dentro Angular.
    press("run.step-over", cx);
    real.wait_stop(21, cx);
    toggle(&real.workspace, &real.path, 20, cx);
    press("run.resume", cx);
    wait(cx, "console", |cx| {
        let output = output(&real.workspace, cx);
        output.contains("ciao prova\n") && output.contains("cinque {giri: 5}")
    });
    press("run.stop", cx);
    assert_closed(&profile);
    wait(cx, "server fermo", |_| {
        TcpStream::connect(("localhost", port)).is_err()
    });
    let running = real
        .workspace
        .read_with(cx, |workspace, cx| workspace.console.read(cx).is_running());
    assert!(!running);
}
