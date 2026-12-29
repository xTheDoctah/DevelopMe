//! La prima schermata e lo scaricamento dei progetti.

use std::{fs, path::Path, process::Command};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, px, size};

use crate::{
    settings::Settings,
    tests::{all_plugins, click, open, press, temporary, text, wait_until},
    workspace::Workspace,
};

fn on_start(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> bool {
    workspace.read_with(cx, |workspace, _| workspace.start.is_some())
}

fn project(workspace: &Entity<Workspace>, cx: &VisualTestContext) -> Option<std::path::PathBuf> {
    workspace.read_with(cx, |workspace, cx| workspace.project(cx))
}

#[cfg(unix)]
fn show_start(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    workspace.update_in(cx, |workspace, window, cx| workspace.show_start(window, cx));
    cx.run_until_parked();
}

fn git(directory: &Path, arguments: &[&str]) {
    let status = Command::new("git")
        .current_dir(directory)
        .args(["-c", "user.name=x", "-c", "user.email=x@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(arguments)
        .status();
    assert!(status.unwrap().success());
}

/// Un repository con un file.
fn repository(root: &Path) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("a.txt"), "ciao").unwrap();
    git(root, &["init", "--quiet"]);
    git(root, &["add", "."]);
    git(root, &["commit", "--quiet", "-m", "x"]);
}

#[gpui::test]
fn it_appears_only_without_a_project(cx: &mut TestAppContext) {
    let (config, folder) = (temporary(), temporary());
    let settings = config.path().to_owned();
    cx.update(|cx| {
        let mut settings = Settings::load(settings, cx);
        settings.plugins.push(("prova".into(), "Prova".into()));
        cx.set_global(settings);
        crate::commands::init(&all_plugins(), cx);
    });
    let (workspace, cx) =
        cx.add_window_view(|window, cx| Workspace::new(None, all_plugins(), window, cx));
    assert!(on_start(&workspace, cx));
    assert_eq!(cx.window_title().unwrap(), "Benvenuto in Fucina");
    // I comandi dell'editor non fanno nulla di nascosto.
    press("file.save-all", cx);
    press("edit.find", cx);
    assert!(!cx.did_prompt_for_new_path());
    assert!(on_start(&workspace, cx));
    assert!(cx.debug_bounds("menu-File").is_none());
    click("start-customize", cx);
    click("status-bar", cx);
    assert!(!cx.update(|_, cx| cx.global::<Settings>().preferences().status_bar));
    click("start-plugins", cx);
    assert!(cx.debug_bounds("plugin-0").is_some());
    click("start-projects", cx);
    click("start-menu", cx);
    click("item-file.new", cx);
    cx.simulate_input("x");
    assert_eq!(text(&workspace, cx), "x");

    let (workspace, cx) = open(Some(folder.path()), all_plugins(), &config, cx);
    assert!(!on_start(&workspace, cx));
}

#[gpui::test]
fn closing_a_project_returns_to_the_recent_ones(cx: &mut TestAppContext) {
    let (config, folder) = (temporary(), temporary());
    let roots = ["uno", "due"].map(|name| folder.path().join(name));
    for root in &roots {
        fs::create_dir(root).unwrap();
        fs::write(root.join("a.txt"), "ciao").unwrap();
    }
    let (workspace, cx) = open(Some(&roots[0]), all_plugins(), &config, cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_project(&roots[1], window, cx);
        workspace.open_path(&roots[1].join("a.txt"), false, window, cx);
    });
    click("project", cx);
    click("item-file.close-folder", cx);
    cx.run_until_parked();
    assert!(on_start(&workspace, cx));
    assert_eq!(project(&workspace, cx), None);
    assert_eq!(text(&workspace, cx), "", "anche i file si chiudono");

    // Il più recente è già scelto; il suo menu lo toglie dall'elenco.
    click("more-due", cx);
    click("item-forget-recent", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("recent-due").is_none());
    assert!(roots[1].join("a.txt").exists());
    cx.simulate_input("niente");
    cx.run_until_parked();
    assert!(cx.debug_bounds("recent-uno").is_none());
    press("edit.select-all", cx);
    cx.simulate_input("UNO");
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(project(&workspace, cx).as_ref(), Some(&roots[0]));
    assert!(!on_start(&workspace, cx));
}

#[gpui::test]
fn projects_are_cloned_from_an_address(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let origin = folder.path().join("origine/negozio");
    repository(&origin);
    let near = folder.path().join("lavoro/altro");
    fs::create_dir_all(&near).unwrap();
    let (workspace, cx) = open(Some(&near), all_plugins(), &config, cx);
    click("project", cx);
    click("item-file.close-folder", cx);
    cx.run_until_parked();

    click("start-clone", cx);
    cx.run_until_parked();
    cx.simulate_input(&folder.path().join("manca").display().to_string());
    click("clone-start", cx);
    let cloning = |workspace: &Entity<Workspace>, cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            (workspace.clone.as_ref()).is_some_and(|(view, _)| view.read(cx).is_cloning())
        })
    };
    wait_until(cx, |cx| !cloning(&workspace, cx));
    assert!(
        on_start(&workspace, cx),
        "un errore lascia aperta la finestra"
    );
    assert!(cx.debug_bounds("clone-start").is_some());

    press("edit.select-all", cx);
    cx.simulate_input(&origin.display().to_string());
    cx.simulate_keystrokes("enter");
    let root = folder.path().join("lavoro/negozio");
    wait_until(cx, |cx| project(&workspace, cx).as_ref() == Some(&root));
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "ciao");
    assert!(cx.debug_bounds("clone-start").is_none());
}

