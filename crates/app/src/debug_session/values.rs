//! Le espressioni osservate e la modifica dei valori, mentre il programma è fermo.

use std::ops::Range;

use gpui::{Context, Entity};
use serde_json::{Value, json};

use super::{DebugEvent, Debugger, JS_DEBUG, LONGEST_VALUE, Row, Session, State};
use crate::{breakpoints::Breakpoints, watches::Watches};

/// Un valore da cambiare, finché il programma non riparte.
pub struct Assignment {
    session: u64,
    stop: u64,
    pub name: String,
    /// Quello di adesso. Vuoto se è troppo lungo per riscriverlo.
    pub value: String,
    command: &'static str,
    arguments: Value,
}

/// Un valore appena cambiato. V8 fotografa le variabili di una funzione quando si ferma: js-debug
/// le cambia davvero, ma continua a elencarle con il valore di prima.
pub struct Changed {
    frame: i64,
    expression: String,
    /// La risposta dell'adapter, con il valore nuovo.
    body: Value,
}

pub fn is_read_only(variable: &Value) -> bool {
    let attributes = variable["presentationHint"]["attributes"].as_array();
    attributes.is_some_and(|all| all.iter().any(|attribute| attribute == "readOnly"))
}

/// Un'espressione osservata senza valore: non c'è ancora, o il programma non è fermo.
fn resting(id: u64, expression: &str) -> Row {
    Row {
        id,
        depth: 0,
        name: expression.to_owned(),
        value: String::new(),
        kind: String::new(),
        reference: 0,
        count: 0,
        open: false,
        loading: false,
        failed: false,
        evaluated: false,
        watched: true,
        expression: Some(expression.to_owned()),
        read_only: false,
    }
}

impl Session {
    /// La richiesta che cambia questa riga, e i suoi argomenti senza il valore. Il protocollo
    /// preferisce `setExpression` se la variabile ha un'espressione che la indica.
    fn change(&self, index: usize) -> Option<(&'static str, Value)> {
        let row = &self.rows[index];
        if row.read_only || row.evaluated || row.failed {
            return None;
        }
        if self.capabilities["supportsSetExpression"] == true
            && let Some(expression) = &row.expression
        {
            let frame = self.frames.get(self.frame?)?.id;
            let arguments = json!({ "expression": expression, "frameId": frame });
            return Some(("setExpression", arguments));
        }
        // Gli scope e le espressioni osservate non stanno dentro nulla.
        let depth = row.depth.checked_sub(1)?;
        if self.capabilities["supportsSetVariable"] != true || row.name.is_empty() {
            return None;
        }
        let container = self.rows[..index].iter().rfind(|row| row.depth == depth)?;
        let arguments = json!({
            "variablesReference": container.reference,
            "name": row.name,
        });
        Some(("setVariable", arguments))
    }

    /// Corregge le righe appena aggiunte sotto uno scope. Il nome vale per lo scope più interno,
    /// che è il primo.
    pub(super) fn refresh_changed(&mut self, added: Range<usize>) {
        let frame = self.frame.and_then(|index| self.frames.get(index));
        let Some(frame) = frame.map(|frame| frame.id) else {
            return;
        };
        for index in added {
            let Some(expression) = self.rows[index].expression.clone() else {
                continue;
            };
            let same = |row: &Row| row.depth == 1 && row.expression.as_ref() == Some(&expression);
            let changed = (self.changed.iter())
                .rfind(|changed| changed.frame == frame && changed.expression == expression);
            let first = !self.rows[..index].iter().any(same);
            if let Some(body) = changed
                .filter(|_| first)
                .map(|changed| changed.body.clone())
            {
                let name = self.rows[index].name.clone();
                let value = body["value"].as_str().unwrap_or_default();
                self.rows[index] = Row {
                    expression: Some(expression),
                    ..self.row(1, &name, value, &body)
                };
            }
        }
    }
}

impl Debugger {
    pub fn breakpoints(&self) -> &Entity<Breakpoints> {
        &self.breakpoints
    }

    pub fn watches(&self) -> &Entity<Watches> {
        &self.watches
    }

    /// Ciò che si vede nel frame scelto. Senza, le sole espressioni osservate.
    pub fn rows(&self) -> &[Row] {
        match &self.session {
            Some(session) if session.frame.is_some() => &session.rows,
            _ => &self.resting,
        }
    }

