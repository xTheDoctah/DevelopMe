//! Breakpoint di riga: dove sono, come si salvano e come seguono i file.
//!
//! Le righe partono da 0, come nel [`developme_core::Document`].

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use gpui::{Context, Entity, EventEmitter, Window};
use serde::{Deserialize, Serialize};

use crate::{commands::ToggleBreakpoint, editor::Editor, settings::Settings, workspace::Workspace};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Breakpoint {
    pub line: usize,
    pub enabled: bool,
    /// Un'espressione nel linguaggio del programma, che si ferma solo se è vera.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
}

/// I breakpoint di ogni file, con il percorso assoluto. In ordine di riga e una volta sola.
pub type Files = BTreeMap<PathBuf, Vec<Breakpoint>>;

/// Quelli del progetto aperto, anche nei file senza una scheda.
#[derive(Default)]
pub struct Breakpoints {
    files: Files,
    /// La cartella del progetto, come è stata aperta.
    root: Option<PathBuf>,
    /// Diversi da quelli salvati.
    unsaved: bool,
}

/// L'utente ne ha messo, tolto o cambiato uno in questo file. Non arriva quando si spostano
/// con il testo.
pub struct BreakpointsEdited(pub PathBuf);

impl EventEmitter<BreakpointsEdited> for Breakpoints {}

impl Breakpoints {
    /// Quelli di un file, dal primo.
    pub fn of(&self, path: &Path) -> &[Breakpoint] {
        self.files.get(path).map_or(&[], Vec::as_slice)
    }

    /// Le righe su cui fermarsi, per ogni file che ne ha.
    pub fn active(&self) -> impl Iterator<Item = (&Path, Vec<usize>)> {
        self.files.iter().filter_map(|(path, found)| {
            let enabled = found.iter().filter(|breakpoint| breakpoint.enabled);
            let lines: Vec<_> = enabled.map(|breakpoint| breakpoint.line).collect();
            (!lines.is_empty()).then_some((path.as_path(), lines))
        })
    }

    /// Tutti, in ordine di file e di riga.
    pub fn files(&self) -> &Files {
        &self.files
    }

    /// Per riconoscere i file di cui parla un debugger.
    pub fn spelling(&self) -> Spelling {
        Spelling {
            root: self.root.clone(),
            files: self.files.keys().cloned().collect(),
        }
    }

    /// Lo mette, o lo toglie se c'è già.
    pub fn toggle(&mut self, path: &Path, line: usize, cx: &mut Context<Self>) {
        self.edit(path, cx, |found| {
            match found.iter().position(|breakpoint| breakpoint.line == line) {
                Some(index) => {
                    found.remove(index);
                }
                None => found.push(Breakpoint {
                    line,
                    enabled: true,
                    condition: None,
                }),
            }
        });
        cx.emit(BreakpointsEdited(path.to_owned()));
    }

    /// Lo attiva o disattiva, senza toglierlo. Dove non c'è, non fa nulla.
    pub fn toggle_enabled(&mut self, path: &Path, line: usize, cx: &mut Context<Self>) {
        self.edit(path, cx, |found| {
            for breakpoint in found.iter_mut().filter(|found| found.line == line) {
                breakpoint.enabled = !breakpoint.enabled;
            }
        });
        cx.emit(BreakpointsEdited(path.to_owned()));
    }

    /// Cambia la condizione, mettendo il breakpoint se non c'è. Vuota la toglie.
    pub fn set_condition(
        &mut self,
        path: &Path,
        line: usize,
        condition: &str,
        cx: &mut Context<Self>,
    ) {
        let condition = Some(condition.to_owned());
        self.edit(path, cx, |found| {
            match found.iter_mut().find(|breakpoint| breakpoint.line == line) {
                Some(breakpoint) => breakpoint.condition = condition,
                None => found.push(Breakpoint {
                    line,
                    enabled: true,
                    condition,
                }),
            }
        });
        cx.emit(BreakpointsEdited(path.to_owned()));
    }

    /// Rimette quelli spariti con la loro riga, che ora è tornata.
    pub fn restore(&mut self, path: &Path, back: Vec<Breakpoint>, cx: &mut Context<Self>) {
        self.edit(path, cx, |found| found.extend(back));
    }

    /// Il testo è cambiato: `moved` dice dov'è finita ogni riga, `None` se non c'è più.
    pub fn follow(
        &mut self,
        path: &Path,
        moved: &[(usize, Option<usize>)],
        cx: &mut Context<Self>,
    ) {
        self.edit(path, cx, |found| {
            found.retain_mut(|breakpoint| {
                match moved.iter().find(|(from, _)| *from == breakpoint.line) {
                    Some((_, Some(line))) => breakpoint.line = *line,
                    Some((_, None)) => return false,
                    None => {}
                }
                true
            });
        });
    }

