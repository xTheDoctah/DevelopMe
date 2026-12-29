//! Le condizioni dei breakpoint: a chi mandarle e come accorgersi che una è sbagliata.
//!
//! Gli adapter non lo dicono allo stesso modo:
//! - gdb accetta qualsiasi testo finché il programma non è caricato; poi, se la condizione non
//!   vale lì, disattiva il breakpoint senza avvisare. Mandandola di nuovo a programma caricato
//!   la controlla e la rifiuta con il motivo. Se fallisce calcolandola, si ferma e lo scrive,
//!   ma solo quando il programma riparte.
//! - debugpy non la controlla mai e, se fallisce calcolandola, di suo non si ferma, e per un
//!   nome che non esiste non lo scrive nemmeno. Gli si può chiedere di fare entrambe le cose.
//! - js-debug non si ferma. Se la condizione non si può leggere la ripete nell'errore; se
//!   fallisce calcolandola scrive solo il motivo tra gli errori del programma, che per Node
//!   arrivano da un'altra connessione.
//! - quello di Java rifiuta la sintassi sbagliata; se fallisce calcolandola si ferma, e lo dice
//!   prima con un evento `breakpoint`.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use gpui::Context;
use serde_json::{Value, json};

use super::{DebugEvent, Debugger, JS_DEBUG, Peer, PlacedBreakpoint, Session, State};
use crate::{breakpoints::Breakpoint, dap::Answer};

const GDB: &str = "gdb";
const DEBUGPY: &str = "debugpy";

/// Il breakpoint come lo vuole il protocollo.
pub fn request(breakpoint: &Breakpoint) -> Value {
    let mut request = json!({ "line": breakpoint.line + 1 });
    if let Some(condition) = &breakpoint.condition {
        request["condition"] = condition.as_str().into();
    }
    request
}

/// Il breakpoint e l'errore di cui parla un messaggio di debugpy.
fn debugpy_error(text: &str) -> Option<(&str, &str)> {
    let (_, rest) = text.split_once("expression in conditional breakpoint: ")?;
    let (condition, details) = rest.split_once('\n')?;
    // Prima c'è il percorso dell'errore dentro la condizione, che non serve.
    let error = details.lines().rfind(|line| !line.trim().is_empty())?;
    Some((condition.trim(), error.trim()))
}

/// Il numero del breakpoint di cui gdb spiega l'errore, e ciò che segue.
fn gdb_error(text: &str) -> Option<(i64, &str)> {
    let (_, rest) = text.split_once("Error in testing condition for breakpoint ")?;
    let (id, error) = rest.split_once(':')?;
    // Un breakpoint in più punti ha anche il numero del punto.
    let id = id.split('.').next()?;
    Some((id.trim().parse().ok()?, error))
}

/// La condizione, se c'è, e l'errore di cui parla un messaggio di js-debug.
fn js_debug_error(text: &str) -> Option<(Option<String>, &str)> {
    if let Some((_, rest)) = text.split_once("Breakpoint condition error: ") {
        return Some((None, rest.lines().next()?));
    }
    let (_, rest) = text.split_once("Syntax error setting breakpoint with condition ")?;
    // La condizione è scritta come una stringa JSON.
    let mut words = serde_json::Deserializer::from_str(rest).into_iter::<String>();
    let condition = words.next()?.ok()?;
    let (_, error) = rest[words.byte_offset()..].split_once(": ")?;
    Some((Some(condition), error))
}

/// gdb non ha potuto calcolarla senza effetti: non dice se è sbagliata.
fn is_forbidden(error: &str) -> bool {
    error.contains("may-call-functions") || error.contains("is not allowed")
}

/// Perché un breakpoint non va, da ciò che ne dicono tutti i processi. Basta che uno lo
/// accetti: gli altri possono non avere quel file. Il motivo migliore è quello dell'ultimo. Una
/// condizione che fallisce, invece, è sbagliata anche se succede in uno solo.
pub(super) fn verdict<'a>(all: &[&'a PlacedBreakpoint]) -> Option<&'a str> {
    let mut reasons = all.iter().map(|found| found.rejected.as_deref());
    let first = reasons.next()?;
    let rejected = reasons.fold(first, |known, reason| known.and(reason));
    rejected.or_else(|| all.iter().find_map(|found| found.problem.as_deref()))
}

