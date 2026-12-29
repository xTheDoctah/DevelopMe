//! Condizioni, espressioni osservate e valori modificati, con gdb e debugpy.

use super::*;
use crate::debug_tests::values::{set_condition, watch};

const C: &str = r#"#include <stdio.h>
#include <unistd.h>
struct punto { int x; int y; };
int main(void) {
  int tot = 0;
  struct punto p = {1, 2};
  for (int i = 0; i < 10; i++) {
    tot += i;
  }
  printf("tot=%d x=%d\n", tot, p.x);
  return 0;
}
"#;

const PYTHON: &str = "class Punto:
    def __init__(self):
        self.x = 1
def main():
    tot = 0
    p = Punto()
    for i in range(10):
        tot += i
    print(f'tot={tot} x={p.x}')
main()
";

const JAVASCRIPT: &str = "const punto = () => ({ x: 1 });
function main() {
  let tot = 0;
  const p = punto();
  for (let i = 0; i < 10; i++) {
    tot += i;
  }
  console.log(`tot=${tot} x=${p.x}`);
}
main();
";

const JAVA: &str = "class Prova {
  static class Punto { int x = 1; int y = 2; }
  public static void main(String[] args) {
    int tot = 0;
    Punto p = new Punto();
    for (int i = 0; i < 10; i++) {
      tot += i;
    }
    System.out.println(\"tot=\" + tot + \" x=\" + p.x);
  }
}
";

/// Cambia il valore di una riga come fa il menu.
fn assign(real: &Real, row: &str, value: &str, cx: &mut VisualTestContext) {
    real.workspace.update(cx, |workspace, cx| {
        workspace.debugger.update(cx, |debugger, cx| {
            let found = debugger.rows().iter().find(|found| found.name == row);
            let assignment = debugger.assignment(found.unwrap().id).unwrap();
            debugger.assign(&assignment, value, cx);
        })
    });
}

/// Le righe, da 0, di `tot += i` e della stampa.
fn exercise(real: &Real, [inside, print]: [usize; 2], cx: &mut VisualTestContext) {
    let workspace = &real.workspace;
    set_condition(workspace, &real.path, inside, "i == 3", cx);
    toggle(workspace, &real.path, print, cx);
    press("run.debug", cx);
    watch("tot + 1", cx);
    watch("p.x", cx);
    watch("non_esiste", cx);
    real.wait_stop(inside, cx);
    // 0 + 1 + 2: non si è fermato prima.
    for row in ["i=3", "tot=3", "tot + 1=4", "p.x=1"] {
        real.wait_row(row, cx);
    }
    wait(cx, "errore leggibile", |cx| {
        let rows = rows(workspace, cx);
        let row = rows.iter().find(|row| row.starts_with("non_esiste="));
        row.is_some_and(|row| row.len() > 12 && !row.contains("Traceback"))
    });

    assign(real, "tot", "due parole", cx);
    wait(cx, "rifiuto", |cx| {
        message(workspace, cx).contains("«tot» non è cambiata")
    });
    eprintln!("{}", message(workspace, cx));
    real.wait_row("tot=3", cx);
    assign(real, "tot", "1000", cx);
    for row in ["tot=1000", "tot + 1=1001"] {
        real.wait_row(row, cx);
    }
    // Un'espressione osservata.
    assign(real, "p.x", "77", cx);
    real.wait_row("p.x=77", cx);

    // La condizione non torna vera: si arriva alla stampa.
    press("run.resume", cx);
    real.wait_stop(print, cx);
    // 1000 + 3 + 4 + ... + 9.
    real.wait_row("tot=1042", cx);
    press("run.resume", cx);
    let output = finish(real, cx);
    assert!(output.contains("tot=1042 x=77"), "{output}");
}

