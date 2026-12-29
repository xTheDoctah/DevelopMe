//! I menu e le domande del debug: breakpoint, valori delle variabili, espressioni osservate.

use std::path::{Path, PathBuf};

use gpui::{Context, Div, Window, prelude::*};

use crate::{
    commands::{
        BreakpointAction, BreakpointCommand, BreakpointMenu, CopyText, EditBreakpointCondition,
        EditVariable, ToggleBreakpoint, VariableMenu, WatchExpression,
    },
    context_menu::MenuItem,
    workspace::Workspace,
};

impl Workspace {
    pub fn debug_menu_actions(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(Self::breakpoint_menu))
            .on_action(cx.listener(Self::breakpoint_command))
            .on_action(cx.listener(Self::edit_breakpoint_condition))
            .on_action(cx.listener(Self::variable_menu))
            .on_action(cx.listener(Self::edit_variable))
            .on_action(cx.listener(|this, action: &WatchExpression, _, cx| {
                let watches = this.debugger.read(cx).watches().clone();
                watches.update(cx, |watches, cx| match action.watched {
                    true => watches.add(&action.expression, cx),
                    false => watches.remove(&action.expression, cx),
                });
            }))
    }

    // --- Breakpoint ---

    fn breakpoint_menu(&mut self, menu: &BreakpointMenu, _: &mut Window, cx: &mut Context<Self>) {
        let found = self.breakpoints.read(cx).of(&menu.path).iter();
        let found = found.clone().find(|found| found.line == menu.line);
        let command = |action| BreakpointCommand {
            action,
            path: menu.path.clone(),
            line: menu.line,
        };
        let condition = |title: &str| {
            let command = command(BreakpointAction::Condition);
            MenuItem::new("breakpoint-condition", title.to_owned(), command)
        };
        let items = match found {
            Some(found) => vec![
                condition(match found.condition {
                    Some(_) => "Modifica la condizione…",
                    None => "Aggiungi una condizione…",
                }),
                MenuItem::new(
                    "breakpoint-enabled",
                    if found.enabled { "Disattiva" } else { "Attiva" },
                    command(BreakpointAction::ToggleEnabled),
                ),
                None,
                MenuItem::new(
                    "breakpoint-toggle",
                    "Togli il breakpoint",
                    command(BreakpointAction::Toggle),
                ),
            ],
            None => vec![
                MenuItem::new(
                    "breakpoint-toggle",
                    "Metti un breakpoint",
                    command(BreakpointAction::Toggle),
                ),
                condition("Breakpoint con condizione…"),
            ],
        };
        self.show_context_menu(menu.position, items, cx);
    }

    fn breakpoint_command(
        &mut self,
        command: &BreakpointCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (path, line) = (&command.path, command.line);
        match command.action {
            BreakpointAction::Toggle => {
                (self.breakpoints).update(cx, |found, cx| found.toggle(path, line, cx))
            }
            BreakpointAction::ToggleEnabled => {
                (self.breakpoints).update(cx, |found, cx| found.toggle_enabled(path, line, cx))
            }
            BreakpointAction::Condition => self.ask_condition(path.clone(), line, window, cx),
            BreakpointAction::Go => self.reveal(path, line, window, cx),
        }
    }

    /// Sulla riga del cursore.
    fn edit_breakpoint_condition(
        &mut self,
        _: &EditBreakpointCondition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let document = &self.editor().read(cx).document;
        let line = document.line_of(document.selection().head);
        match document.path().map(Path::to_owned) {
            Some(path) => self.ask_condition(path, line, window, cx),
            None => self.refuse_breakpoint(&ToggleBreakpoint, window, cx),
        }
    }

    fn ask_condition(
        &mut self,
        path: PathBuf,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self.breakpoints.read(cx).of(&path).iter();
        let found = found.clone().find(|found| found.line == line);
        let (exists, old) = (
            found.is_some(),
            found.and_then(|found| found.condition.clone()),
        );
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let title = format!(
            "Fermati in {name}:{} solo se è vera questa condizione (vuota: sempre)",
            line + 1
        );
        let old = old.unwrap_or_default();
        self.ask_expression(title, &old, window, cx, move |this, condition, _, cx| {
            if exists || !condition.trim().is_empty() {
                (this.breakpoints).update(cx, |found, cx| {
                    found.set_condition(&path, line, condition, cx)
                });
            }
        });
    }

    /// Come [`Workspace::ask`], per del codice da riscrivere per intero.
    fn ask_expression(
        &mut self,
        title: String,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &str, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.ask(title, false, text, window, cx, then);
        if let Some((prompt, _)) = &self.prompt {
            prompt.update(cx, |prompt, cx| prompt.select_all(cx));
        }
    }

    // --- Variabili ---

    fn variable_menu(&mut self, menu: &VariableMenu, _: &mut Window, cx: &mut Context<Self>) {
        let debugger = self.debugger.read(cx);
        let Some(row) = debugger.rows().iter().find(|row| row.id == menu.row) else {
            return;
        };
        let watch = |expression: &str, watched| WatchExpression {
            expression: expression.to_owned(),
            watched,
        };
        let text = row.value.clone();
        let mut items = vec![
            MenuItem::new(
                "variable-edit",
                "Modifica il valore…",
                EditVariable { row: menu.row },
            )
            .map(|item| item.enabled(debugger.assignment(menu.row).is_some())),
            MenuItem::new(
                "variable-copy",
                "Copia il valore",
                CopyText { text: text.clone() },
            )
            .map(|item| item.enabled(!text.is_empty())),
        ];
        // Il nome di una variabile locale è già la sua espressione.
        let local = (row.depth == 1).then_some(&row.name);
        if row.watched {
            let action = watch(&row.name, false);
            items.push(MenuItem::new(
                "variable-unwatch",
                "Non osservare più",
                action,
            ));
        } else if row.is_evaluated() {
            items.push(MenuItem::new(
                "variable-watch",
                "Osserva",
                watch(&row.name, true),
            ));
        } else if let Some(expression) = row.expression.as_ref().or(local)
            && !expression.is_empty()
        {
            let action = watch(expression, true);
            items.push(MenuItem::new("variable-watch", "Osserva", action));
        }
        self.show_context_menu(menu.position, items, cx);
    }

    fn edit_variable(
        &mut self,
        action: &EditVariable,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(assignment) = self.debugger.read(cx).assignment(action.row) else {
            return;
        };
        let title = format!("Nuovo valore di «{}»", assignment.name);
        let value = assignment.value.clone();
        self.ask_expression(title, &value, window, cx, move |this, value, _, cx| {
            (this.debugger).update(cx, |debugger, cx| debugger.assign(&assignment, value, cx));
        });
    }
}
