//! La finestra dei progetti nuovi, con un servizio finto e, dove serve la rete, con quelli veri.

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

use gpui::{Entity, TestAppContext, VisualTestContext, px, size};

use crate::{
    archive::tests::{gzip, tar},
    initializr::tests::SAVED,
    new_project::{
        ARTIFACT, GROUP, Item, NAME, NewProject, PACKAGE, PLACE, SEARCH, SOURCE, Service,
    },
    run,
    tests::{all_plugins, click, open, press, temporary, text, wait_until},
    workspace::Workspace,
};

/// Un servizio su questo computer. `answer` riceve la prima riga di ogni richiesta e risponde con
/// il codice e il contenuto, o non risponde affatto.
struct Site {
    address: String,
    /// Le richieste ricevute, con le intestazioni.
    requests: Arc<Mutex<Vec<String>>>,
    closed: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

type Answer = Option<(u16, Vec<u8>)>;

impl Site {
    fn new(answer: impl Fn(&str) -> Answer + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (requests, closed) = (Arc::<Mutex<Vec<String>>>::default(), Arc::default());
        let (seen, stop) = (requests.clone(), Arc::<AtomicBool>::clone(&closed));
        let thread = thread::spawn(move || {
            // Quelle senza risposta restano aperte finché c'è il servizio.
            let mut silent = Vec::new();
            for stream in listener.incoming() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let mut stream = stream.unwrap();
                let lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let lines = lines.map_while(Result::ok);
                let head: Vec<_> = lines.take_while(|line| !line.is_empty()).collect();
                let found = answer(&head[0]);
                seen.lock().unwrap().push(head.join("\n"));
                let Some((code, body)) = found else {
                    silent.push(stream);
                    continue;
                };
                let head = format!(
                    "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).ok();
                stream.write_all(&body).ok();
            }
        });
        Self {
            address,
            requests,
            closed,
            thread: Some(thread),
        }
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
        TcpStream::connect(self.address.trim_start_matches("http://")).ok();
        self.thread.take().unwrap().join().ok();
    }
}

const APPLICATION: &str = "package com.example.negozio;\n\n@SpringBootApplication\n\
                           public class NegozioApplication {\n}\n";

fn spring_archive() -> Vec<u8> {
    gzip(&tar(&[
        (
            "pom.xml",
            b'0',
            0o644,
            "<artifactId>spring-boot-maven-plugin</artifactId>",
        ),
        ("mvnw", b'0', 0o755, "#!/bin/sh\n"),
        ("mvnw.cmd", b'0', 0o644, ""),
        (
            "src/main/java/com/example/negozio/NegozioApplication.java",
            b'0',
            0o644,
            APPLICATION,
        ),
    ]))
}

fn spring() -> Site {
    Site::new(|request| {
        Some(match request.starts_with("GET /starter.tgz?") {
            true => (200, spring_archive()),
            false => (200, SAVED.into()),
        })
    })
}

fn view(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Option<Entity<NewProject>> {
    workspace.read_with(cx, |workspace, _| {
        workspace.new_project.as_ref().map(|(view, _)| view.clone())
    })
}

/// Apre la finestra dal menu del progetto, con il servizio a questo indirizzo.
fn open_view(
    workspace: &Entity<Workspace>,
    site: &str,
    cx: &mut VisualTestContext,
) -> Entity<NewProject> {
    click("project", cx);
    click("item-file.new-project", cx);
    cx.run_until_parked();
    let view = view(workspace, cx).unwrap();
    view.update(cx, |view, _| view.tools.site = site.to_owned());
    view
}

fn error(view: &Entity<NewProject>, cx: &VisualTestContext) -> String {
    view.read_with(cx, |view, _| view.error.clone().unwrap_or_default())
}

fn is_ready(view: &Entity<NewProject>, cx: &VisualTestContext) -> bool {
    view.read_with(cx, |view, _| matches!(view.service, Service::Ready(_)))
}

fn field(view: &Entity<NewProject>, field: usize, cx: &VisualTestContext) -> String {
    view.read_with(cx, |view, cx| view.text(field, cx))
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap().flatten();
    let mut names: Vec<_> =
        (entries.map(|entry| entry.file_name().into_string().unwrap())).collect();
    names.sort();
    names
}

/// Porta il cursore su un controllo con Tab.
fn tab_to(view: &Entity<NewProject>, item: Item, cx: &mut VisualTestContext) {
    for _ in 0..30 {
        let found = view.update_in(cx, |view, window, cx| {
            view.items().contains(&item) && view.focus_of(item, cx).is_focused(window)
        });
        if found {
            return;
        }
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
    }
    panic!("Tab non arriva a {item:?}");
}

fn is_opened(workspace: &Entity<Workspace>, root: &Path, cx: &VisualTestContext) -> bool {
    workspace.read_with(cx, |workspace, cx| {
        workspace.project(cx).as_deref() == Some(root)
    })
}

#[gpui::test]
fn a_spring_project_is_created_with_the_keyboard(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let near = folder.path().join("vecchio");
    fs::create_dir(&near).unwrap();
    let site = spring();
    let (workspace, cx) = open(Some(&near), all_plugins(), &config, cx);
    let view = open_view(&workspace, &site.address, cx);
    cx.simulate_input("negozio");
    cx.run_until_parked();
    assert!(site.requests().is_empty(), "la rete non si usa da sola");

    // Dal nome all'elenco dei generatori, e fino al primo.
    cx.simulate_keystrokes("shift-tab");
    cx.simulate_keystrokes("up up up up");
    wait_until(cx, |cx| is_ready(&view, cx));
    assert_eq!(field(&view, GROUP, cx), "com.example");
    assert_eq!(field(&view, ARTIFACT, cx), "negozio");
    assert_eq!(field(&view, PACKAGE, cx), "com.example.negozio");

    // Il package segue gli altri campi finché non lo si cambia.
    tab_to(&view, Item::Field(ARTIFACT), cx);
    press("edit.select-all", cx);
    cx.simulate_input("mio-negozio");
    cx.run_until_parked();
    assert_eq!(field(&view, PACKAGE, cx), "com.example.mio_negozio");
    tab_to(&view, Item::Field(PACKAGE), cx);
    press("edit.select-all", cx);
    cx.simulate_input("it.prova");
    tab_to(&view, Item::Field(NAME), cx);
    cx.simulate_input("2");
    cx.run_until_parked();
    assert_eq!(field(&view, ARTIFACT, cx), "mio-negozio");
    assert_eq!(field(&view, PACKAGE, cx), "it.prova");

    tab_to(&view, Item::Choice("type"), cx);
    cx.simulate_keystrokes("right right right");
    tab_to(&view, Item::Field(SEARCH), cx);
    cx.simulate_input("spring web");
    cx.simulate_keystrokes("enter");
    press("edit.select-all", cx);
    cx.simulate_input("sql");
    // Due risultati sotto lo stesso titolo: si sceglie il secondo.
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    let chosen = view.read_with(cx, |view, _| view.chosen.clone());
    assert_eq!(chosen, ["web", "h2"]);
    assert!(!view.read_with(cx, |view, _| view.is_creating()));

    // Fuori dalla ricerca Invio crea.
    cx.simulate_keystrokes("tab enter");
    let root = folder.path().join("negozio2");
    wait_until(cx, |cx| is_opened(&workspace, &root, cx));
    assert_eq!(text(&workspace, cx), APPLICATION);
    assert!(root.join(".git").is_dir());
    assert_eq!(names(folder.path()), ["negozio2", "vecchio"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(root.join("mvnw"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o100, 0o100);
    }
    workspace.read_with(cx, |workspace, _| {
        let selected = workspace.selected_configuration().unwrap();
        assert!(selected.command.ends_with(" spring-boot:run"));
        let debug = selected.debug.as_ref().unwrap();
        assert_eq!(debug.adapter, run::JAVA);
        assert_eq!(debug.program, "com.example.negozio.NegozioApplication");
    });

    // Solo ciò che si vede nella finestra, e nulla che dica chi è l'utente.
    let requests = site.requests();
    assert_eq!(requests.len(), 2);
    let request = &requests[1];
    for wanted in [
        "type=maven-project",
        "bootVersion=4.2.1",
        "groupId=com.example",
        "artifactId=mio-negozio",
        "name=negozio2",
        "packageName=it.prova",
        "dependencies=web%2Ch2",
        "User-Agent: fucina/",
    ] {
        // Secondo la versione, curl scrive `%2C` o `%2c`.
        let found = request.to_lowercase().contains(&wanted.to_lowercase());
        assert!(found, "{request}");
    }
    let sent = requests.concat().to_lowercase();
    let home = dirs::home_dir().unwrap().display().to_string();
    let place = folder.path().display().to_string();
    for private in [home.as_str(), &place, &place.replace('/', "%2F")] {
        assert!(!sent.contains(&private.to_lowercase()), "{requests:?}");
    }
}

#[gpui::test]
fn problems_leave_the_window_as_it_was(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let near = folder.path().join("vecchio");
    fs::create_dir(&near).unwrap();
    // Le risposte del servizio, una dopo l'altra.
    let answers = Arc::new(Mutex::new(vec![
        (200, b"<html>manutenzione</html>".to_vec()),
        (503, Vec::new()),
        (200, SAVED.into()),
        (400, br#"{"message": "Dipendenza sconosciuta"}"#.to_vec()),
        (200, b"<html>accedi alla rete</html>".to_vec()),
        (200, gzip(&tar(&[("../fuori", b'0', 0o644, "x")]))),
    ]));
    let site = Site::new(move |_| Some(answers.lock().unwrap().remove(0)));
    let (workspace, cx) = open(Some(&near), all_plugins(), &config, cx);
    // Una porta su cui non risponde nessuno.
    let nobody = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let view = open_view(&workspace, &nobody, cx);
    cx.simulate_input("negozio");
    click("template-spring", cx);
    let failure = |view: &Entity<NewProject>, cx: &VisualTestContext| {
        view.read_with(cx, |view, _| match &view.service {
            Service::Failed(error) => error.clone(),
            _ => String::new(),
        })
    };
    wait_until(cx, |cx| failure(&view, cx).contains("Controlla la rete"));
    // Senza metadati non si chiede nulla.
    click("project-create", cx);
    assert!(error(&view, cx).contains("aspetta o riprova"));

    view.update(cx, |view, _| view.tools.site = site.address.clone());
    for expected in ["non è quella attesa", "errore 503"] {
        cx.run_until_parked();
        click("service-retry", cx);
        wait_until(cx, |cx| failure(&view, cx).contains(expected));
    }
    cx.run_until_parked();
    click("service-retry", cx);
    wait_until(cx, |cx| is_ready(&view, cx));

    // Una dipendenza che non va con la versione scelta ferma tutto prima della richiesta.
    view.update(cx, |view, cx| view.toggle_dependency("azure-support", cx));
    click("project-create", cx);
    assert!(error(&view, cx).contains("non funziona con Spring Boot 4.2.1"));
    view.update(cx, |view, cx| view.toggle_dependency("azure-support", cx));
    assert_eq!(site.requests().len(), 3);

    for expected in ["Dipendenza sconosciuta", "non è un archivio", "fuori"] {
        click("project-create", cx);
        wait_until(cx, |cx| error(&view, cx).contains(expected));
        assert_eq!(names(folder.path()), ["vecchio"]);
        assert_eq!(field(&view, NAME, cx), "negozio");
    }

    // Una cartella piena non si tocca, qualunque sia il generatore.
    fs::create_dir(folder.path().join("negozio")).unwrap();
    fs::write(folder.path().join("negozio/mio.txt"), "mio").unwrap();
    for generator in ["template-spring", "template-vite"] {
        click(generator, cx);
        cx.run_until_parked();
        click("project-create", cx);
        assert!(error(&view, cx).contains("esiste già"));
    }
    assert_eq!(names(&folder.path().join("negozio")), ["mio.txt"]);
    assert_eq!(site.requests().len(), 6);
}

#[gpui::test]
fn creation_can_be_cancelled(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let near = folder.path().join("vecchio");
    fs::create_dir(&near).unwrap();
    // I metadati arrivano, il progetto mai.
    let site = Site::new(|request| {
        (!request.contains("/starter.tgz")).then(|| (200, SAVED.as_bytes().to_vec()))
    });
    let (workspace, cx) = open(Some(&near), all_plugins(), &config, cx);
    let view = open_view(&workspace, &site.address, cx);
    cx.simulate_input("negozio");
    click("template-spring", cx);
    wait_until(cx, |cx| is_ready(&view, cx));
    click("project-create", cx);
    wait_until(cx, |_| site.requests().len() == 2);
    assert_eq!(names(folder.path()).len(), 2, "la cartella di lavoro");

    // Un comando che apre altro non la ferma; Esc sì, e la finestra resta.
    press("view.palette", cx);
    cx.simulate_keystrokes("escape");
    assert!(view.read_with(cx, |view, _| view.is_creating()));
    view.update_in(cx, |view, window, cx| {
        let focus = view.focus_of(Item::Field(NAME), cx);
        window.focus(&focus, cx);
    });
    cx.simulate_keystrokes("escape");
    assert!(error(&view, cx).contains("annullata"));
    wait_until(cx, |_| names(folder.path()) == ["vecchio"]);
    assert_eq!(field(&view, NAME, cx), "negozio");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(self::view(&workspace, cx).is_none());
}

#[gpui::test]
fn every_control_is_reached_even_in_a_small_window(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let site = spring();
    let (workspace, cx) = open(Some(folder.path()), all_plugins(), &config, cx);
    let view = open_view(&workspace, &site.address, cx);
    cx.simulate_input("negozio");
    click("template-spring", cx);
    wait_until(cx, |cx| is_ready(&view, cx));
    for window in [size(px(1200.), px(900.)), size(px(520.), px(400.))] {
        cx.simulate_resize(window);
        let generators = view.read_with(cx, |view, _| view.generators.clone());
        for (index, generator) in generators.into_iter().enumerate() {
            view.update_in(cx, |view, window, cx| {
                view.choose_generator(index, cx);
                window.focus(&view.list, cx);
            });
            cx.run_until_parked();
            let bounds = |selector: String, cx: &mut VisualTestContext| {
                let selector: &'static str = selector.leak();
                cx.debug_bounds(selector)
                    .unwrap_or_else(|| panic!("manca {selector}"))
            };
            let popup = bounds("new-project".into(), cx);
            let chosen = bounds(format!("template-{}", generator.id()), cx);
            assert!(popup.contains(&chosen.center()), "{generator:?} {chosen:?}");
            for button in ["project-create", "project-cancel"] {
                let found = bounds(button.into(), cx);
                assert!(
                    popup.contains(&found.origin) && popup.contains(&found.bottom_right()),
                    "{button} in {window:?}: {found:?} {popup:?}"
                );
            }
            let items = view.read_with(cx, |view, _| view.items());
            for item in items {
                cx.simulate_keystrokes("tab");
                cx.run_until_parked();
                let focused = view.update_in(cx, |view, window, cx| {
                    view.focus_of(item, cx).is_focused(window)
                });
                assert!(focused, "{generator:?} {item:?}");
                let found = match item {
                    Item::Field(index) => bounds(format!("project-field-{index}"), cx),
                    Item::Choice(id) => bounds(format!("choice-{id}"), cx),
                    Item::Switch(id) => bounds(format!("project-{id}"), cx),
                };
                let footer = bounds("project-create".into(), cx).top();
                assert!(
                    found.top() >= popup.top() && found.top() + px(20.) <= footer,
                    "{generator:?} {item:?} in {window:?}: {found:?}"
                );
                assert!(found.size.width > px(100.), "{item:?} {found:?}");
            }
            // Dopo l'ultimo si torna all'elenco, e indietro all'ultimo.
            cx.simulate_keystrokes("tab");
            let on_list = |cx: &mut VisualTestContext| {
                view.update_in(cx, |view, window, _| view.list.is_focused(window))
            };
            assert!(on_list(cx));
            cx.simulate_keystrokes("shift-tab");
            assert!(!on_list(cx));
        }
    }

    // Le scelte con le frecce, gli interruttori con lo spazio.
    view.update(cx, |view, cx| view.choose_generator(1, cx));
    cx.run_until_parked();
    tab_to(&view, Item::Choice("style"), cx);
    cx.simulate_keystrokes("right right left");
    tab_to(&view, Item::Switch("ssr"), cx);
    cx.simulate_keystrokes("space");
    let command = view.read_with(cx, |view, cx| view.npx(cx).unwrap().join(" "));
    assert!(command.contains("--style=scss") && command.contains("--ssr=true"));
    assert_eq!(
        field(&view, NAME, cx),
        "negozio",
        "lo spazio non finisce nei campi"
    );
}

/// Un Node finto, in cui `npx` è questo programma.
#[cfg(unix)]
fn fake_node(folder: &Path, npx: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let programs = folder.join("programmi");
    fs::create_dir_all(&programs).unwrap();
    for (name, script) in [("node", ""), ("npx", npx)] {
        let path = programs.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    programs
}

#[cfg(unix)]
#[gpui::test]
fn official_programs_create_the_project(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let near = folder.path().join("lavoro/vecchio");
    fs::create_dir_all(&near).unwrap();
    let (workspace, cx) = open(Some(&near), all_plugins(), &config, cx);
    let view = open_view(&workspace, "", cx);
    cx.simulate_input("Il Mio Sito");
    click("template-vite", cx);
    cx.run_until_parked();
    let broken = "mkdir $3; echo 'npm notice x'; echo 'Serve Node 99' >&2; exit 1";
    let programs = fake_node(folder.path(), broken);
    view.update(cx, |view, _| {
        view.tools.programs = [&*programs, Path::new("/usr/bin"), Path::new("/bin")]
            .map(Path::to_owned)
            .into();
        // Senza nvm, così non si trova un Node vero.
        view.tools.sdks.nvm = folder.path().join("nvm");
    });
    click("project-create", cx);
    wait_until(cx, |cx| !error(&view, cx).is_empty());
    assert_eq!(error(&view, cx), "Serve Node 99");
    assert_eq!(names(&folder.path().join("lavoro")), ["vecchio"]);

    let working = r#"echo "$@" > comando; mkdir -p $3/src; echo app > $3/src/App.tsx
        echo '{"scripts": {"dev": "vite", "build": "vite build"}}' > $3/package.json"#;
    fake_node(folder.path(), working);
    // Installerebbe davvero: qui no.
    click("project-install", cx);
    click("project-create", cx);
    let root = folder.path().join("lavoro/Il Mio Sito");
    wait_until(cx, |cx| is_opened(&workspace, &root, cx));
    assert_eq!(text(&workspace, cx), "app\n");
    assert_eq!(
        names(&folder.path().join("lavoro")),
        ["Il Mio Sito", "vecchio"]
    );
    workspace.read_with(cx, |workspace, _| {
        let selected = workspace.selected_configuration().unwrap();
        assert_eq!(selected.command, "npm run dev");
        let debug = selected.debug.as_ref().unwrap();
        assert_eq!(debug.program, "http://localhost:5173");
    });
}

#[gpui::test]
fn a_folder_is_saved_and_used_as_a_template(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let near = folder.path().join("negozio");
    fs::create_dir(&near).unwrap();
    fs::write(near.join("README.md"), "# negozio\n").unwrap();
    let (workspace, cx) = open(Some(&near), all_plugins(), &config, cx);
    let view = open_view(&workspace, "", cx);
    view.update_in(cx, |view, window, cx| {
        let last = view.generators.len() - 1;
        view.choose_generator(last, cx);
        let focus = view.focus_of(Item::Field(SOURCE), cx);
        window.focus(&focus, cx);
    });
    cx.simulate_keystrokes("enter");
    assert!(error(&view, cx).contains("Scegli la cartella"));
    cx.simulate_input(&near.display().to_string());
    cx.simulate_keystrokes("tab");
    cx.simulate_input("Base");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("negozio");
    cx.simulate_keystrokes("enter");
    // Compare nell'elenco, già scelto.
    let chosen = |cx: &VisualTestContext| view.read_with(cx, |view, _| view.current().id());
    wait_until(cx, |cx| chosen(cx) == "user-base");
    assert!(
        config
            .path()
            .join("templates/base/files/README.md")
            .is_file()
    );
    assert!(
        !near.join(".devme").exists(),
        "la cartella di partenza non cambia"
    );

    tab_to(&view, Item::Field(PLACE), cx);
    press("edit.select-all", cx);
    cx.simulate_input(&folder.path().join("nuovi/qui").display().to_string());
    tab_to(&view, Item::Field(NAME), cx);
    cx.simulate_input("Bar Sport");
    cx.simulate_keystrokes("enter");
    let root = folder.path().join("nuovi/qui/Bar Sport");
    wait_until(cx, |cx| is_opened(&workspace, &root, cx));
    assert_eq!(text(&workspace, cx), "# bar-sport\n");

    let view = open_view(&workspace, "", cx);
    view.update(cx, |view, cx| {
        let mine = view
            .generators
            .iter()
            .position(|one| one.id() == "user-base");
        view.choose_generator(mine.unwrap(), cx);
    });
    cx.run_until_parked();
    click("template-remove", cx);
    cx.simulate_prompt_answer("Elimina");
    cx.run_until_parked();
    assert!(names(&config.path().join("templates")).is_empty());
    assert!(view.read_with(cx, |view, _| view.current().id()) == "empty");
}

/// Con i servizi e i programmi veri: `cargo test -- --ignored real_projects`.
#[cfg(unix)]
mod real_projects {
    use std::{
        io::Read,
        path::PathBuf,
        process::Command,
        time::{Duration, Instant},
    };

    use super::*;
    use crate::{detect, java_tests, project::ProjectFile, run::RunConfiguration, sdk::Sdks};

    /// Crea con la finestra un progetto senza installare le dipendenze, poi lo restituisce con la
    /// configurazione scelta.
    fn create(
        generator: &str,
        name: &str,
        choices: &[(&'static str, &str)],
        prepare: impl FnOnce(&mut NewProject, &mut gpui::Context<NewProject>),
        cx: &mut TestAppContext,
    ) -> (tempfile::TempDir, PathBuf, RunConfiguration) {
        cx.executor().allow_parking();
        let (config, folder) = (temporary(), temporary());
        let near = folder.path().join("vecchio");
        fs::create_dir(&near).unwrap();
        let (workspace, cx) = open(Some(&near), all_plugins(), &config, cx);
        let view = open_view(&workspace, crate::initializr::SITE, cx);
        cx.simulate_input(name);
        view.update(cx, |view, cx| {
            let index = view.generators.iter().position(|one| one.id() == generator);
            view.choose_generator(index.unwrap(), cx);
            if view.current().installs() == Some(true) {
                view.toggle("install", cx);
            }
        });
        if generator == "spring" {
            patient(cx, |cx| is_ready(&view, cx));
        }
        view.update(cx, |view, cx| {
            for (id, value) in choices {
                let values = &view.choices[id].values;
                let index = values.iter().position(|(one, _)| one == value);
                view.select(id, index.unwrap(), cx);
            }
            prepare(view, cx);
        });
        cx.run_until_parked();
        click("project-create", cx);
        let root = folder.path().join(name);
        patient(cx, |cx| {
            assert_eq!(error(&view, cx), "");
            is_opened(&workspace, &root, cx)
        });
        assert_eq!(names(folder.path()).len(), 2, "restano cartelle di lavoro");
        assert!(root.join(".git").is_dir());
        let selected = workspace.read_with(cx, |workspace, cx| {
            assert!(workspace.editor().read(cx).document.path().is_some());
            workspace.selected_configuration().unwrap().clone()
        });
        (folder, root, selected)
    }

    fn patient(cx: &mut VisualTestContext, mut done: impl FnMut(&mut VisualTestContext) -> bool) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(300) {
            cx.run_until_parked();
            if done(cx) {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        panic!("attesa troppo lunga");
    }

    /// Il comando come lo eseguirebbe il pannello Esecuzione.
    fn command(root: &Path, line: &str) -> Command {
        let configuration = RunConfiguration {
            command: line.into(),
            ..RunConfiguration::default()
        };
        let tools = Sdks::system().environment(root, root, line).unwrap();
        let process = configuration.console(root, tools).process;
        let mut command = Command::new(process.program);
        command
            .args(process.arguments)
            .current_dir(root)
            .envs(process.environment);
        command
    }

    fn succeeds(root: &Path, line: &str) {
        let output = command(root, line).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{line}: {text}");
    }

    /// Avvia `line` e aspetta che la pagina risponda con `wanted`.
    fn answers(root: &Path, line: &str, port: u16, wanted: &str) {
        use std::os::unix::process::CommandExt;
        assert!(
            TcpStream::connect(("127.0.0.1", port)).is_err(),
            "la porta {port} è già in uso"
        );
        let mut child = command(root, line).process_group(0).spawn().unwrap();
        let start = Instant::now();
        let mut found = String::new();
        while start.elapsed() < Duration::from_secs(120) && !found.contains(wanted) {
            thread::sleep(Duration::from_millis(300));
            found.clear();
            // Alcuni server ascoltano solo su IPv6.
            let stream = TcpStream::connect(("localhost", port));
            if let Ok(mut stream) = stream {
                let limit = Some(Duration::from_secs(5));
                stream.set_read_timeout(limit).unwrap();
                let request = format!(
                    "GET / HTTP/1.1\r\nHost: localhost:{port}\r\nAccept: text/html\r\n\
                     Connection: close\r\n\r\n"
                );
                stream.write_all(request.as_bytes()).ok();
                stream.read_to_string(&mut found).ok();
            }
        }
        // SAFETY: il gruppo è quello appena creato, e il processo non è ancora stato atteso.
        unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
        child.wait().unwrap();
        assert!(found.contains(wanted), "{line}: {found}");
    }

    /// Una porta che ora non usa nessuno: quelle solite possono essere già occupate.
    fn free_port() -> u16 {
        let listener = TcpListener::bind("localhost:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    fn choose(
        ids: &'static [&str],
    ) -> impl FnOnce(&mut NewProject, &mut gpui::Context<NewProject>) {
        move |view, cx| ids.iter().for_each(|id| view.toggle_dependency(id, cx))
    }

    #[gpui::test]
    #[ignore = "usa start.spring.io, scarica Maven e le librerie; serve un JDK"]
    fn spring_with_maven(cx: &mut TestAppContext) {
        let choices = [("type", "maven-project"), ("language", "java")];
        let wanted = choose(&["web", "h2", "data-jpa"]);
        let (_folder, root, selected) = create("spring", "Il Mio Negozio", &choices, wanted, cx);
        assert_eq!(selected.command, "./mvnw spring-boot:run");
        assert_eq!(selected.debug.as_ref().unwrap().adapter, run::JAVA);
        succeeds(&root, "./mvnw -B package");
        // Senza pagine risponde con un errore, ma risponde.
        let port = free_port();
        let run = format!("SERVER_PORT={port} {}", selected.command);
        answers(&root, &run, port, "HTTP/1.1 404");
        let (source, _) = crate::debuggable::spring_main(&root).unwrap();
        java_tests::stops_at(&root, &selected, &source, "SpringApplication.run(");
    }

    #[gpui::test]
    #[ignore = "usa start.spring.io, scarica Gradle e le librerie; serve un JDK"]
    fn spring_with_gradle(cx: &mut TestAppContext) {
        let choices = [("type", "gradle-project"), ("language", "java")];
        let wanted = choose(&["web", "security"]);
        let (_folder, root, selected) = create("spring", "conti", &choices, wanted, cx);
        assert_eq!(selected.command, "./gradlew bootRun");
        succeeds(&root, "./gradlew --no-daemon build");
        let (source, _) = crate::debuggable::spring_main(&root).unwrap();
        java_tests::stops_at(&root, &selected, &source, "SpringApplication.run(");
    }

    #[gpui::test]
    #[ignore = "usa start.spring.io, scarica Gradle e le librerie; serve un JDK"]
    fn spring_with_kotlin(cx: &mut TestAppContext) {
        let choices = [
            ("type", "gradle-project-kotlin"),
            ("language", "kotlin"),
            ("packaging", "war"),
            ("configurationFileFormat", "yaml"),
        ];
        let (_folder, root, selected) = create(
            "spring",
            "kotlin",
            &choices,
            choose(&["web", "actuator"]),
            cx,
        );
        assert_eq!(selected.command, "./gradlew bootRun");
        assert_eq!(selected.debug, None);
        assert!(root.join("src/main/resources/application.yaml").is_file());
        succeeds(&root, "./gradlew --no-daemon build");
    }

    #[gpui::test]
    #[ignore = "usa start.spring.io, scarica Maven e le librerie; serve un JDK"]
    fn spring_with_groovy(cx: &mut TestAppContext) {
        let choices = [("type", "maven-project"), ("language", "groovy")];
        let (_folder, root, selected) = create(
            "spring",
            "groovy",
            &choices,
            choose(&["web", "actuator"]),
            cx,
        );
        assert_eq!(selected.command, "./mvnw spring-boot:run");
        succeeds(&root, "./mvnw -B package");
    }

    #[gpui::test]
    #[ignore = "usa start.spring.io"]
    fn spring_explains_what_it_refuses(cx: &mut TestAppContext) {
        let _ = cx;
        let folder = temporary();
        let control = crate::creation::Control::detached();
        let refused = [("dependencies", "inventata".to_owned())];
        let result = crate::initializr::project(
            &control,
            crate::initializr::SITE,
            &refused,
            &folder.path().join("a"),
        );
        let error = result.unwrap_err();
        assert!(error.contains("inventata"), "{error}");
    }

    fn installed(root: &Path) {
        let modules = ProjectFile::load(root).unwrap().modules;
        succeeds(root, &detect::install(root, &modules).unwrap().command);
    }

    #[gpui::test]
    #[ignore = "scarica Angular CLI e le librerie; serve Node"]
    fn angular(cx: &mut TestAppContext) {
        let (_folder, root, selected) = create(
            "angular-cli",
            "Il Mio Sito",
            &[("style", "scss")],
            |_, _| {},
            cx,
        );
        assert_eq!(selected.command, "npm run start");
        assert_eq!(selected.debug.as_ref().unwrap().adapter, run::BROWSER);
        assert!(root.join("src/app/app.scss").is_file());
        assert!(root.join("src/app/app.routes.ts").is_file());
        installed(&root);
        succeeds(&root, "npm run build");
        answers(&root, &selected.command, 4200, "<app-root>");
    }

    #[gpui::test]
    #[ignore = "scarica Angular CLI e le librerie; serve Node"]
    fn angular_with_the_server(cx: &mut TestAppContext) {
        let prepare = |view: &mut NewProject, cx: &mut gpui::Context<NewProject>| {
            for id in ["ssr", "routing", "tests"] {
                view.toggle(id, cx);
            }
        };
        let choices = [("style", "tailwind")];
        let (_folder, root, _) = create("angular-cli", "sito", &choices, prepare, cx);
        assert!(root.join("src/server.ts").is_file());
        assert!(!root.join("src/app/app.routes.ts").exists());
        assert!(!root.join("src/app/app.spec.ts").exists());
        installed(&root);
        succeeds(&root, "npm run build");
    }

    fn vite(framework: &str, main: &str, cx: &mut TestAppContext) {
        for script in ["ts", "js"] {
            let choices = [("framework", framework), ("script", script)];
            let mut context = cx.new_app();
            let (_folder, root, selected) =
                create("vite", "Il Mio Sito", &choices, |_, _| {}, &mut context);
            assert_eq!(selected.command, "npm run dev");
            let debug = selected.debug.as_ref().unwrap();
            assert_eq!(debug.program, "http://localhost:5173");
            let main = main.replace("EXT", script);
            assert!(root.join(&main).is_file(), "{main}");
            installed(&root);
            succeeds(&root, "npm run build");
            if script == "ts" {
                answers(&root, &selected.command, 5173, "/src/main.ts");
            }
        }
    }

    #[gpui::test]
    #[ignore = "scarica Vite e le librerie; serve Node"]
    fn vite_projects(cx: &mut TestAppContext) {
        for (framework, main) in [
            ("react", "src/App.EXTx"),
            ("vue", "src/App.vue"),
            ("svelte", "src/App.svelte"),
            ("vanilla", "src/main.EXT"),
        ] {
            vite(framework, main, cx);
        }
    }

    #[gpui::test]
    #[ignore = "scarica FastAPI; serve Python 3"]
    fn fastapi(cx: &mut TestAppContext) {
        let (_folder, root, selected) = create("python-fastapi", "servizio", &[], |_, _| {}, cx);
        assert_eq!(selected.debug.as_ref().unwrap().adapter, run::PYTHON);
        installed(&root);
        // Ora il comando usa l'ambiente appena creato.
        let modules = ProjectFile::load(&root).unwrap().modules;
        let run = detect::commands(&root, &modules).remove(0).command;
        assert_eq!(run, ".venv/bin/python main.py");
        let (port, main) = (free_port(), root.join("main.py"));
        let source = fs::read_to_string(&main).unwrap();
        fs::write(&main, source.replace("8000", &port.to_string())).unwrap();
        answers(&root, &run, port, "Ciao!");
    }

    #[gpui::test]
    #[ignore = "scarica TypeScript; serve Node 22.18"]
    fn typescript_and_included_angular(cx: &mut TestAppContext) {
        let mut context = cx.new_app();
        let (_folder, root, selected) = create("typescript", "prova", &[], |_, _| {}, &mut context);
        installed(&root);
        succeeds(&root, "npx tsc --noEmit");
        succeeds(&root, &selected.command);
        let mut context = cx.new_app();
        let (_folder, root, _) = create("angular", "prova", &[], |_, _| {}, &mut context);
        installed(&root);
        succeeds(&root, "npm run build");
    }
}
