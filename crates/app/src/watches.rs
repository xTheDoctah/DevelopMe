//! Le espressioni osservate di un progetto: il pannello Debug ne mostra il valore a ogni stop.

use gpui::{Context, EventEmitter};

use crate::{settings::Settings, workspace::Workspace};

#[derive(Default)]
pub struct Watches {
    found: Vec<String>,
}

/// L'utente ne ha aggiunta o tolta una.
pub struct WatchesEdited;

impl EventEmitter<WatchesEdited> for Watches {}

impl Watches {
    /// Nell'ordine in cui sono state aggiunte, ognuna una volta sola.
    pub fn all(&self) -> &[String] {
        &self.found
    }

    pub fn add(&mut self, expression: &str, cx: &mut Context<Self>) {
        let count = self.found.len();
        self.push(expression);
        if self.found.len() > count {
            cx.emit(WatchesEdited);
            cx.notify();
        }
    }

    pub fn remove(&mut self, expression: &str, cx: &mut Context<Self>) {
        self.found.retain(|found| found != expression);
        cx.emit(WatchesEdited);
        cx.notify();
    }

    fn push(&mut self, expression: &str) {
        let expression = expression.trim();
        if !expression.is_empty() && !self.found.iter().any(|found| found == expression) {
            self.found.push(expression.to_owned());
        }
    }

    fn replace(&mut self, found: Vec<String>, cx: &mut Context<Self>) {
        self.found.clear();
        // Il file si può scrivere a mano.
        for expression in found {
            self.push(&expression);
        }
        cx.notify();
    }
}

impl Workspace {
    /// Da chiamare quando si apre o si chiude un progetto.
    pub fn load_watches(&mut self, cx: &mut Context<Self>) {
        let found = match self.project(cx) {
            Some(root) => cx.global::<Settings>().watches(&root),
            None => Ok(Vec::new()),
        };
        let found = found.unwrap_or_else(|error| {
            self.show(
                format!("Espressioni osservate non caricate: {error}"),
                true,
                cx,
            );
            Vec::new()
        });
        let watches = self.debugger.read(cx).watches().clone();
        watches.update(cx, |watches, cx| watches.replace(found, cx));
    }

    /// Senza un progetto valgono solo finché l'editor è aperto.
    pub fn save_watches(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project(cx) else {
            return;
        };
        let watches = self.debugger.read(cx).watches().read(cx);
        let saved = cx.global::<Settings>().save_watches(&root, watches.all());
        if let Err(error) = saved {
            self.show(
                format!("Espressioni osservate non salvate: {error}"),
                true,
                cx,
            );
        }
    }
}