/// Con una condizione sbagliata lo si viene a sapere, e il breakpoint lo mostra.
fn told(real: &Real, line: usize, condition: &str, error: &str, cx: &mut VisualTestContext) {
    let workspace = &real.workspace;
    set_condition(workspace, &real.path, line, condition, cx);
    press("run.debug", cx);
    let heading = format!("Condizione sbagliata in {}", file_name(&real.path));
    wait(cx, condition, |cx| {
        let output = output(workspace, cx);
        let ended = state(workspace, cx) == State::Idle;
        assert!(!ended || output.contains(&heading), "{condition}: {output}");
        output.contains(&heading) && output.contains(error)
    });
    if state(workspace, cx) != State::Idle {
        press("run.stop", cx);
    }
    wait(cx, "fine", |cx| state(workspace, cx) == State::Idle);
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

#[gpui::test]
#[ignore = "serve gdb 14 o successivo e un compilatore C"]
fn native_conditions_watches_and_changes(cx: &mut TestAppContext) {
    let (real, cx) = Real::new("prova.c", C, run::NATIVE, compile, cx);
    exercise(&real, [7, 9], cx);
}

#[gpui::test]
#[ignore = "serve un ambiente virtuale con debugpy"]
fn python_conditions_watches_and_changes(cx: &mut TestAppContext) {
    let (real, cx) = Real::new("prova.py", PYTHON, run::PYTHON, link, cx);
    exercise(&real, [7, 8], cx);
}

/// Tutto passa dalle sessioni figlie.
#[gpui::test]
#[ignore = "servono Node e js-debug"]
fn node_conditions_watches_and_changes(cx: &mut TestAppContext) {
    let (real, cx) = node::project(&[("prova.js", JAVASCRIPT)], "prova.js", cx);
    exercise(&real, [5, 7], cx);
}

#[gpui::test]
#[ignore = "servono Node e js-debug"]
fn wrong_node_conditions_are_reported(cx: &mut TestAppContext) {
    let (real, cx) = node::project(&[("prova.js", JAVASCRIPT)], "prova.js", cx);
    told(&real, 5, "i ==", "Unexpected token", cx);
    told(&real, 5, "nonce == 1", "nonce is not defined", cx);
}

#[gpui::test]
#[ignore = "serve un JDK 11 o successivo"]
fn java_conditions_watches_and_changes(cx: &mut TestAppContext) {
    let (real, cx) = Real::new("Prova.java", JAVA, run::JAVA, |_| {}, cx);
    exercise(&real, [6, 8], cx);
}

#[gpui::test]
#[ignore = "serve un JDK 11 o successivo"]
fn wrong_java_conditions_are_reported(cx: &mut TestAppContext) {
    let (real, cx) = Real::new("Prova.java", JAVA, run::JAVA, |_| {}, cx);
    told(&real, 6, "i ==", "incompleta", cx);
    told(&real, 6, "i", "vero o falso", cx);
    told(&real, 6, "nonce == 1", "«nonce» non esiste qui", cx);
    // Fallisce calcolandola: si ferma, e il breakpoint lo mostra.
    set_condition(&real.workspace, &real.path, 6, "1 / (i - i) == 0", cx);
    press("run.debug", cx);
    real.wait_stop(6, cx);
    real.wait_row("i=0", cx);
    let problem = real.workspace.read_with(cx, |workspace, cx| {
        let debugger = workspace.debugger.read(cx);
        let all = debugger.breakpoints().read(cx).of(&real.path).to_vec();
        debugger.session().unwrap().problems(&real.path, &all)
    });
    assert_eq!(problem, [Some("divisione per zero".to_owned())]);
    press("run.stop", cx);
}

#[gpui::test]
#[ignore = "serve gdb 14 o successivo e un compilatore C"]
fn wrong_native_conditions_are_reported(cx: &mut TestAppContext) {
    let (real, cx) = Real::new("prova.c", C, run::NATIVE, compile, cx);
    for _ in 0..10 {
        told(&real, 7, "i ==", "syntax error", cx);
        told(&real, 7, "nonce == 1", "No symbol \"nonce\"", cx);
    }
    told(&real, 7, "1 / (i - i)", "Division by zero", cx);

    // Una che cambia il programma si calcola una volta sola.
    set_condition(&real.workspace, &real.path, 7, "(tot += 100) > 150", cx);
    press("run.debug", cx);
    real.wait_stop(7, cx);
    real.wait_row("tot=200", cx);
    real.wait_row("i=1", cx);
    let output = output(&real.workspace, cx);
    assert!(!output.contains("Condizione sbagliata"), "{output}");
    press("run.stop", cx);
}

#[gpui::test]
#[ignore = "serve un ambiente virtuale con debugpy"]
fn wrong_python_conditions_are_reported(cx: &mut TestAppContext) {
    let (real, cx) = Real::new("prova.py", PYTHON, run::PYTHON, link, cx);
    told(&real, 7, "i ==", "SyntaxError", cx);
    told(&real, 7, "nonce == 1", "NameError: name 'nonce'", cx);
    told(&real, 7, "1 / (i - i)", "ZeroDivisionError", cx);
}