    /// Allinea le righe alle espressioni osservate e calcola quelle nuove.
    pub(super) fn watches_changed(&mut self, cx: &mut Context<Self>) {
        let all = self.watches.read(cx).all().to_vec();
        let rows = all.iter().zip(0..);
        self.resting = rows
            .map(|(expression, id)| resting(id, expression))
            .collect();
        cx.notify();
        let Some(session) = (self.session.as_mut()).filter(|session| session.frame.is_some())
        else {
            return;
        };
        // Con chi non lo è più se ne va anche ciò che contiene.
        let mut kept = true;
        session.rows.retain(|row| {
            if row.depth == 0 {
                kept = !row.watched || all.contains(&row.name);
            }
            kept
        });
        let mut wanted = Vec::new();
        for expression in all {
            let watched = |row: &Row| row.watched || row.depth > 0;
            let end = session.rows.iter().take_while(|row| watched(row)).count();
            if session.rows[..end]
                .iter()
                .any(|row| row.watched && row.name == expression)
            {
                continue;
            }
            session.last_row += 1;
            let row = resting(session.last_row, &expression);
            wanted.push((row.id, expression));
            session.rows.insert(end, row);
        }
        for (row, expression) in wanted {
            self.evaluate_watch(row, expression);
        }
    }

    fn evaluate_watch(&mut self, id: u64, expression: String) {
        let Some(session) = &self.session else {
            return;
        };
        let frame = session.frame.and_then(|index| session.frames.get(index));
        let Some(frame) = frame else {
            return;
        };
        let view = session.view;
        let arguments = json!({
            "expression": expression,
            "frameId": frame.id,
            "context": "watch",
        });
        self.ask_stopped("evaluate", arguments, move |this, answer, cx| {
            let Some(session) = this.session_at(view) else {
                return;
            };
            // Intanto può essere stata tolta.
            let Some(index) = session.position(id) else {
                return;
            };
            let (body, failed) = match answer {
                Ok(body) => (body, false),
                Err(error) => (json!({ "result": error }), true),
            };
            let value = body["result"].as_str().unwrap_or_default();
            let row = session.row(0, &expression, value, &body);
            session.rows[index] = Row {
                id,
                failed,
                watched: true,
                expression: Some(expression),
                ..row
            };
            let open = session.open.contains(&session.path_of(index));
            if open {
                this.open_row(id, cx);
            }
            cx.notify();
        });
    }

    /// `None` se questa riga non si può cambiare.
    pub fn assignment(&self, row: u64) -> Option<Assignment> {
        let session = self.session.as_ref()?;
        if session.state != State::Stopped {
            return None;
        }
        let index = session.position(row)?;
        let (command, arguments) = session.change(index)?;
        let row = &session.rows[index];
        let whole = Some(&row.value).filter(|value| value.chars().count() <= LONGEST_VALUE);
        Some(Assignment {
            session: session.id,
            stop: session.stop,
            name: row.name.clone(),
            value: whole.cloned().unwrap_or_default(),
            command,
            arguments,
        })
    }

    /// Cambia un valore, poi rilegge ciò che può essere cambiato con lui.
    pub fn assign(&mut self, assignment: &Assignment, value: &str, cx: &mut Context<Self>) {
        let value = value.trim();
        let name = assignment.name.clone();
        let refuse = |why: &str| DebugEvent::Refused(format!("«{name}» non è cambiata: {why}"));
        let current = self.session.as_ref().is_some_and(|session| {
            (session.id, session.stop) == (assignment.session, assignment.stop)
        });
        if !current {
            cx.emit(refuse("il programma non è più fermo lì"));
            return;
        }
        if value.is_empty() {
            cx.emit(refuse("manca il valore"));
            return;
        }
        let mut arguments = assignment.arguments.clone();
        arguments["value"] = value.into();
        let name = assignment.name.clone();
        let expression = arguments["expression"].as_str().map(str::to_owned);
        let frame = arguments["frameId"].as_i64();
        self.ask_stopped(assignment.command, arguments, move |this, answer, cx| {
            match answer {
                Ok(body) => {
                    if let Some(session) = &mut this.session
                        && session.adapter.starts_with(JS_DEBUG)
                        && let (Some(frame), Some(expression)) = (frame, expression)
                    {
                        session.changed.push(Changed {
                            frame,
                            expression,
                            body,
                        });
                    }
                    // Anche altre variabili possono indicare la stessa cosa.
                    this.load_values(cx)
                }
                Err(error) => {
                    let text = format!("«{name}» non è cambiata: {error}");
                    cx.emit(DebugEvent::Refused(text));
                }
            }
        });
    }
}
