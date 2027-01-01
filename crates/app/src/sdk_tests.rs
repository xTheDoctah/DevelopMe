//! Le versioni di Java, Node e npm, con un servizio finto e, dove serve la rete, con quelli veri.

use std::{
    env, fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gpui::{Entity, Focusable, TestAppContext, VisualTestContext, px, size};
use serde_json::json;
use sha2::{Digest, Sha256, Sha512};

use crate::{
    archive::tests::{gzip, tar},
    creation::Control,
    new_project::{Item, JDK, NAME, NODE},
    new_project_tests::{Answer, Site, error, is_opened, names, open_view, start_from, tab_to},
    project::ProjectFile,
    sdk::{self, Installed, Kind, Sdks, Used},
    sdk_catalog::{self, Release, Sites, Vendor, node_file, node_label},
    sdk_dialog::SdkDialog,
    sdk_page::{Action, SdkPage},
    sdk_store::{self, Checksum, Removal, removal},
    tests::{all_plugins, click, open, press, temporary, wait_until},
    workspace::Workspace,
};

fn hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Un JDK che ha solo i nomi dei file.
fn jdk(version: &str, company: &str) -> Vec<u8> {
    let suffix = env::consts::EXE_SUFFIX;
    let release = format!("IMPLEMENTOR=\"{company}\"\nJAVA_VERSION=\"{version}\"\n");
    gzip(&tar(&[
        ("jdk/release", b'0', 0o644, &release),
        (&format!("jdk/bin/java{suffix}"), b'0', 0o755, ""),
        (&format!("jdk/bin/javac{suffix}"), b'0', 0o755, ""),
    ]))
}

/// Un Node che dice solo dove si trova.
fn node(version: &str) -> Vec<u8> {
    let program = match cfg!(windows) {
        true => format!("node-v{version}/node.exe"),
        false => format!("node-v{version}/bin/node"),
    };
    let script = "#!/bin/sh\necho versione $0 \"$@\"\n";
    let folder = if cfg!(windows) { "" } else { "lib/" };
    let package = format!("node-v{version}/{folder}node_modules/npm/package.json");
    gzip(&tar(&[
        (&program, b'0', 0o755, script),
        (
            &package,
            b'0',
            0o644,
            r#"{"name": "npm", "version": "10.0.1"}"#,
        ),
    ]))
}

fn npm(version: &str) -> Vec<u8> {
    let package = json!({"name": "npm", "version": version}).to_string();
    gzip(&tar(&[
        ("package/package.json", b'0', 0o644, &package),
        ("package/bin/npm-cli.js", b'0', 0o644, "npm"),
        ("package/bin/npx-cli.js", b'0', 0o644, "npx"),
    ]))
}

/// La risposta a una richiesta, come le darebbero i servizi veri.
fn answer(address: &str, request: &str) -> Answer {
    let path = request.split_whitespace().nth(1).unwrap();
    let path = path.split('?').next().unwrap();
    let system = match env::consts::OS {
        "linux" if cfg!(target_env = "musl") => "alpine",
        other => other,
    };
    let processor = match env::consts::ARCH {
        "x86_64" => "x64",
        other => other,
    };
    let temurin = jdk("21.0.9", "Eclipse Adoptium");
    let corretto = jdk("21.0.9", "Amazon.com Inc.");
    let zulu = jdk("25.0.5", "Azul Systems, Inc.");
    let musl = if cfg!(target_env = "musl") {
        "_musl"
    } else {
        ""
    };
    let json = |value: serde_json::Value| value.to_string().into_bytes();
    let node_archive = |version: &str| format!("/dist/v{version}/node-v{version}-{}", node_file());
    let body = match path {
        "/v3/info/available_releases" => json(json!({
            "available_releases": [8, 18, 21, 26, 27], "most_recent_feature_release": 26
        })),
        "/v3/assets/latest/21/hotspot" => json(json!([{
            "version": {"openjdk_version": "21.0.9+1-LTS"},
            "binary": {"package": {"link": format!("{address}/temurin"), "checksum": hex(&temurin)}}
        }])),
        "/temurin" => temurin,
        "/corretto-downloads/latest_links/indexmap_with_checksum.json" => {
            let kind = if cfg!(windows) { "zip" } else { "tar.gz" };
            let file = json!({
                "resource": "/downloads/resources/21.0.9.1.1/corretto",
                "checksum_sha256": hex(&corretto)
            });
            let versions = json!({"21": {kind: file}, "25": {"rpm": {}}});
            json(json!({system: {processor: {"jdk": versions}}}))
        }
        "/downloads/resources/21.0.9.1.1/corretto" => corretto,
        "/metadata/v1/zulu/packages/" => json(json!([
            {"package_uuid": "vecchio", "name": format!("zulu{musl}"), "java_version": [25, 0, 3]},
            {"package_uuid": "nuovo", "name": format!("zulu{musl}"), "java_version": [25, 0, 5, 1]},
            {"package_uuid": "x", "name": "zulu_musl_no", "java_version": [6]}
        ])),
        "/metadata/v1/zulu/packages/nuovo" => json(json!({
            "download_url": format!("{address}/zulu"), "sha256_hash": hex(&zulu)
        })),
        "/zulu" => zulu,
        "/dist/index.json" => {
            let release = |version: &str, lts: serde_json::Value| json!({"version": format!("v{version}"), "lts": lts, "files": [node_label()]});
            json(json!([
                release("27.0.0-alpha.1", json!(false)),
                {"version": "v26.2.0", "lts": false, "files": ["aix-ppc64"]},
                release("26.1.0", json!(false)),
                release("24.2.0", json!("Krypton")),
                release("24.1.0", json!(false)),
                release("18.1.0", json!(false)),
            ]))
        }
        "/-/package/npm/dist-tags" => json(json!({
            "latest": "12.2.3", "next-10": "10.9.11", "latest-6": "6.14.18", "next-12": "12.3.0-pre"
        })),
        "/npm/10.9.11" => json(json!({
            "version": "10.9.11",
            "dist": {
                "tarball": format!("{address}/npm.tgz"),
                "integrity": format!("sha512-{}", sdk_store::base64(&Sha512::digest(npm("10.9.11"))))
            }
        })),
        "/npm.tgz" => npm("10.9.11"),
        _ => {
            let version = path.split('/').nth(2)?.strip_prefix('v')?;
            let archive = node(version);
            match path {
                _ if path == node_archive(version) => archive,
                _ if path.ends_with("/SHASUMS256.txt") => {
                    let name = node_archive(version);
                    let name = name.rsplit('/').next().unwrap();
                    format!("{}  altro\n{}  {name}\n", "0".repeat(64), hex(&archive)).into_bytes()
                }
                _ => return Some((404, Vec::new())),
            }
        }
    };
    Some((200, body))
}

pub fn service() -> Site {
    Site::with_host(answer)
}

/// Tutto in cartelle temporanee: quelle di chi esegue i test non si leggono e non si toccano.
pub fn sdks(folder: &Path, site: &Site) -> Sdks {
    Sdks {
        nvm: folder.join("nvm"),
        jdks: vec![folder.join("jdks")],
        js_debug: folder.join("js-debug"),
        own: folder.join("fucina"),
        sites: Sites::local(&site.address),
        system_node: Default::default(),
    }
}

fn dialog(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Option<Entity<SdkDialog>> {
    workspace.read_with(cx, |workspace, _| {
        workspace.downloading.as_ref().map(|open| open.view.clone())
    })
}

/// Aspetta l'elenco della finestra del download.
pub fn ready(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    wait_until(cx, |cx| {
        let dialog = dialog(workspace, cx);
        dialog.is_some_and(|dialog| dialog.read_with(cx, |dialog, _| dialog.is_ready()))
    });
}

fn problem(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> String {
    let dialog = dialog(workspace, cx).unwrap();
    dialog.read_with(cx, |dialog, _| dialog.problem().unwrap_or("").to_owned())
}

fn download(sdks: &Sdks, kind: Kind, vendor: Vendor, major: u64, place: &Path) -> Installed {
    let control = Control::detached();
    let catalog = sdk_catalog::catalog(&control, &sdks.sites, kind).unwrap();
    assert_eq!(catalog.problems, [""; 0]);
    let mut offers = catalog.offers.iter();
    let offer = offers.find(|offer| offer.vendor == vendor && offer.major == major);
    let release = sdk_catalog::release(&control, &sdks.sites, offer.unwrap()).unwrap();
    sdk_store::install(&control, sdks, kind, vendor, &release, place).unwrap()
}

#[test]
fn every_source_is_downloaded_and_checked() {
    let folder = temporary();
    let site = service();
    let sdks = sdks(folder.path(), &site);
    let control = Control::detached();
    let catalog = sdk_catalog::catalog(&control, &sdks.sites, Kind::Java).unwrap();
    let offers: Vec<_> = (catalog.offers.iter())
        .map(|offer| (offer.major, offer.vendor, offer.version.as_str()))
        .collect();
    assert_eq!(
        offers,
        [
            (26, Vendor::Temurin, ""),
            (25, Vendor::Zulu, "25.0.5.1"),
            (21, Vendor::Temurin, ""),
            (21, Vendor::Corretto, "21.0.9.1.1"),
            (8, Vendor::Temurin, ""),
        ],
        "solo LTS e la più recente, e niente senza impronta"
    );
    let place = sdks.place(Kind::Java);
    for (vendor, major) in [
        (Vendor::Temurin, 21),
        (Vendor::Corretto, 21),
        (Vendor::Zulu, 25),
    ] {
        let sdk = download(&sdks, Kind::Java, vendor, major, &place);
        assert_eq!(sdk.source, vendor.title());
        assert!(sdks.installed(Kind::Java).contains(&sdk));
        assert_eq!(
            removal(&sdks, Kind::Java, &sdk),
            Some(Removal::Delete(sdk.home.clone()))
        );
    }
    assert_eq!(
        names(&place),
        ["corretto-21.0.9.1.1", "temurin-21.0.9", "zulu-25.0.5.1"]
    );
    // Una posizione diversa si ricorda.
    let other = folder.path().join("altrove/qui");
    let far = download(&sdks, Kind::Node, Vendor::Node, 24, &other);
    assert_eq!(far.home, other.join("v24.2.0"));
    download(&sdks, Kind::Node, Vendor::Node, 26, &sdks.place(Kind::Node));
    let nodes = sdks.installed(Kind::Node);
    let versions: Vec<_> = nodes.iter().map(|node| node.version.as_str()).collect();
    assert_eq!(versions, ["26.1.0", "24.2.0"]);
    assert_eq!(sdks.bundled_npm(Some(&far)).as_deref(), Some("10.0.1"));

    let requests = site.requests().concat();
    for private in [
        dirs::home_dir().unwrap().display().to_string(),
        folder.path().display().to_string(),
    ] {
        assert!(!requests.contains(&private), "{requests}");
    }
}

#[test]
fn another_npm_comes_before_the_one_in_node() {
    let folder = temporary();
    let site = service();
    let sdks = sdks(folder.path(), &site);
    let root = folder.path().join("progetto");
    fs::create_dir(&root).unwrap();
    download(&sdks, Kind::Node, Vendor::Node, 24, &sdks.place(Kind::Node));
    let npm = download(&sdks, Kind::Npm, Vendor::Npm, 10, &sdks.place(Kind::Npm));
    fs::write(root.join(".devme"), r#"{"node": "24", "npm": "10.9.11"}"#).unwrap();
    let variables = sdks.environment(&root, &root, "npm test").unwrap();
    let path = &variables.iter().find(|(name, _)| name == "PATH").unwrap().1;
    let first: Vec<_> = env::split_paths(path).take(2).collect();
    assert_eq!(first[0], npm.programs(Kind::Npm));
    assert!(first[1].starts_with(sdks.own.join("node/v24.2.0")));
    #[cfg(unix)]
    {
        let mut command = std::process::Command::new(first[0].join("npx"));
        let output = command.arg("ciao").env("PATH", path).output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains("npx-cli.js ciao"), "{text}");
    }
    // Una che manca ferma solo npm, senza sostituirla.
    fs::write(root.join(".devme"), r#"{"node": "24", "npm": "10.1.0"}"#).unwrap();
    let missing = sdks.environment(&root, &root, "npm test").unwrap_err();
    assert_eq!(
        (missing.kind, missing.version.as_str()),
        (Kind::Npm, "10.1.0")
    );
    assert!(sdks.environment(&root, &root, "node a.js").is_ok());
}

#[test]
fn nothing_remains_of_a_bad_download() {
    let folder = temporary();
    let suffix = env::consts::EXE_SUFFIX;
    let compiler = format!("jdk/bin/javac{suffix}");
    let bad = |extra: (&str, u8, usize, &str)| {
        gzip(&tar(&[
            ("jdk/release", b'0', 0o644, "JAVA_VERSION=\"21.0.9\"\n"),
            (&compiler, b'0', 0o755, ""),
            extra,
        ]))
    };
    let mut cases = vec![
        (bad(("../fuori", b'0', 0o644, "x")), "non ammesso"),
        (bad(("/tmp/fuori", b'0', 0o644, "x")), "non ammesso"),
        (bad(("altra/a", b'0', 0o644, "x")), "una sola cartella"),
        (
            gzip(&tar(&[("jdk/a", b'0', 0o644, "x")])),
            "non contiene JDK",
        ),
        (b"<html>".to_vec(), ""),
    ];
    // Su Windows creare un collegamento richiede un permesso, e l'estrazione si ferma prima.
    if cfg!(unix) {
        cases.push((
            bad(("jdk/fuori", b'2', 0o777, "../../..")),
            "esce dalla cartella",
        ));
        cases.push((
            bad(("jdk/passwd", b'2', 0o777, "/etc/passwd")),
            "esce dalla cartella",
        ));
    }
    for (archive, expected) in cases {
        let checksum = hex(&archive);
        let site = Site::new(move |_| Some((200, archive.clone())));
        let sdks = sdks(folder.path(), &site);
        let install = |checksum: String| {
            let release = Release {
                version: "21.0.9".into(),
                link: format!("{}/jdk", site.address),
                checksum: Checksum::Sha256(checksum),
            };
            let place = sdks.place(Kind::Java);
            let control = Control::detached();
            sdk_store::install(
                &control,
                &sdks,
                Kind::Java,
                Vendor::Temurin,
                &release,
                &place,
            )
        };
        let error = install(checksum).unwrap_err();
        assert!(error.contains(expected), "{error}");
        let error = install("0".repeat(64)).unwrap_err();
        assert!(error.contains("danneggiato"), "{error}");
        assert_eq!(names(folder.path()), [""; 0]);
    }
}

#[test]
fn a_source_that_fails_does_not_hide_the_others() {
    let folder = temporary();
    let site = Site::with_host(|address, request| match request.contains("/zulu/") {
        true => Some((503, Vec::new())),
        false => answer(address, request),
    });
    let sdks = sdks(folder.path(), &site);
    let catalog = sdk_catalog::catalog(&Control::detached(), &sdks.sites, Kind::Java).unwrap();
    assert_eq!(catalog.offers.len(), 4);
    assert!(catalog.problems[0].starts_with("Azul Zulu: "));
    let java = |version| {
        let offer = catalog.suggested(Kind::Java, version).unwrap();
        (offer.major, offer.vendor)
    };
    assert_eq!(java(None), (21, Vendor::Temurin), "l'ultima LTS");
    assert_eq!(java(Some("corretto-8")), (8, Vendor::Temurin));
}

#[test]
fn only_what_fucina_downloaded_is_deleted() {
    let folder = temporary();
    let site = service();
    let sdks = sdks(folder.path(), &site);
    let mine = download(&sdks, Kind::Node, Vendor::Node, 24, &sdks.place(Kind::Node));
    let program = |home: &Path| match cfg!(windows) {
        true => home.join("node.exe"),
        false => home.join("bin/node"),
    };
    let copy = |home: &Path| {
        fs::create_dir_all(program(home).parent().unwrap()).unwrap();
        fs::copy(program(&mine.home), program(home)).unwrap();
    };
    // Una di nvm, una aggiunta dal disco, e una copia fatta dall'utente con tutto il segno.
    let nvm = match cfg!(windows) {
        true => sdks.nvm.join("v20.1.0"),
        false => sdks.nvm.join("versions/node/v20.1.0"),
    };
    let added = folder.path().join("mio-node");
    let copied = folder.path().join("copia");
    for home in [&nvm, &added, &copied] {
        copy(home);
    }
    fs::copy(mine.home.join(".fucina-sdk"), copied.join(".fucina-sdk")).unwrap();
    for (home, version) in [(&added, "22.0.0"), (&copied, "23.0.0")] {
        let sdk = Installed {
            version: version.into(),
            source: "aggiunta".into(),
            home: home.clone(),
        };
        sdks.add(Kind::Node, &sdk).unwrap();
    }
    let default = sdks.choice(Kind::Node, &mine);
    sdks.change(|registry| registry.set_default(Kind::Node, Some(default)))
        .unwrap();

    let found = sdks.installed(Kind::Node);
    assert_eq!(found.len(), 4);
    for sdk in &found {
        let expected = match sdk.version.as_str() {
            "24.2.0" => Some(Removal::Delete(mine.home.clone())),
            "20.1.0" => None,
            _ => Some(Removal::Forget),
        };
        assert_eq!(removal(&sdks, Kind::Node, sdk), expected);
        assert_eq!(
            sdk_store::remove(&sdks, Kind::Node, sdk).is_ok(),
            expected.is_some()
        );
    }
    assert!(!mine.home.exists());
    assert!(
        [&nvm, &added, &copied]
            .iter()
            .all(|home| program(home).is_file())
    );
    assert_eq!(sdks.installed(Kind::Node).len(), 1);
    assert_eq!(sdks.registry(), sdk::Registry::default());
}

/// Apre Nuovo progetto con le versioni in cartelle temporanee.
fn project_view(
    workspace: &Entity<Workspace>,
    folder: &Path,
    site: &Site,
    cx: &mut VisualTestContext,
) -> Entity<crate::new_project::NewProject> {
    workspace.update(cx, |workspace, _| workspace.sdks = sdks(folder, site));
    open_view(workspace, "", cx)
}

#[gpui::test]
fn a_jdk_is_downloaded_from_a_new_project(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let near = folder.path().join("lavoro/vecchio");
    fs::create_dir_all(&near).unwrap();
    let site = service();
    let (workspace, cx) = open(Some(&near), all_plugins(), &config, cx);
    let view = project_view(&workspace, folder.path(), &site, cx);
    cx.simulate_input("conti");

    // Solo tastiera: la penultima voce è «Scarica JDK…».
    tab_to(&view, Item::Menu(JDK), cx);
    let is_open =
        |cx: &VisualTestContext| view.read_with(cx, |view, cx| view.menus[JDK].read(cx).is_open());
    cx.simulate_keystrokes("space escape");
    cx.run_until_parked();
    assert!(!is_open(cx));
    assert!(workspace.read_with(cx, |workspace, _| workspace.new_project.is_some()));
    cx.simulate_keystrokes("space end up");
    assert!(is_open(cx));
    assert!(site.requests().is_empty(), "la rete non si usa da sola");
    cx.simulate_keystrokes("enter");
    ready(&workspace, cx);
    let open = dialog(&workspace, cx).unwrap();
    let chosen = |cx: &VisualTestContext| {
        open.read_with(cx, |open, cx| {
            let (version, vendor) = (open.versions.read(cx), open.vendors.read(cx));
            (version.value().to_owned(), vendor.value().to_owned())
        })
    };
    assert_eq!(chosen(cx), ("25".into(), "zulu".into()));
    cx.simulate_keystrokes("down tab down");
    assert_eq!(chosen(cx), ("21".into(), "corretto".into()));
    cx.simulate_keystrokes("tab enter");
    wait_until(cx, |cx| dialog(&workspace, cx).is_none());
    let value =
        |id: &str, cx: &VisualTestContext| view.read_with(cx, |view, _| view.value(id).to_owned());
    assert_eq!(value(JDK, cx), "21.0.9");
    // Il cursore torna da dove si era partiti, e il progetto si crea con quello.
    let focused = view.update_in(cx, |view, window, cx| {
        view.focus_of(Item::Menu(JDK), cx).is_focused(window)
    });
    assert!(focused);
    cx.simulate_keystrokes("enter");
    let root = folder.path().join("lavoro/conti");
    wait_until(cx, |cx| is_opened(&workspace, &root, cx));
    let file = ProjectFile::load(&root).unwrap();
    assert_eq!((file.java.as_deref(), file.node), (Some("21.0.9"), None));
    let home = folder.path().join("jdks").join("corretto-21.0.9.1.1");
    let variables = workspace.read_with(cx, |workspace, _| {
        workspace.sdks.environment(&root, &root, "java").unwrap()
    });
    assert!(variables.contains(&("JAVA_HOME".into(), home.display().to_string())));
}

#[gpui::test]
fn spring_uses_the_same_menu(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let site = Site::with_host(|address, request| match request.starts_with("GET / ") {
        true => Some((200, crate::initializr::tests::SAVED.into())),
        false => answer(address, request),
    });
    let (workspace, cx) = open(Some(folder.path()), all_plugins(), &config, cx);
    let view = project_view(&workspace, folder.path(), &site, cx);
    view.update(cx, |view, _| view.tools.site = site.address.clone());
    cx.simulate_input("negozio");
    start_from(&view, "spring", cx);
    let java = crate::initializr::JAVA;
    let value = |cx: &VisualTestContext| view.read_with(cx, |view, _| view.value(java).to_owned());
    wait_until(cx, |cx| !value(cx).is_empty());
    view.update(cx, |view, cx| view.pick(java, "21", cx));
    tab_to(&view, Item::Menu(java), cx);

    // In una finestra piccola l'elenco e la finestra del download restano tutti dentro.
    let window = size(px(520.), px(400.));
    cx.simulate_resize(window);
    cx.simulate_keystrokes("space end");
    cx.run_until_parked();
    let inside = |selector: &'static str, cx: &mut VisualTestContext| {
        let found = cx.debug_bounds(selector).unwrap();
        assert!(
            found.top() > px(0.) && found.bottom() < window.height,
            "{selector} {found:?}"
        );
        assert!(
            found.left() > px(0.) && found.right() < window.width,
            "{selector} {found:?}"
        );
    };
    inside("choice-java-add", cx);
    cx.simulate_keystrokes("up enter");
    ready(&workspace, cx);
    cx.run_until_parked();
    let version = dialog(&workspace, cx).unwrap();
    let version = version.read_with(cx, |open, cx| open.versions.read(cx).value().to_owned());
    assert_eq!(version, "21", "quella scelta per il progetto");
    for control in ["sdk-version", "sdk-vendor", "sdk-place"] {
        inside(control, cx);
        inside("sdk-download", cx);
        inside("sdk-cancel", cx);
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
    }
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| dialog(&workspace, cx).is_none());
    assert_eq!(value(cx), "21");
    let detail = view.read_with(cx, |view, cx| {
        let menu = view.menus[java].read(cx);
        let row = menu.rows.iter().find(|row| row.value == "21").unwrap();
        row.detail.to_string()
    });
    assert!(
        detail.starts_with("21.0.9 · Eclipse Temurin · "),
        "{detail}"
    );
}

#[gpui::test]
fn a_version_is_added_from_the_disk(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let site = service();
    let (workspace, cx) = open(Some(folder.path()), all_plugins(), &config, cx);
    let view = project_view(&workspace, folder.path(), &site, cx);
    let home = folder.path().join("miei/jdk");
    fs::create_dir_all(home.join("bin")).unwrap();
    let answer = |cx: &mut VisualTestContext| {
        click("choice-jdk", cx);
        cx.run_until_parked();
        click("choice-jdk-add", cx);
        cx.run_until_parked();
        let home = home.clone();
        cx.simulate_path_prompt_response(move |_| Some(vec![home]));
    };
    answer(cx);
    wait_until(cx, |cx| error(&view, cx).contains("non contiene un JDK"));

    let compiler = format!("bin/javac{}", env::consts::EXE_SUFFIX);
    fs::write(home.join(compiler), "").unwrap();
    fs::write(home.join("release"), "JAVA_VERSION=\"23.0.1\"\n").unwrap();
    answer(cx);
    wait_until(cx, |cx| {
        view.read_with(cx, |view, _| view.value(JDK) == "23.0.1")
    });
    assert_eq!(names(&home).len(), 2, "la cartella dell'utente non cambia");
    assert!(site.requests().is_empty());
}

#[gpui::test]
fn a_download_can_fail_and_be_cancelled(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    // Prima niente elenco, poi un'impronta sbagliata, poi un archivio che non arriva mai.
    let working = Arc::new(AtomicBool::new(false));
    let silent = Arc::new(AtomicBool::new(false));
    let site = {
        let (working, silent) = (working.clone(), silent.clone());
        Site::with_host(move |address, request| {
            let is_archive = request.contains(&node_file());
            if !working.load(Ordering::Relaxed) {
                return Some((503, Vec::new()));
            }
            match (is_archive, silent.load(Ordering::Relaxed)) {
                (true, true) => None,
                (true, false) => Some((200, b"altro".to_vec())),
                _ => answer(address, request),
            }
        })
    };
    let (workspace, cx) = open(Some(folder.path()), all_plugins(), &config, cx);
    let view = project_view(&workspace, folder.path(), &site, cx);
    cx.simulate_input("sito");
    start_from(&view, "react", cx);
    tab_to(&view, Item::Menu(NODE), cx);
    cx.simulate_keystrokes("space end up enter");
    wait_until(cx, |cx| {
        dialog(&workspace, cx).is_some() && problem(&workspace, cx).contains("Elenco non")
    });
    assert!(problem(&workspace, cx).contains("Controlla la rete"));
    click("sdk-download", cx);
    working.store(true, Ordering::Relaxed);
    cx.run_until_parked();
    click("sdk-retry", cx);
    ready(&workspace, cx);
    cx.run_until_parked();

    click("sdk-download", cx);
    wait_until(cx, |cx| problem(&workspace, cx).contains("danneggiato"));
    silent.store(true, Ordering::Relaxed);
    click("sdk-download", cx);
    let own = folder.path().join("fucina");
    wait_until(cx, |_| own.join("node").exists());
    wait_until(cx, |_| {
        site.requests().last().unwrap().contains(&node_file())
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("sdk-progress").is_some());
    // Un altro comando non lo ferma; Esc sì, e la finestra resta.
    press("view.palette", cx);
    cx.simulate_keystrokes("escape");
    let open = dialog(&workspace, cx).unwrap();
    assert!(open.read_with(cx, |open, _| open.is_running()));
    open.update_in(cx, |open, window, cx| {
        let focus = open.focus_handle(cx);
        window.focus(&focus, cx);
    });
    cx.simulate_keystrokes("escape");
    assert!(problem(&workspace, cx).contains("annullato"));
    wait_until(cx, |_| !own.exists());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(dialog(&workspace, cx).is_none());
}

#[gpui::test]
fn the_chosen_node_creates_the_project(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let near = folder.path().join("lavoro/vecchio");
    fs::create_dir_all(&near).unwrap();
    let site = service();
    let (workspace, cx) = open(Some(&near), all_plugins(), &config, cx);
    let view = project_view(&workspace, folder.path(), &site, cx);
    let sdks = sdks(folder.path(), &site);
    download(&sdks, Kind::Node, Vendor::Node, 24, &sdks.place(Kind::Node));
    cx.simulate_input("sito");
    start_from(&view, "javascript", cx);
    view.update(cx, |view, cx| {
        view.list_sdks(cx);
        view.pick(NODE, "24.2.0", cx);
    });
    cx.run_until_parked();
    tab_to(&view, Item::Field(NAME), cx);
    cx.simulate_keystrokes("enter");
    let root = folder.path().join("lavoro/sito");
    wait_until(cx, |cx| is_opened(&workspace, &root, cx));
    let file = ProjectFile::load(&root).unwrap();
    assert_eq!((file.node.as_deref(), &file.java), (Some("24.2.0"), &None));
    assert!(matches!(
        sdks.used(Kind::Node, &file, &root, &root),
        Ok(Used::Version(sdk)) if sdk.home == folder.path().join("fucina/node/v24.2.0")
    ));
}

fn page(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<SdkPage> {
    workspace.read_with(cx, |workspace, cx| {
        let (settings, _) = workspace.settings.as_ref().unwrap();
        settings.read(cx).sdks.clone().unwrap()
    })
}

#[gpui::test]
fn versions_are_managed_in_the_settings(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let root = folder.path().join("progetto");
    fs::create_dir(&root).unwrap();
    let site = service();
    let sdks = sdks(folder.path(), &site);
    let (workspace, cx) = open(Some(&root), all_plugins(), &config, cx);
    workspace.update(cx, |workspace, _| workspace.sdks = sdks.clone());
    cx.dispatch_action(crate::commands::OpenSdks);
    cx.run_until_parked();
    let page = page(&workspace, cx);
    let state = |cx: &VisualTestContext| {
        page.read_with(cx, |page, _| {
            let found = page.entries.iter().filter(|entry| entry.sdk.is_some());
            let row = |entry: &crate::sdk_page::Entry| {
                (entry.title.clone(), entry.is_default, entry.in_project)
            };
            found.map(row).collect::<Vec<_>>()
        })
    };
    wait_until(cx, |cx| {
        page.read_with(cx, |page, _| page.entries.len() == 3)
    });

    // Tutto con la tastiera: dall'elenco al terzo pulsante, «Scarica Node…».
    cx.simulate_keystrokes("tab tab tab enter");
    ready(&workspace, cx);
    cx.simulate_keystrokes("enter");
    let version = "24.2.0".to_owned();
    wait_until(cx, |cx| state(cx) == [(version.clone(), false, false)]);
    let on_node = |cx: &VisualTestContext| {
        page.read_with(cx, |page, _| page.entries[page.selected].title == "24.2.0")
    };
    assert!(on_node(cx), "quella nuova è già scelta");
    click("sdk-action-Default", cx);
    wait_until(cx, |cx| state(cx) == [(version.clone(), true, true)]);
    assert!(!root.join(".devme").exists(), "il progetto non cambia");
    click("sdk-action-Project", cx);
    wait_until(cx, |_| root.join(".devme").is_file());
    let file = ProjectFile::load(&root).unwrap();
    assert_eq!(file.node.as_deref(), Some("24.2.0"));
    cx.run_until_parked();

    for window in [size(px(1200.), px(900.)), size(px(520.), px(400.))] {
        cx.simulate_resize(window);
        cx.run_until_parked();
        for selector in ["sdk-action-Remove", "sdk-action-Download(Npm)", "sdk-2"] {
            let found = cx.debug_bounds(selector).unwrap();
            assert!(found.bottom() < window.height, "{selector} {found:?}");
            assert!(found.right() < window.width, "{selector} {found:?}");
        }
    }

    let home = folder.path().join("fucina").join("node").join("v24.2.0");
    for (answer, exists) in [("Annulla", true), ("Elimina", false)] {
        click("sdk-action-Remove", cx);
        let (_, detail) = cx.pending_prompt().unwrap();
        assert!(detail.contains(&home.display().to_string()), "{detail}");
        cx.simulate_prompt_answer(answer);
        wait_until(cx, |cx| state(cx).is_empty() != exists);
        assert_eq!(home.exists(), exists);
    }
    // Quella del sistema non si toglie.
    page.read_with(cx, |page, _| assert!(!page.can(Action::Remove)));
    assert_eq!(sdks.registry(), sdk::Registry::default());
}

/// Con i servizi veri, sempre in cartelle temporanee: `cargo test -- --ignored real_sdks`.
#[cfg(unix)]
mod real_sdks {
    use std::process::Command;

    use super::*;

    fn real(folder: &Path) -> Sdks {
        Sdks {
            nvm: folder.join("nvm"),
            jdks: vec![folder.join("jdks")],
            js_debug: folder.join("js-debug"),
            own: folder.join("fucina"),
            sites: Sites::default(),
            system_node: Default::default(),
        }
    }

    fn run(root: &Path, sdks: &Sdks, line: &str) -> String {
        let variables = sdks.environment(root, root, line).unwrap();
        let mut command = Command::new("sh");
        command.args(["-c", line]).current_dir(root).envs(variables);
        let output = command.output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{line}: {text}");
        text
    }

    #[test]
    #[ignore = "scarica tre JDK, circa 600 MB"]
    fn every_distributor_gives_a_working_jdk() {
        let folder = temporary();
        let sdks = real(folder.path());
        let root = folder.path().join("progetto");
        fs::create_dir(&root).unwrap();
        let main = "class Main { public static void main(String[] a) { \
                    System.out.println(\"java \" + System.getProperty(\"java.home\")); } }";
        fs::write(root.join("Main.java"), main).unwrap();
        for (vendor, major) in [
            (Vendor::Temurin, 21),
            (Vendor::Corretto, 21),
            (Vendor::Zulu, 25),
        ] {
            let sdk = download(&sdks, Kind::Java, vendor, major, &sdks.place(Kind::Java));
            assert_eq!(sdk.source, vendor.title());
            let file = ProjectFile {
                java: Some(sdks.choice(Kind::Java, &sdk)),
                ..ProjectFile::default()
            };
            file.save(&root).unwrap();
            let version = run(&root, &sdks, "java -version");
            assert!(version.contains(&sdk.version), "{version}");
            let text = run(&root, &sdks, "java Main.java");
            assert!(text.contains(&sdk.home.display().to_string()), "{text}");
            sdk_store::remove(&sdks, Kind::Java, &sdk).unwrap();
            assert!(!sdk.home.exists());
        }
        assert_eq!(names(&sdks.jdks[0]), [""; 0]);
    }

    #[gpui::test]
    #[ignore = "scarica Node, npm, Vite e le librerie"]
    fn node_and_npm_work_without_nvm(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (config, folder) = (temporary(), temporary());
        let near = folder.path().join("lavoro/vecchio");
        fs::create_dir_all(&near).unwrap();
        let sdks = real(folder.path());
        let node = download(&sdks, Kind::Node, Vendor::Node, 24, &sdks.place(Kind::Node));
        let npm = download(&sdks, Kind::Npm, Vendor::Npm, 10, &sdks.place(Kind::Npm));
        let bundled = sdks.bundled_npm(Some(&node)).unwrap();
        assert_ne!(bundled, npm.version);

        let (workspace, cx) = open(Some(&near), all_plugins(), &config, cx);
        workspace.update(cx, |workspace, _| workspace.sdks = sdks.clone());
        let view = open_view(&workspace, "", cx);
        cx.simulate_input("sito");
        start_from(&view, "vue", cx);
        view.update(cx, |view, cx| {
            view.toggle("install", cx);
            view.pick(NODE, &node.version, cx);
            view.confirm(cx);
        });
        let root = folder.path().join("lavoro/sito");
        for _ in 0..10 {
            // Ogni attesa è di 30 secondi, e il primo download di Vite può essere più lungo.
            assert_eq!(error(&view, cx), "");
            if is_opened(&workspace, &root, cx) {
                break;
            }
            let start = std::time::Instant::now();
            while start.elapsed().as_secs() < 30 && !is_opened(&workspace, &root, cx) {
                cx.run_until_parked();
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        let mut file = ProjectFile::load(&root).unwrap();
        assert_eq!(file.node.as_ref(), Some(&node.version));
        assert_eq!(
            run(&root, &sdks, "node --version").trim(),
            format!("v{}", node.version)
        );
        assert_eq!(run(&root, &sdks, "npm --version").trim(), bundled);
        file.npm = Some(npm.version.clone());
        file.save(&root).unwrap();
        assert_eq!(run(&root, &sdks, "npm --version").trim(), npm.version);
        assert_eq!(run(&root, &sdks, "npx --version").trim(), npm.version);
        run(&root, &sdks, "npm install");
        run(&root, &sdks, "npm run build");
        assert!(root.join("dist/index.html").is_file());
    }
}