/// Un finto `gh` che elenca un repository locale.
#[cfg(unix)]
#[gpui::test]
fn repositories_are_listed_and_chosen(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    cx.executor().allow_parking();
    let (config, folder) = (temporary(), temporary());
    let origin = folder.path().join("origine/negozio");
    repository(&origin);
    let programs = folder.path().join("bin");
    fs::create_dir(&programs).unwrap();
    let answer = format!(
        r#"[{{"full_name":"io/negozio","clone_url":"{}"}},{{"full_name":"io/altro","clone_url":"x"}}]"#,
        origin.display()
    );
    let gh = programs.join("gh");
    fs::write(&gh, format!("#!/bin/sh\ncat <<'FINE'\n{answer}\nFINE\n")).unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
    let near = folder.path().join("lavoro/altro");
    fs::create_dir_all(&near).unwrap();

    let (workspace, cx) = open(Some(&near), all_plugins(), &config, cx);
    workspace.update(cx, |workspace, _| workspace.formatters = vec![programs]);
    show_start(&workspace, cx);
    click("start-clone", cx);
    cx.run_until_parked();
    click("source-github", cx);
    wait_until(cx, |cx| cx.debug_bounds("repository-io/negozio").is_some());
    cx.simulate_input("nego");
    cx.run_until_parked();
    assert!(cx.debug_bounds("repository-io/altro").is_none());
    click("repository-io/negozio", cx);
    click("clone-start", cx);
    let root = folder.path().join("lavoro/negozio");
    wait_until(cx, |cx| project(&workspace, cx).as_ref() == Some(&root));
}

#[gpui::test]
fn recent_projects_open_beside_the_menus(cx: &mut TestAppContext) {
    let (config, folder) = (temporary(), temporary());
    // Due con lo stesso nome.
    let roots = ["uno", "due", "tre", "altri/uno"].map(|name| folder.path().join(name));
    for root in &roots {
        fs::create_dir_all(root).unwrap();
    }
    let (workspace, cx) = open(Some(&roots[0]), all_plugins(), &config, cx);
    let point_at = |selector: &'static str, cx: &mut VisualTestContext| {
        let place = cx.debug_bounds(selector).unwrap().center();
        cx.simulate_mouse_move(place, None, Modifiers::default());
        cx.run_until_parked();
    };
    click("project", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("submenu").is_none());
    point_at("item-file.recent", cx);
    assert!(
        cx.debug_bounds("item-recent-none").is_some(),
        "non ce ne sono altri"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("submenu").is_none());
    workspace.update_in(cx, |workspace, window, cx| {
        for root in &roots[1..] {
            workspace.open_project(root, window, cx);
        }
    });

    // Si apre passandoci sopra, di fianco, e si chiude passando su un'altra voce.
    click("project", cx);
    cx.run_until_parked();
    point_at("item-file.recent", cx);
    let row = cx.debug_bounds("item-file.recent").unwrap();
    assert!(cx.debug_bounds("submenu").unwrap().left() >= row.right() - px(1.));
    let (two, three) = ("item-recent-due", "item-recent-tre");
    assert!(cx.debug_bounds(three).unwrap().top() < cx.debug_bounds(two).unwrap().top());
    point_at(two, cx);
    assert!(cx.debug_bounds("submenu").is_some());
    point_at("item-file.clone", cx);
    assert!(cx.debug_bounds("submenu").is_none());
    point_at("item-file.recent", cx);
    click(two, cx);
    cx.run_until_parked();
    assert_eq!(project(&workspace, cx).as_ref(), Some(&roots[1]));
    assert!(cx.debug_bounds("submenu").is_none());

    // Con un clic, e anche dove lo spazio è poco.
    cx.simulate_resize(size(px(420.), px(300.)));
    cx.run_until_parked();
    click("project", cx);
    cx.run_until_parked();
    click("item-file.recent", cx);
    cx.run_until_parked();
    let submenu = cx.debug_bounds("submenu").unwrap();
    assert!(submenu.left() >= px(0.) && submenu.right() <= px(420.));
    assert!(submenu.top() >= px(0.) && submenu.bottom() <= px(300.));
    click(three, cx);
    cx.run_until_parked();
    assert_eq!(project(&workspace, cx).as_ref(), Some(&roots[2]));

    // Dalla ricerca dei comandi si possono cercare.
    cx.dispatch_action(crate::commands::RecentProjects);
    cx.simulate_input("due");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(project(&workspace, cx).as_ref(), Some(&roots[1]));
}