    /// Toglie quelli oltre la fine del file, che può essersi accorciato mentre era chiuso.
    pub fn clip(&mut self, path: &Path, line_count: usize, cx: &mut Context<Self>) {
        self.edit(path, cx, |found| {
            found.retain(|breakpoint| breakpoint.line < line_count)
        });
    }

    fn edit(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Vec<Breakpoint>),
    ) {
        let mut found = self.of(path).to_vec();
        edit(&mut found);
        self.set(path, found, cx);
    }

    fn set(&mut self, path: &Path, found: Vec<Breakpoint>, cx: &mut Context<Self>) {
        let found = tidy(found);
        if found == self.of(path) {
            return;
        }
        match found.is_empty() {
            true => self.files.remove(path),
            false => self.files.insert(path.to_owned(), found),
        };
        self.unsaved = true;
        cx.notify();
    }

    /// Il documento di `from` è stato salvato in `to`, che prima poteva contenere altro.
    pub fn saved_as(&mut self, from: Option<&Path>, to: &Path, cx: &mut Context<Self>) {
        let found = from.map_or(Vec::new(), |from| self.of(from).to_vec());
        self.set(to, found, cx);
    }

    /// Un file o una cartella ha cambiato nome.
    pub fn renamed(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let inside: Vec<_> = (self.files.keys())
            .filter(|path| path.starts_with(from))
            .cloned()
            .collect();
        for old in inside {
            let rest = old.strip_prefix(from).unwrap_or(Path::new(""));
            // `join` con un percorso vuoto aggiungerebbe una barra in fondo.
            let new = match rest.as_os_str().is_empty() {
                true => to.to_owned(),
                false => to.join(rest),
            };
            let found = self.of(&old).to_vec();
            self.set(&old, Vec::new(), cx);
            self.set(&new, found, cx);
        }
    }

    /// Un file o una cartella è stato eliminato, almeno in parte.
    pub fn deleted(&mut self, path: &Path, cx: &mut Context<Self>) {
        let gone: Vec<_> = (self.files.keys())
            .filter(|file| file.starts_with(path) && !file.exists())
            .cloned()
            .collect();
        for file in gone {
            self.set(&file, Vec::new(), cx);
        }
    }

    fn replace(&mut self, root: Option<PathBuf>, files: Files, cx: &mut Context<Self>) {
        self.root = root;
        // Il file si può scrivere a mano.
        let files = files.into_iter().map(|(path, found)| (path, tidy(found)));
        self.files = files.filter(|(_, found)| !found.is_empty()).collect();
        self.unsaved = false;
        cx.notify();
    }
}

/// Come l'editor scrive i percorsi dei file, che possono passare da un collegamento simbolico. I
/// debugger spesso danno quello vero, e con quello l'editor aprirebbe un altro file, senza i
/// breakpoint. Le schede aperte le riconosce già [`Workspace::tab_with_path`].
pub struct Spelling {
    root: Option<PathBuf>,
    files: Vec<PathBuf>,
}

impl Spelling {
    /// I percorsi da mostrare al posto di questi, `None` per quelli che non sono un file. Legge
    /// il disco: va chiamata in background.
    pub fn resolve(&self, paths: Vec<PathBuf>) -> BTreeMap<PathBuf, Option<PathBuf>> {
        let root = self.root.as_deref();
        let real_root = root.and_then(|root| fs::canonicalize(root).ok());
        // Prima quelli nel progetto: lo stesso file può avere breakpoint anche con il nome vero.
        let inside = |path: &&PathBuf| root.is_some_and(|root| path.starts_with(root));
        let (first, last): (Vec<_>, Vec<_>) = self.files.iter().partition(inside);
        let known = first.into_iter().chain(last);
        let known: Vec<_> = known
            .filter_map(|path| Some((fs::canonicalize(path).ok()?, path)))
            .collect();
        let resolve = |path: &Path| {
            if !path.is_absolute() || !path.is_file() {
                return None;
            }
            let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
            if let Some((_, known)) = known.iter().find(|(known, _)| *known == real) {
                return Some((*known).clone());
            }
            let (Some(root), Some(real_root)) = (root, &real_root) else {
                return Some(path.to_owned());
            };
            if path.starts_with(root) {
                return Some(path.to_owned());
            }
            // Meglio com'è scritto: può passare da un collegamento dentro il progetto.
            let inside = path.strip_prefix(real_root);
            let inside = inside.or_else(|_| real.strip_prefix(real_root));
            Some(inside.map_or_else(|_| path.to_owned(), |inside| root.join(inside)))
        };
        let mut found = BTreeMap::new();
        for path in paths {
            (found.entry(path)).or_insert_with_key(|path| resolve(path));
        }
        found
    }
}

