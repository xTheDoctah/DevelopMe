//! Il server di sviluppo prima del debug nel browser, con un debugger che non si avvia.

use std::{net::TcpListener, time::Duration};

use developme_plugin_api::Process;

use super::*;
use crate::{
    debug_adapter::{Found, Link, Start},
    debug_terminal::Console,
    dev_server::Address,
};

fn found() -> Result<Found, String> {
    let process = Process {
        program: "/manca/davvero".into(),
        directory: std::env::temp_dir(),
        ..Process::default()
    };
    Ok(Found {
        adapter: "prova",
        link: Link::Program(process),
        start: Start::Launch,
        console: Console::Panel,
        launch: Value::Null,
    })
}

struct Page {
    workspace: Entity<Workspace>,
    port: u16,
    _folders: [TempDir; 2],
}

impl Page {
    /// Un indirizzo a cui non risponde nessuno.
    fn new(cx: &mut TestAppContext) -> (Self, &mut VisualTestContext) {
        cx.executor().allow_parking();
        let (config, project) = (temporary(), temporary());
        let (workspace, cx) = open(Some(project.path()), all_plugins(), &config, cx);
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let page = Self {
            workspace,
            port: listener.local_addr().unwrap().port(),
            _folders: [config, project],
        };
        (page, cx)
    }

    fn debug(
        &self,
        command: &str,
        found: impl FnOnce() -> Result<Found, String> + Send + 'static,
        cx: &mut VisualTestContext,
    ) {
        let configuration = RunConfiguration {
            name: "Web".into(),
            command: command.into(),
            ..RunConfiguration::default()
        };
        let address = Address::parse(&format!("127.0.0.1:{}", self.port));
        let root = self._folders[1].path().to_owned();
        self.workspace.update_in(cx, |workspace, window, cx| {
            workspace.debug_page(address, found, configuration, root, window, cx)
        });
    }

    fn is_serving(&self, cx: &VisualTestContext) -> bool {
        self.workspace.read_with(cx, |workspace, cx| {
            workspace.console.read(cx).running("Web").is_some()
        })
    }

    fn wait(
        &self,
        what: &str,
        cx: &mut VisualTestContext,
        mut done: impl FnMut(&mut VisualTestContext) -> bool,
    ) {
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(30) {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(20));
            if done(cx) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("attesa troppo lunga: {what}");
    }

    /// L'ultima riga del pannello, quando il debug è finito.
    fn error(&self, cx: &mut VisualTestContext) -> String {
        self.wait("fine", cx, |cx| state(&self.workspace, cx) == State::Idle);
        output(&self.workspace, cx)
    }
}

#[gpui::test]
fn the_server_starts_only_if_it_is_useful(cx: &mut TestAppContext) {
    let (page, cx) = Page::new(cx);
    page.debug("sleep 60", || Err("manca un browser".into()), cx);
    assert_eq!(page.error(cx), "manca un browser\n");
    assert!(!page.is_serving(cx));

    page.debug("", found, cx);
    let error = page.error(cx);
    assert!(error.contains("non ha un comando"), "{error}");

    // C'è già: si va subito al debugger, che non parte.
    let listener = TcpListener::bind(("127.0.0.1", page.port)).unwrap();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Write};
        let (mut stream, _) = listener.accept().unwrap();
        // Chiudendo con una richiesta letta a metà, la risposta potrebbe non arrivare.
        let lines = BufReader::new(stream.try_clone().unwrap()).lines();
        for line in lines {
            if line.unwrap().is_empty() {
                break;
            }
        }
        stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
    });
    page.debug("sleep 60", found, cx);
    let error = page.error(cx);
    assert!(error.contains("prova non si avvia"), "{error}");
    assert!(!page.is_serving(cx));
}

#[cfg(unix)]
#[gpui::test]
fn a_server_that_does_not_answer_can_be_cancelled(cx: &mut TestAppContext) {
    let (page, cx) = Page::new(cx);
    page.debug("exit 3", found, cx);
    let error = page.error(cx);
    assert!(error.contains("è finito prima di rispondere"), "{error}");

    page.debug("sleep 60", found, cx);
    page.wait("server", cx, |cx| page.is_serving(cx));
    assert_eq!(state(&page.workspace, cx), State::Starting);
    let waiting = page.workspace.read_with(cx, |workspace, cx| {
        let waiting = workspace.debugger.read(cx).waiting();
        waiting.map(str::to_owned)
    });
    assert!(waiting.unwrap().contains("Aspetto http://127.0.0.1:"));
    press("run.stop", cx);
    assert_eq!(state(&page.workspace, cx), State::Idle);
    page.wait("server fermo", cx, |cx| !page.is_serving(cx));

    // Nemmeno il tempo è infinito.
    page.debug("sleep 60", found, cx);
    page.wait("limite", cx, |cx| {
        cx.executor().advance_clock(Duration::from_secs(1));
        state(&page.workspace, cx) == State::Idle
    });
    let error = page.error(cx);
    assert!(error.contains("non risponde dopo 3 minuti"), "{error}");
    page.wait("server fermo", cx, |cx| !page.is_serving(cx));
}

/// Quello avviato dall'utente continua anche dopo.
#[cfg(unix)]
#[gpui::test]
fn the_server_of_the_user_is_left_alone(cx: &mut TestAppContext) {
    let (page, cx) = Page::new(cx);
    let configuration = RunConfiguration {
        name: "Web".into(),
        command: "sleep 60".into(),
        ..RunConfiguration::default()
    };
    page.workspace.update_in(cx, |workspace, window, cx| {
        let root = page._folders[1].path().to_owned();
        workspace.launch(&configuration, &root, window, cx)
    });
    page.debug("sleep 60", found, cx);
    page.wait("attesa", cx, |cx| {
        page.workspace.read_with(cx, |workspace, cx| {
            workspace.debugger.read(cx).waiting().is_some()
        })
    });
    press("run.stop", cx);
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert!(page.is_serving(cx));
}