impl Peer {
    /// Ciò che ha risposto per ognuno di questi breakpoint di un file, se è attivo.
    fn answers(&self, path: &Path, breakpoints: &[Breakpoint]) -> Vec<Option<&PlacedBreakpoint>> {
        let placed = self.placed.get(path);
        let placed = placed.map_or(&[][..], |placed| &placed.found);
        let enabled = breakpoints.iter().filter(|found| found.enabled).count();
        let mut position = 0;
        let answers = breakpoints.iter().map(|breakpoint| {
            if !breakpoint.enabled {
                return None;
            }
            // Dopo averli mandati possono essersi spostati con il testo: l'ordine resta.
            let found = match placed.len() == enabled {
                true => placed.get(position),
                false => placed.iter().find(|found| found.line == breakpoint.line),
            };
            position += 1;
            found
        });
        answers.collect()
    }
}

impl Session {
    /// Perché ognuno di questi breakpoint di un file non ferma il programma, o ha la
    /// condizione sbagliata. `None` se è a posto o disattivato.
    pub fn problems(&self, path: &Path, breakpoints: &[Breakpoint]) -> Vec<Option<String>> {
        let started = self.state != State::Starting;
        let peers = self.peers.iter().filter(|peer| started && !peer.over);
        let answers: Vec<_> = peers.map(|peer| peer.answers(path, breakpoints)).collect();
        let problems = (0..breakpoints.len()).map(|index| {
            let all: Vec<_> = answers.iter().filter_map(|all| all[index]).collect();
            verdict(&all).map(str::to_owned)
        });
        problems.collect()
    }
}

impl Debugger {
    /// Separa quelli che l'adapter non può rispettare: mandarli senza condizione li
    /// trasformerebbe in breakpoint normali.
    pub(super) fn split_conditions(
        &mut self,
        found: Vec<Breakpoint>,
        cx: &mut Context<Self>,
    ) -> (Vec<Breakpoint>, Vec<PlacedBreakpoint>) {
        let Some(session) = &mut self.session else {
            return (found, Vec::new());
        };
        if session.capabilities["supportsConditionalBreakpoints"] == true {
            return (found, Vec::new());
        }
        let (refused, accepted): (Vec<_>, Vec<_>) = found
            .into_iter()
            .partition(|found| found.condition.is_some());
        if !refused.is_empty() && !std::mem::replace(&mut session.warned, true) {
            let text = "Questo debugger non accetta condizioni: i breakpoint che ne hanno una \
                        non fermano il programma";
            self.say(text);
            self.flush(cx);
            cx.emit(DebugEvent::Refused(text.into()));
        }
        let refused = refused.into_iter().map(|breakpoint| PlacedBreakpoint {
            id: None,
            line: breakpoint.line,
            rejected: Some("Questo debugger non accetta condizioni".into()),
            condition: breakpoint.condition,
            problem: None,
        });
        (accepted, refused.collect())
    }

    /// Da chiamare prima di mandare i breakpoint.
    pub(super) fn stop_on_wrong_conditions(&mut self, peer: u32) {
        if (self.session.as_ref()).is_some_and(|session| session.adapter == DEBUGPY) {
            // Gli errori su cui non fermarsi e quelli da non scrivere: nessuno. Se una
            // versione non lo prevede, resta com'era.
            let arguments = json!({
                "skipSuspendOnBreakpointException": [],
                "skipPrintBreakpointException": [],
            });
            self.ask_to(peer, "setDebuggerProperty", arguments, |_, _, _| {});
        }
    }

    /// L'adapter ha accettato un breakpoint che aveva in sospeso.
    pub(super) fn check_condition(&mut self, peer: u32, id: i64, cx: &mut Context<Self>) {
        let session = (self.session.as_mut()).filter(|session| session.adapter == GDB);
        let path = session.and_then(|session| {
            let mut placed = session.peer(peer)?.placed.iter();
            let (path, _) = placed.find(|(_, placed)| {
                let mut found = placed.found.iter();
                found.any(|found| found.id == Some(id) && found.condition.is_some())
            })?;
            Some(path.clone())
        });
        if let Some(path) = path {
            self.send_breakpoints(peer, path, cx);
        }
    }