/// In ordine e uno per riga. Se due finiscono sulla stessa, resta quello che ferma di più.
fn tidy(mut found: Vec<Breakpoint>) -> Vec<Breakpoint> {
    for breakpoint in &mut found {
        // Va su una riga sola, nel campo in cui si scrive e nel pannello.
        let condition = breakpoint.condition.take().unwrap_or_default();
        let condition = condition.replace(['\r', '\n'], " ").trim().to_owned();
        breakpoint.condition = Some(condition).filter(|condition| !condition.is_empty());
    }
    found.sort_by_key(|found| (found.line, !found.enabled, found.condition.is_some()));
    found.dedup_by_key(|breakpoint| breakpoint.line);
    found
}

impl Workspace {
    /// Da chiamare quando si apre o si chiude un progetto.
    pub fn load_breakpoints(&mut self, cx: &mut Context<Self>) {
        let root = self.project(cx);
        let files = match &root {
            Some(root) => cx.global::<Settings>().breakpoints(root),
            None => Ok(Files::new()),
        };
        let files = files.unwrap_or_else(|error| {
            self.show(format!("Breakpoint non caricati: {error}"), true, cx);
            Files::new()
        });
        self.breakpoints
            .update(cx, |breakpoints, cx| breakpoints.replace(root, files, cx));
    }

    /// Senza un progetto valgono solo finché l'editor è aperto.
    pub fn save_breakpoints(&mut self, cx: &mut Context<Self>) {
        let breakpoints = self.breakpoints.read(cx);
        let Some(root) = self.project(cx).filter(|_| breakpoints.unsaved) else {
            return;
        };
        let saved = cx
            .global::<Settings>()
            .save_breakpoints(&root, &breakpoints.files);
        match saved {
            Ok(()) => (self.breakpoints).update(cx, |breakpoints, _| breakpoints.unsaved = false),
            Err(error) => self.show(format!("Breakpoint non salvati: {error}"), true, cx),
        }
    }

    /// L'utente ha scelto di non salvare questi file: i breakpoint tornano dove stanno nel
    /// file sul disco.
    pub fn discard_changes(
        &mut self,
        editors: &[Entity<Editor>],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for editor in editors {
            let path = editor.update(cx, |editor, cx| {
                // Se il file non si legge, resta comunque il testo salvato l'ultima volta.
                editor.document.discard_changes().ok();
                editor.changed(window, cx);
                editor.document.path().map(Path::to_owned)
            });
            if let Some(path) = path {
                // Può non essere mai stato scritto.
                (self.breakpoints).update(cx, |found, cx| found.deleted(&path, cx));
            }
        }
        self.save_breakpoints(cx);
    }

    /// Ci arriva solo ciò che l'editor non ha potuto fare.
    pub fn refuse_breakpoint(
        &mut self,
        _: &ToggleBreakpoint,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = "I breakpoint si mettono solo nei file: salva prima il documento";
        self.show(text, true, cx);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn paths_of_a_debugger_are_written_like_in_the_editor() {
        let folder = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(folder.path()).unwrap();
        let (real, link) = (base.join("vera"), base.join("progetto"));
        fs::create_dir_all(real.join("src")).unwrap();
        for name in ["a.c", "src/b.c", "src/c.c"] {
            fs::write(real.join(name), "").unwrap();
        }
        fs::write(base.join("fuori.c"), "").unwrap();
        symlink(&real, &link).unwrap();
        // Dentro il progetto, una cartella e un file con due nomi.
        symlink(real.join("src"), real.join("altra")).unwrap();
        symlink(base.join("fuori.c"), real.join("dentro.c")).unwrap();
        let resolve = |root: Option<&PathBuf>, files: &[PathBuf], path: PathBuf| {
            let spelling = Spelling {
                root: root.cloned(),
                files: files.to_vec(),
            };
            spelling.resolve(vec![path.clone()]).remove(&path).unwrap()
        };
        let root = Some(&link);
        // Anche senza breakpoint nel file.
        assert_eq!(resolve(root, &[], real.join("a.c")), Some(link.join("a.c")));
        assert_eq!(resolve(root, &[], link.join("a.c")), Some(link.join("a.c")));
        let other = link.join("altra/b.c");
        assert_eq!(
            resolve(root, &[], real.join("altra/b.c")),
            Some(other.clone())
        );
        // Il nome con cui si è messo il breakpoint vince.
        let known = [other.clone(), link.join("dentro.c")];
        assert_eq!(resolve(root, &known, real.join("src/b.c")), Some(other));
        let outside = base.join("fuori.c");
        assert_eq!(
            resolve(root, &known, outside.clone()),
            Some(known[1].clone())
        );
        let both = [real.join("a.c"), link.join("a.c")];
        assert_eq!(
            resolve(root, &both, real.join("a.c")),
            Some(both[1].clone())
        );
        // Fuori dal progetto, o senza, resta com'è.
        assert_eq!(resolve(root, &[], outside.clone()), Some(outside));
        assert_eq!(resolve(None, &[], real.join("a.c")), Some(real.join("a.c")));
        for missing in [real.join("manca.c"), real.join("src"), "a.c".into()] {
            assert_eq!(resolve(root, &known, missing), None);
        }
    }
}