    /// Dopo che i breakpoint di un file hanno avuto risposta: una condizione rifiutata
    /// significa che il programma non si fermerà dove l'utente si aspetta.
    pub(super) fn explain_failures(
        &mut self,
        peer: u32,
        path: &Path,
        answer: &Answer,
        cx: &mut Context<Self>,
    ) {
        let session = self.session.as_mut();
        let Some(peer) = session.and_then(|session| session.peer(peer)) else {
            return;
        };
        // Chi è solo in sospeso può ancora essere accettato.
        let answers = answer.as_ref().ok();
        let answers = answers.and_then(|answer| answer["breakpoints"].as_array());
        let failed = |id| {
            let mut answers = answers.into_iter().flatten();
            answers.any(|answer| answer["reason"] == "failed" && answer["id"].as_i64() == id)
        };
        let placed = peer.placed.get(path).into_iter();
        let wrong = placed.flat_map(|placed| &placed.found).find_map(|found| {
            found.condition.as_ref()?;
            let error = found.rejected.as_ref().filter(|error| !error.is_empty())?;
            failed(found.id).then(|| (found.line, error.clone()))
        });
        if let Some((line, error)) = wrong {
            self.report_condition(path, line, &error, cx);
        }
    }

    /// Cerca nell'output dell'adapter gli errori nel calcolare una condizione.
    pub(super) fn notice_wrong_condition(&mut self, from: u32, text: &str, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let adapter = session.adapter.clone();
        if adapter.starts_with(JS_DEBUG) {
            if let Some((condition, error)) = js_debug_error(text) {
                let error = error.trim().to_owned();
                self.place_wrong_condition(condition.as_deref(), &error, cx);
            }
            return;
        }
        let Some(peer) = session.peer(from) else {
            return;
        };
        let (id, condition, error) = match adapter.as_str() {
            GDB => match (gdb_error(text), peer.failing.take()) {
                // Il motivo arriva con il messaggio dopo.
                (Some((id, error)), _) if error.trim().is_empty() => {
                    peer.failing = Some(id);
                    return;
                }
                (Some((id, error)), _) => (Some(id), None, error),
                (None, Some(id)) => (Some(id), None, text),
                (None, None) => return,
            },
            DEBUGPY => match debugpy_error(text) {
                Some((condition, error)) => (None, Some(condition), error),
                None => return,
            },
            _ => return,
        };
        let (condition, error) = (condition.map(str::to_owned), error.trim().to_owned());
        self.mark_wrong(from, &error, cx, |found| match &condition {
            Some(condition) => found.condition.as_ref() == Some(condition),
            None => found.id == id,
        });
    }

    /// Per chi non dice di quale breakpoint è l'errore, né quale processo lo ha.
    fn place_wrong_condition(
        &mut self,
        condition: Option<&str>,
        error: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &mut self.session else {
            return;
        };
        let is_it = |found: &PlacedBreakpoint| {
            let own = found.condition.as_deref();
            own.is_some() && (condition.is_none() || own == condition)
        };
        let mut places = BTreeSet::new();
        for peer in &session.peers {
            for (path, placed) in &peer.placed {
                let found = placed.found.iter().filter(|found| is_it(found));
                places.extend(found.map(|found| (path, found.line)));
            }
        }
        if condition.is_none() && places.len() != 1 {
            // Una volta per errore: può succedere a ogni giro di un ciclo.
            if session.unplaced.insert(error.to_owned()) {
                self.warn(
                    format!("Condizione di un breakpoint sbagliata: {error}"),
                    cx,
                );
            }
            return;
        }
        let peers: Vec<_> = session.peers.iter().map(|peer| peer.id).collect();
        for peer in peers {
            self.mark_wrong(peer, error, cx, is_it);
        }
    }

    /// L'adapter di Java dice da sé quale condizione è fallita: il breakpoint resta accettato.
    pub(super) fn notice_failed_condition(
        &mut self,
        from: u32,
        changed: &Value,
        cx: &mut Context<Self>,
    ) {
        let (id, error) = (changed["id"].as_i64(), changed["message"].as_str());
        if changed["verified"] == true
            && changed["reason"] == "failed"
            && let (Some(id), Some(error)) = (id, error)
        {
            self.mark_wrong(from, error, cx, |found| found.id == Some(id));
        }
    }

    /// Il programma si è fermato. gdb si ferma anche se la condizione fallisce, ma lo scrive
    /// solo quando riparte: per saperlo subito la si calcola di nuovo, senza lasciarle
    /// scrivere in memoria né chiamare funzioni.
    pub(super) fn check_hit(&mut self, from: u32, stopped: &Value) {
        let session = (self.session.as_mut()).filter(|session| session.adapter == GDB);
        let Some(peer) = session.and_then(|session| session.peer(from)) else {
            return;
        };
        let hit = stopped["hitBreakpointIds"].as_array().into_iter().flatten();
        let hit: Vec<_> = hit.filter_map(Value::as_i64).collect();
        let placed = peer.placed.values().flat_map(|placed| &placed.found);
        let conditions = placed.filter_map(|found| {
            let id = found.id.filter(|id| hit.contains(id))?;
            Some((id, found.condition.clone()?))
        });
        for (id, condition) in conditions.collect::<Vec<_>>() {
            let command = format!(
                "with may-call-functions off -- with may-write-registers off -- \
                 with may-write-memory off -- output {condition}"
            );
            let arguments = json!({ "expression": command, "context": "repl" });
            self.ask_stopped("evaluate", arguments, move |this, answer, cx| {
                if let Err(error) = answer
                    && !is_forbidden(&error)
                {
                    this.mark_wrong(from, &error, cx, |found| found.id == Some(id));
                }
            });
        }
    }

    fn mark_wrong(
        &mut self,
        peer: u32,
        error: &str,
        cx: &mut Context<Self>,
        is_it: impl Fn(&PlacedBreakpoint) -> bool,
    ) {
        let Some(session) = &mut self.session else {
            return;
        };
        // La prima volta basta: può succedere a ogni giro di un ciclo, e in ogni processo.
        let known: BTreeSet<(PathBuf, usize)> = (session.peers.iter())
            .flat_map(|peer| &peer.placed)
            .flat_map(|(path, placed)| placed.found.iter().map(move |found| (path, found)))
            .filter(|(_, found)| found.problem.as_deref() == Some(error))
            .map(|(path, found)| (path.clone(), found.line))
            .collect();
        let Some(peer) = session.peer(peer) else {
            return;
        };
        let mut wrong: Option<(PathBuf, usize)> = None;
        for (path, placed) in &mut peer.placed {
            for found in &mut placed.found {
                if found.condition.is_some() && is_it(found) {
                    found.problem = Some(error.to_owned());
                    let place = (path.clone(), found.line);
                    if !known.contains(&place) {
                        wrong.get_or_insert(place);
                    }
                }
            }
        }
        if let Some((path, line)) = wrong {
            self.report_condition(&path, line, error, cx);
        }
    }

    fn report_condition(&mut self, path: &Path, line: usize, error: &str, cx: &mut Context<Self>) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let text = format!("Condizione sbagliata in {name}:{}: {error}", line + 1);
        self.warn(text, cx);
    }

    fn warn(&mut self, text: String, cx: &mut Context<Self>) {
        self.say(&text);
        self.flush(cx);
        cx.emit(DebugEvent::Refused(text));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_found_in_the_output() {
        let text = "pydevd: Error while evaluating expression in conditional breakpoint: 1/0\n\
                    Traceback (most recent call last):\n  File \"<string>\", line 1, in <module>\n\
                    ZeroDivisionError: division by zero\n\n";
        let expected = Some(("1/0", "ZeroDivisionError: division by zero"));
        assert_eq!(debugpy_error(text), expected);
        assert_eq!(debugpy_error("ciao\n"), None);
        let text =
            "Syntax error setting breakpoint with condition \"a == \\\"x\" on line 4: Invalid";
        let expected = Some((Some("a == \"x".to_owned()), "Invalid"));
        assert_eq!(js_debug_error(text), expected);
        let text = "Breakpoint condition error: n is not defined\nciao\n";
        assert_eq!(js_debug_error(text), Some((None, "n is not defined")));
        assert_eq!(js_debug_error("ciao: x\n"), None);
        let text = "❌️ Error in testing condition for breakpoint 12:\n";
        assert_eq!(gdb_error(text), Some((12, "\n")));
        let text = "Error in testing condition for breakpoint 3.1:\nDivision by zero\n";
        assert_eq!(gdb_error(text), Some((3, "\nDivision by zero\n")));
        assert_eq!(
            gdb_error("Error in testing condition for breakpoint x:"),
            None
        );
    }
}
