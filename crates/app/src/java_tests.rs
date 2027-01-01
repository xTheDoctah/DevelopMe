//! Il debug di Java con una JVM vera, parlando con l'adapter interno come fa la sessione.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

use async_channel::Receiver;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{
    dap::{self, Answer, Client, Incoming, Received},
    debug_adapter,
    run::{self, DebugConfiguration, RunConfiguration},
    sdk::Sdks,
};

const PATIENCE: Duration = Duration::from_secs(120);

struct Project {
    _folder: TempDir,
    root: PathBuf,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap().join("a b");
        for (name, text) in files {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        Self {
            _folder: folder,
            root,
        }
    }

    fn run(&self, program: &str, arguments: &[&str]) {
        let mut command = Command::new(program);
        let status = command.current_dir(&self.root).args(arguments).status();
        assert!(status.unwrap().success());
    }

    fn start(&self, program: &str, classpath: &[&str]) -> Session {
        self.start_with(program, classpath, &[])
    }

    fn start_with(&self, program: &str, classpath: &[&str], folders: &[PathBuf]) -> Session {
        let configuration = RunConfiguration {
            environment: [("NOME".to_owned(), "mondo".to_owned())].into(),
            debug: Some(DebugConfiguration {
                adapter: run::JAVA.into(),
                program: program.into(),
                arguments: vec!["due parole".into()],
                classpath: classpath.iter().map(|&entry| entry.into()).collect(),
                ..DebugConfiguration::default()
            }),
            ..RunConfiguration::default()
        };
        Session::start(&self.root, &configuration, folders)
    }
}

/// Avvia `configuration` e controlla che si fermi alla riga di `source` che contiene `mark`. Maven e
/// Gradle si cercano anche nelle cartelle di `FUCINA_MAVEN` e `FUCINA_GRADLE`.
pub fn stops_at(root: &Path, configuration: &RunConfiguration, source: &Path, mark: &str) {
    let tools = ["FUCINA_MAVEN", "FUCINA_GRADLE"].map(std::env::var_os);
    let tools: Vec<PathBuf> = tools.into_iter().flatten().map(PathBuf::from).collect();
    let mut session = Session::start(root, configuration, &tools);
    let line = line_of(&fs::read_to_string(source).unwrap(), mark);
    session.breakpoints(source, &[(line, "")]);
    session.go();
    let (reason, _, found) = session.stopped();
    assert_eq!((reason.as_str(), found), ("breakpoint", line));
    session.close();
}

struct Session {
    client: Client,
    incoming: Receiver<Incoming>,
    events: Vec<(String, Value)>,
    output: String,
    launched: Option<Receiver<Answer>>,
}

impl Session {
    fn start(root: &Path, configuration: &RunConfiguration, folders: &[PathBuf]) -> Self {
        let found = debug_adapter::find(root, configuration, &Sdks::system(), folders);
        let found = found.unwrap();
        let (client, incoming) = Client::open(&found.link).unwrap();
        let mut session = Self {
            client,
            incoming,
            events: Vec::new(),
            output: String::new(),
            launched: None,
        };
        session.ask("initialize", json!({}));
        session.launched = Some(session.client.request("launch", found.launch));
        session.wait("initialized");
        session
    }

    fn pump<T>(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(found) = done(self) {
                return found;
            }
            let (events, output) = (&self.events, &self.output);
            assert!(start.elapsed() < PATIENCE, "{what}: {events:?} {output}");
            match self.incoming.try_recv() {
                Ok(Incoming::Message(message)) => match self.client.received(message) {
                    Some(Received::Event { name, body }) if name == "output" => {
                        self.output += body["output"].as_str().unwrap();
                    }
                    Some(Received::Event { name, body }) => self.events.push((name, body)),
                    Some(other) => panic!("{other:?}"),
                    None => {}
                },
                Ok(Incoming::Closed(reason)) => panic!("{what}: chiuso {reason} {output}"),
                Err(_) => thread::sleep(Duration::from_millis(2)),
            }
        }
    }

    fn wait(&mut self, wanted: &str) -> Value {
        self.pump(wanted, |this| {
            let index = this.events.iter().position(|(name, _)| name == wanted)?;
            Some(this.events.remove(index).1)
        })
    }

    fn try_ask(&mut self, command: &str, arguments: Value) -> Answer {
        let answer = self.client.request(command, arguments);
        self.pump(command, |_| answer.try_recv().ok())
    }

    fn ask(&mut self, command: &str, arguments: Value) -> Value {
        let answer = self.try_ask(command, arguments);
        answer.unwrap_or_else(|error| panic!("{command}: {error}"))
    }

    /// Righe da 1, con la condizione se non è vuota.
    fn breakpoints(&mut self, path: &Path, lines: &[(i64, &str)]) -> Vec<Value> {
        let wanted: Vec<_> = (lines.iter())
            .map(|(line, condition)| match *condition {
                "" => json!({ "line": line }),
                condition => json!({"line": line, "condition": condition}),
            })
            .collect();
        let arguments = json!({"source": {"path": path}, "breakpoints": wanted});
        let body = self.ask("setBreakpoints", arguments);
        body["breakpoints"].as_array().unwrap().clone()
    }

    fn go(&mut self) {
        self.ask("setExceptionBreakpoints", json!({"filters": ["uncaught"]}));
        self.ask("configurationDone", Value::Null);
        let launched = self.launched.take().unwrap();
        let answer = self.pump("launch", |_| launched.try_recv().ok());
        answer.unwrap_or_else(|error| panic!("{error} {}", self.output));
    }

    /// Il motivo, il thread e la prima riga con un sorgente, come fa l'interfaccia.
    fn stopped(&mut self) -> (String, i64, i64) {
        let body = self.wait("stopped");
        let thread = body["threadId"].as_i64().unwrap();
        let line = self.stack(thread).iter().find_map(|frame| {
            frame["source"]["path"].as_str()?;
            frame["line"].as_i64()
        });
        let reason = body["reason"].as_str().unwrap().to_owned();
        (reason, thread, line.unwrap_or(0))
    }

    fn stack(&mut self, thread: i64) -> Vec<Value> {
        let arguments = json!({"threadId": thread, "startFrame": 0, "levels": 201});
        let body = self.ask("stackTrace", arguments);
        body["stackFrames"].as_array().unwrap().clone()
    }

    fn resume(&mut self, command: &str, thread: i64) {
        self.ask(command, json!({ "threadId": thread }));
    }

    fn children(&mut self, reference: &Value) -> Vec<Value> {
        let body = self.ask("variables", json!({ "variablesReference": reference }));
        body["variables"].as_array().unwrap().clone()
    }

    /// Lo scope con questo numero, nel frame più interno.
    fn scope(&mut self, thread: i64, index: usize) -> Value {
        let frame = self.stack(thread)[0]["id"].clone();
        let scopes = self.ask("scopes", json!({ "frameId": frame }));
        scopes["scopes"][index]["variablesReference"].clone()
    }

    fn evaluate(&mut self, thread: i64, expression: &str) -> Result<String, String> {
        let frame = self.stack(thread)[0]["id"].clone();
        let arguments = json!({"expression": expression, "frameId": frame});
        let body = self.try_ask("evaluate", arguments)?;
        Ok(body["result"].as_str().unwrap().to_owned())
    }

    /// Aspetta che l'adapter abbia tolto ciò che ha creato.
    fn close(self) {
        drop(self);
        dap::wait_closed();
    }

    fn finish(mut self) -> String {
        self.wait("terminated");
        let code = self.events.iter().find(|(name, _)| name == "exited");
        let code = code.map(|(_, body)| body["exitCode"].clone());
        let found = format!("{}|{}", self.output, code.unwrap_or_default());
        self.close();
        found
    }
}

fn texts(variables: &[Value]) -> Vec<String> {
    let text = |variable: &Value| {
        let part = |name: &str| variable[name].as_str().unwrap().to_owned();
        format!("{}={}", part("name"), part("value"))
    };
    variables.iter().map(text).collect()
}

fn alive(id: libc::pid_t) -> bool {
    // SAFETY: il segnale 0 controlla solo se il processo esiste.
    unsafe { libc::kill(id, 0) == 0 }
}

/// Il numero della riga che contiene `mark`, da 1.
fn line_of(code: &str, mark: &str) -> i64 {
    let found = code.lines().position(|line| line.contains(mark));
    found.unwrap_or_else(|| panic!("manca {mark}")) as i64 + 1
}

const VALUES: &str = r#"package it.prova;
import java.util.*;
import java.util.concurrent.*;
public class Valori {
  static int contatore = 3;
  static final String NOME = "statico";
  enum Colore { ROSSO, VERDE { } }
  static class Base { protected long eredità = 7; }
  static class Persona extends Base {
    String nome; int età; Persona amico; double[] voti = {1.5, 2};
    Persona(String nome, int età) { this.nome = nome; this.età = età; }
    void saluta(String chi) {
      String testo = chi + " " + nome;
      System.out.println(testo); // SALUTA
    }
  }
  public static void main(String[] args) {
    Persona ada = new Persona("Ada", 36);
    ada.amico = new Persona("Bob", 1);
    int[] numeri = {1, 2, 3};
    int[][] griglia = {{1}, {2, 3}};
    char lettera = 'è';
    Integer scatola = 42;
    Object niente = null;
    Colore colore = Colore.VERDE;
    String lunga = "riga\n\"è\"";
    String immensa = "x".repeat(70_000_000);
    List<Object> lista = new ArrayList<>(List.of("a", 2));
    List<Integer> fissa = List.of(1);
    List<Integer> tanta = List.of(1, 2, 3);
    List<Integer> collegata = new LinkedList<>(tanta);
    Deque<Integer> coda = new ArrayDeque<>(tanta); coda.addFirst(0);
    Map<String, Integer> mappa = new HashMap<>(Map.of("uno", 1));
    Map<String, Integer> ordinata = new LinkedHashMap<>(); ordinata.put("z", 1); ordinata.put("a", 2);
    Map<Integer, String> albero = new TreeMap<>(Map.of(3, "c", 1, "a", 2, "b"));
    Map<String, Integer> insieme = new ConcurrentHashMap<>(Map.of("k", 9));
    Set<Integer> unici = Collections.unmodifiableSet(new TreeSet<>(Set.of(5, 4)));
    List<Integer> enorme = new ArrayList<>(); for (int i = 0; i < 5000; i++) enorme.add(i);
    RuntimeException errore = new IllegalStateException("guasto");
    Runnable lambda = () -> {
      int dentro = numeri[1];
      System.out.println(dentro + ada.nome); // LAMBDA
    };
    lambda.run(); // PRIMA
    new Object() {
      int campo = 5;
      void fai() {
        System.out.println(campo + numeri.length); // ANONIMA
      }
    }.fai();
    ada.saluta("ciao");
    contatore++;
  }
}
"#;

#[test]
#[ignore = "serve un JDK 11 o successivo"]
fn values_are_shown_evaluated_and_changed() {
    let project = Project::new(&[("src/it/prova/Valori.java", VALUES)]);
    let path = project.root.join("src/it/prova/Valori.java");
    let mut session = project.start("src/it/prova/Valori.java", &[]);
    let line = |mark| line_of(VALUES, mark);
    let marks = ["// PRIMA", "// LAMBDA", "// ANONIMA", "// SALUTA"];
    let mut lines: Vec<_> = marks.iter().map(|&mark| (line(mark), "")).collect();
    lines.push((2, ""));
    let placed = session.breakpoints(&path, &lines);
    assert!(placed.iter().all(|point| point["verified"] == false));
    session.go();

    let (reason, thread, stop) = session.stopped();
    assert_eq!((reason.as_str(), stop), ("breakpoint", line("// PRIMA")));
    // La classe anonima e quella interna non sono ancora caricate, o hanno righe proprie.
    let changed: Vec<_> = (session.events.iter())
        .filter(|(name, _)| name == "breakpoint")
        .map(|(_, body)| body["breakpoint"].clone())
        .collect();
    let of = |wanted: i64| {
        let mut found = changed.iter().rev().filter(|point| point["line"] == wanted);
        found.next().unwrap_or_else(|| panic!("{changed:?}"))
    };
    assert_eq!(of(line("// PRIMA"))["verified"], true);
    assert_eq!(of(line("// LAMBDA"))["verified"], true);
    let message = of(2)["message"].as_str().unwrap();
    assert!(message.contains("nessuna istruzione"), "{message}");

    let locals = session.scope(thread, 0);
    let variables = session.children(&locals);
    let shown = texts(&variables);
    for expected in [
        "args=String[1]",
        "numeri=int[3]",
        "griglia=int[2][]",
        "lettera='è'",
        "scatola=42",
        "niente=null",
        "colore=VERDE",
        "lunga=\"riga\\n\\\"è\\\"\"",
        "immensa=(è troppo grande da mostrare)",
        "lista=ArrayList, 2 elementi",
        "fissa=ImmutableCollections.List12, 1 elemento",
        "tanta=ImmutableCollections.ListN, 3 elementi",
        "coda=ArrayDeque, 4 elementi",
        "unici=Collections.UnmodifiableSet, 2 elementi",
        "enorme=ArrayList, 5000 elementi",
        "errore=IllegalStateException: guasto",
        "lambda=lambda di Valori",
    ] {
        let found = shown.iter().any(|found| found.starts_with(expected));
        assert!(found, "{expected}: {shown:?}");
    }
    let inside = |session: &mut Session, name: &str| {
        let variable = variables.iter().find(|variable| variable["name"] == name);
        let children = session.children(&variable.unwrap()["variablesReference"]);
        texts(&children)
    };
    for (name, expected) in [
        ("args", vec!["[0]=\"due parole\""]),
        ("griglia", vec!["[0]=int[1]", "[1]=int[2]"]),
        ("lista", vec!["[0]=\"a\"", "[1]=2"]),
        ("fissa", vec!["[0]=1"]),
        ("collegata", vec!["[0]=1", "[1]=2", "[2]=3"]),
        ("coda", vec!["[0]=0", "[1]=1", "[2]=2", "[3]=3"]),
        ("mappa", vec!["\"uno\"=1"]),
        ("ordinata", vec!["\"z\"=1", "\"a\"=2"]),
        ("albero", vec!["1=\"a\"", "2=\"b\"", "3=\"c\""]),
        ("insieme", vec!["\"k\"=9"]),
        ("unici", vec!["[0]=4", "[1]=5"]),
    ] {
        assert_eq!(inside(&mut session, name), expected, "{name}");
    }
    let ada = inside(&mut session, "ada");
    assert_eq!(ada[..2], ["nome=\"Ada\"", "età=36"]);
    assert!(ada[2].starts_with("amico=Valori.Persona@"), "{ada:?}");
    assert_eq!(ada[3..], ["voti=double[2]", "eredità=7"]);
    // A gruppi, come chiede la sessione per gli elenchi lunghi.
    let many = variables
        .iter()
        .find(|variable| variable["name"] == "enorme")
        .unwrap();
    assert_eq!(many["indexedVariables"], 5000);
    let part = json!({"variablesReference": many["variablesReference"], "start": 4998, "count": 9});
    let part = session.ask("variables", part);
    let part = texts(part["variables"].as_array().unwrap());
    assert_eq!(part, ["[4998]=4998", "[4999]=4999"]);
    let statics = session.scope(thread, 1);
    let shown = texts(&session.children(&statics));
    assert_eq!(shown, ["contatore=3", "NOME=\"statico\""]);

    for (expression, expected) in [
        ("numeri[1] + numeri.length * 10", "32"),
        ("ada.amico.nome", "\"Bob\""),
        ("ada.nome == \"Ada\" && ada.età > 30", "true"),
        ("ada.voti[0] / 2", "0.75"),
        ("ada.eredità", "7"),
        ("scatola + 1", "43"),
        ("contatore + Valori.contatore", "6"),
        ("it.prova.Valori.NOME", "\"statico\""),
        ("Colore.ROSSO == colore", "false"),
        ("niente == null", "true"),
        ("lettera", "'è'"),
        ("Integer.MAX_VALUE", "2147483647"),
        ("args", "String[1]"),
    ] {
        assert_eq!(
            session.evaluate(thread, expression).as_deref(),
            Ok(expected),
            "{expression}"
        );
    }
    for (expression, expected) in [
        ("numeri[3]", "è fuori"),
        ("ignoto", "«ignoto» non esiste qui"),
        ("ada.ignoto", "non ha un campo"),
        ("niente.x", "di null"),
        ("ada.saluta(\"x\")", "chiamate di metodo"),
        ("this", "non c'è this"),
    ] {
        let error = session.evaluate(thread, expression).unwrap_err();
        assert!(error.contains(expected), "{expression}: {error}");
    }

    // Modifiche: il programma deve vederle.
    let set = |session: &mut Session, reference: &Value, name: &str, value: &str| {
        let arguments = json!({"variablesReference": reference, "name": name, "value": value});
        let body = session.try_ask("setVariable", arguments)?;
        Ok::<_, String>(body["value"].as_str().unwrap().to_owned())
    };
    let reference = |name: &str| {
        let found = variables.iter().find(|variable| variable["name"] == name);
        found.unwrap()["variablesReference"].clone()
    };
    let result = set(&mut session, &reference("numeri"), "[1]", "numeri[2] + 7");
    assert_eq!(result.as_deref(), Ok("10"));
    let result = set(&mut session, &reference("ada"), "nome", "\"Zoë \" + 1");
    assert_eq!(result.as_deref(), Ok("\"Zoë 1\""));
    let result = set(&mut session, &locals, "lettera", "'x'");
    assert_eq!(result.as_deref(), Ok("'x'"));
    let result = set(&mut session, &locals, "niente", "null");
    assert_eq!(result.as_deref(), Ok("null"));
    let result = set(&mut session, &statics, "contatore", "10");
    assert_eq!(result.as_deref(), Ok("10"));
    assert_eq!(session.evaluate(thread, "contatore").as_deref(), Ok("10"));
    for (reference, name, value, expected) in [
        (&locals, "lettera", "\"x\"", "non è adatto al tipo char"),
        (&locals, "numeri", "3", "primitivi e le stringhe"),
        (&locals, "manca", "3", "non esiste più"),
        (&reference("lista"), "[0]", "3", "collezione"),
        (
            &reference("ada"),
            "età",
            "3000000000L",
            "non è adatto al tipo int",
        ),
    ] {
        let error = set(&mut session, reference, name, value).unwrap_err();
        assert!(error.contains(expected), "{name}: {error}");
    }

    // Con l'espressione che le indica, comprese quelle date dall'adapter.
    let inside = |session: &mut Session, name: &str, child: &str| {
        let children = session.children(&reference(name));
        let mut found = children.into_iter().filter(|found| found["name"] == child);
        found.next().unwrap()
    };
    let name = inside(&mut session, "ada", "nome")["evaluateName"].clone();
    assert_eq!(name, "ada.nome");
    let vote = inside(&mut session, "ada", "voti")["variablesReference"].clone();
    let vote = session.children(&vote)[1]["evaluateName"].clone();
    assert_eq!(vote, "ada.voti[1]");
    assert_eq!(
        session.evaluate(thread, "ada.voti[1]").as_deref(),
        Ok("2.0")
    );
    let element = inside(&mut session, "lista", "[0]");
    assert_eq!(
        element["presentationHint"]["attributes"],
        json!(["readOnly"])
    );
    assert!(element["evaluateName"].is_null());
    let frame = session.stack(thread)[0]["id"].clone();
    let change = |session: &mut Session, expression: &str, value: &str| {
        let arguments = json!({"expression": expression, "value": value, "frameId": frame});
        let body = session.try_ask("setExpression", arguments)?;
        Ok::<_, String>(body["value"].as_str().unwrap().to_owned())
    };
    for (expression, value, expected) in [
        ("ada.voti[1]", "ada.voti[0] + 1", "2.5"),
        ("ada.amico.eredità", "8", "8"),
        ("ada.amico.nome", "null", "null"),
        ("Valori.contatore", "11", "11"),
        ("contatore", "contatore - 1", "10"),
        ("(true ? griglia : null)[1][0]", "9", "9"),
        ("lettera", "'y'", "'y'"),
    ] {
        let result = change(&mut session, expression, value);
        assert_eq!(result.as_deref(), Ok(expected), "{expression}");
        assert_eq!(
            session.evaluate(thread, expression).as_deref(),
            Ok(expected)
        );
    }
    for (expression, expected) in [
        ("scatola + 1", "solo variabili"),
        ("ignoto", "«ignoto» non si può cambiare"),
        ("numeri[7]", "non esiste più"),
        ("numeri.length", "non esiste più"),
        ("this", "non si può cambiare"),
    ] {
        let error = change(&mut session, expression, "1").unwrap_err();
        assert!(error.contains(expected), "{expression}: {error}");
    }

    session.resume("continue", thread);
    let (_, thread, stop) = session.stopped();
    assert_eq!(stop, line("// LAMBDA"));
    let frame = session.stack(thread)[0]["name"].clone();
    assert_eq!(frame, "lambda in Valori.main");
    assert_eq!(session.evaluate(thread, "dentro").as_deref(), Ok("10"));
    assert_eq!(
        session.evaluate(thread, "ada.nome").as_deref(),
        Ok("\"Zoë 1\"")
    );

    session.resume("continue", thread);
    let (_, thread, stop) = session.stopped();
    assert_eq!(stop, line("// ANONIMA"));
    assert_eq!(
        session.evaluate(thread, "campo + numeri[1]").as_deref(),
        Ok("15")
    );
    assert_eq!(session.evaluate(thread, "contatore").as_deref(), Ok("10"));

    session.resume("continue", thread);
    let (_, thread, stop) = session.stopped();
    assert_eq!(stop, line("// SALUTA"));
    let locals = session.scope(thread, 0);
    let shown = texts(&session.children(&locals));
    assert!(shown[0].starts_with("this=Valori.Persona@"), "{shown:?}");
    assert_eq!(shown[1..], ["chi=\"ciao\"", "testo=\"ciao Zoë 1\""]);
    assert_eq!(
        session.evaluate(thread, "età + eredità").as_deref(),
        Ok("43")
    );
    assert_eq!(
        session.evaluate(thread, "this.nome").as_deref(),
        Ok("\"Zoë 1\"")
    );
    session.resume("continue", thread);
    assert_eq!(session.finish(), "10Zoë 1\n8\nciao Zoë 1\n|0");
}

/// Un progetto già compilato, con e senza i nomi delle variabili.
#[test]
#[ignore = "serve un JDK 11 o successivo"]
fn compiled_classes_find_their_sources() {
    let main = "package it.prova;
import it.prova.conti.Conto;
public class Main {
  public static void main(String[] args) {
    int totale = Conto.somma(2, 3);
    System.out.println(totale + System.getenv(\"NOME\") + args[0]);
  }
}
";
    let sum = "package it.prova.conti;
public class Conto {
  private static int volte;
  public static int somma(int a, int b) {
    volte++;
    return a + b;
  }
}
";
    // Un altro file con lo stesso nome, che non si deve confondere.
    let other = "package it.altro;\nclass Conto {\n\n\n  int x = 1;\n}\n";
    for debug in ["-g", "-g:lines,source"] {
        let project = Project::new(&[
            ("app/src/main/java/it/prova/Main.java", main),
            ("base/src/main/java/it/prova/conti/Conto.java", sum),
            ("app/src/main/java/it/altro/Conto.java", other),
        ]);
        let files = [
            "app/src/main/java/it/prova/Main.java",
            "base/src/main/java/it/prova/conti/Conto.java",
            "app/src/main/java/it/altro/Conto.java",
        ];
        project.run("javac", &[&[debug, "-d", "out"], &files[..]].concat());
        let mut session = project.start("it.prova.Main", &["out"]);
        session.breakpoints(&project.root.join(files[1]), &[(5, "")]);
        session.breakpoints(&project.root.join(files[2]), &[(5, "")]);
        session.go();
        let (_, thread, line) = session.stopped();
        assert_eq!(line, 5);
        let stack = session.stack(thread);
        let paths: Vec<_> = stack.iter().map(|frame| &frame["source"]["path"]).collect();
        let expected = [files[1], files[0]].map(|file| json!(project.root.join(file)));
        assert_eq!(paths, expected.iter().collect::<Vec<_>>());
        assert_eq!(stack[0]["name"], "Conto.somma");

        let locals = session.scope(thread, 0);
        let shown = texts(&session.children(&locals));
        if debug == "-g" {
            assert_eq!(shown, ["a=2", "b=3"]);
        } else {
            assert_eq!(shown.len(), 1);
            assert!(shown[0].contains("senza -g"), "{shown:?}");
            let error = session.evaluate(thread, "a").unwrap_err();
            assert!(error.contains("senza -g"), "{error}");
            // I campi ci sono sempre.
            assert_eq!(session.evaluate(thread, "volte + 1").as_deref(), Ok("1"));
        }
        session.resume("stepOut", thread);
        let (reason, thread, line) = session.stopped();
        assert_eq!((reason.as_str(), line), ("step", 5));
        session.resume("next", thread);
        assert_eq!(session.stopped().2, 6);
        session.resume("continue", thread);
        assert_eq!(session.finish(), "5mondodue parole\n|0");
    }
}

#[test]
#[ignore = "serve un JDK 11 o successivo"]
fn steps_stay_out_of_the_jdk() {
    let code = "import java.util.*;
class Passi {
  static int doppio(int n) {
    return n * 2;
  }
  public static void main(String[] args) {
    List<Integer> numeri = new ArrayList<>(List.of(3, 1));
    numeri.sort((a, b) -> a - b);
    int n = doppio(
      doppio(1));
    numeri.forEach(x -> {
      System.out.println(x);
    });
    System.out.println(n);
  }
}
";
    let project = Project::new(&[("Passi.java", code)]);
    let path = project.root.join("Passi.java");
    let mut session = project.start("Passi.java", &[]);
    session.breakpoints(&path, &[(7, "")]);
    session.go();
    let (_, thread, line) = session.stopped();
    assert_eq!(line, 7);
    // La riga e il nome del punto raggiunto.
    let mut step = |command: &str| {
        session.resume(command, thread);
        let (reason, _, line) = session.stopped();
        assert_eq!(reason, "step", "{command}");
        let name = session.stack(thread)[0]["name"].clone();
        (line, name.as_str().unwrap().to_owned())
    };
    assert_eq!(step("stepIn"), (8, "Passi.main".into()));
    // `sort` è del JDK, ma chiama una lambda del programma.
    let lambda = (8, "lambda in Passi.main".to_owned());
    assert_eq!(step("stepIn"), lambda);
    // Uscendo si attraversa il JDK senza fermarsi, fino al programma: può essere di nuovo la
    // lambda, che `sort` chiama quante volte vuole.
    let mut place = step("stepOut");
    while place == lambda {
        place = step("stepOut");
    }
    if place.0 == 8 {
        place = step("next");
    }
    assert_eq!(place, (9, "Passi.main".into()));
    let mut go = |command: &str, expected: i64| {
        let (line, name) = step(command);
        assert_eq!(line, expected, "{command}");
        name
    };
    go("next", 10);
    assert_eq!(go("stepIn", 4), "Passi.doppio");
    go("stepOut", 9);
    go("next", 11);
    go("next", 14);
    session.resume("next", thread);
    // Dopo l'ultima istruzione, la parentesi che chiude il metodo.
    assert_eq!(session.stopped().2, 15);
    session.resume("next", thread);
    assert_eq!(session.finish(), "1\n3\n4\n|0");
}

#[test]
#[ignore = "serve un JDK 11 o successivo"]
fn uncaught_exceptions_stop_where_they_are_thrown() {
    let code = "class Errori {
  static class Mio extends RuntimeException { Mio(String m) { super(m); } }
  static String testo;
  public static void main(String[] args) throws Exception {
    try { throw new Mio(\"preso\"); } catch (Mio e) { System.out.println(\"ok\"); }
    Thread altro = new Thread(() -> { throw new Mio(\"perso\"); }, \"lavoro\");
    altro.start();
    altro.join();
    int n = testo.length();
  }
}
";
    let project = Project::new(&[("Errori.java", code)]);
    let mut session = project.start("Errori.java", &[]);
    session.go();
    let mut stops = Vec::new();
    for _ in 0..2 {
        let body = session.wait("stopped");
        assert_eq!(body["reason"], "exception");
        let thread = body["threadId"].as_i64().unwrap();
        let line = session.stack(thread)[0]["line"].clone();
        let text = |name: &str| body[name].as_str().unwrap().to_owned();
        stops.push((text("text"), text("description"), line));
        session.resume("continue", thread);
    }
    assert_eq!(stops[0], ("Errori.Mio".into(), "perso".into(), json!(6)));
    assert_eq!(
        (stops[1].0.as_str(), &stops[1].2),
        ("NullPointerException", &json!(9))
    );
    // Il messaggio c'è dal JDK 15.
    assert!(stops[1].1.contains("\"Errori.testo\" is null"), "{stops:?}");
    let output = session.finish();
    assert!(
        output.starts_with("ok\n") && output.ends_with("|1"),
        "{output}"
    );
}

#[test]
#[ignore = "serve un JDK 11 o successivo"]
fn conditions_choose_when_to_stop() {
    let code = "class Condizioni {
  public static void main(String[] args) {
    for (int i = 0; i < 500; i++) {
      String testo = \"giro \" + i;
      System.out.print(testo.length() > 100 ? 1 : \"\");
    }
    System.out.println(\"fine\");
  }
}
";
    let project = Project::new(&[("Condizioni.java", code)]);
    let path = project.root.join("Condizioni.java");
    let mut session = project.start("Condizioni.java", &[]);
    let placed = session.breakpoints(&path, &[(5, "i = 3"), (5, "")]);
    assert_eq!(placed[0]["reason"], "failed");
    let message = placed[0]["message"].as_str().unwrap();
    assert!(message.contains("usa =="), "{message}");
    session.breakpoints(&path, &[(5, "i == 300 || testo == \"giro 7\"")]);
    session.go();
    for expected in ["7", "300"] {
        let (_, thread, line) = session.stopped();
        assert_eq!(line, 5);
        assert_eq!(session.evaluate(thread, "i").as_deref(), Ok(expected));
        session.resume("continue", thread);
    }
    assert_eq!(session.finish(), "fine\n|0");

    // Quella che non si può calcolare ferma e spiega.
    let mut session = project.start("Condizioni.java", &[]);
    session.breakpoints(&path, &[(7, "manca > 1")]);
    session.go();
    let (_, thread, _) = session.stopped();
    let failed = |(name, body): &(String, Value)| {
        name == "breakpoint" && body["breakpoint"]["reason"] == "failed"
    };
    let failed = session.events.iter().find(|event| failed(event));
    let (_, body) = failed.unwrap();
    let message = body["breakpoint"]["message"].as_str().unwrap();
    assert!(
        message.contains("«manca.") || message.contains("«manca»"),
        "{message}"
    );
    // Aggiunto e tolto a classe già caricata.
    let placed = session.breakpoints(&path, &[(8, ""), (6, "")]);
    assert_eq!(placed[0]["verified"], true);
    session.breakpoints(&path, &[(8, "")]);
    session.resume("continue", thread);
    let (_, thread, line) = session.stopped();
    assert_eq!(line, 8);
    session.resume("continue", thread);
    session.finish();
}

const THREADS: &str = "import java.nio.file.*;
class Thread3 {
  static volatile int giri;
  static void lavora(int numero) {
    int mio = numero * 100;
    while (true) {
      mio++;
      giri++; // GIRO
      try { Thread.sleep(1); } catch (InterruptedException e) { return; }
    }
  }
  public static void main(String[] args) throws Exception {
    for (int i = 1; i <= 3; i++) {
      int numero = i;
      new Thread(() -> lavora(numero), \"lavoro \" + i).start();
    }
    Files.writeString(Path.of(\"id\"), \"\" + ProcessHandle.current().pid());
    System.out.println(\"pronti\");
    while (true) System.out.println(\"riga\".repeat(100));
  }
}
";

#[test]
#[ignore = "serve un JDK 11 o successivo"]
fn threads_are_paused_and_everything_ends_with_the_session() {
    let project = Project::new(&[("Thread3.java", THREADS)]);
    let path = project.root.join("Thread3.java");
    let mut session = project.start("Thread3.java", &[]);
    session.go();
    session.pump("pronti", |session| {
        session.output.contains("pronti").then_some(())
    });
    // A programma in corso non c'è uno stack da guardare.
    let error = session
        .try_ask("evaluate", json!({"expression": "1"}))
        .unwrap_err();
    assert!(error.contains("in esecuzione"), "{error}");
    session.resume("pause", 1);
    let (reason, first, _) = session.stopped();
    assert_eq!(reason, "pause");
    let threads = session.ask("threads", Value::Null);
    let threads = threads["threads"].as_array().unwrap().clone();
    let mut names: Vec<_> = threads
        .iter()
        .map(|thread| thread["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["lavoro 1", "lavoro 2", "lavoro 3", "main"]);
    for thread in &threads {
        let stack = session.stack(thread["id"].as_i64().unwrap());
        let known = stack
            .iter()
            .any(|frame| frame["source"]["path"] == json!(path));
        assert!(known, "{thread}: {stack:?}");
    }
    // Un breakpoint in un thread solo, poi un passo che resta in quel thread.
    let line = line_of(THREADS, "// GIRO");
    session.breakpoints(&path, &[(line, "numero == 2")]);
    session.resume("continue", first);
    for _ in 0..5 {
        let (reason, thread, stop) = session.stopped();
        assert_eq!((reason.as_str(), stop), ("breakpoint", line));
        assert_eq!(session.evaluate(thread, "numero").as_deref(), Ok("2"));
        session.resume("next", thread);
        let (reason, same, stop) = session.stopped();
        assert_eq!((reason.as_str(), same, stop), ("step", thread, line + 1));
        session.resume("continue", thread);
    }
    session.stopped();

    // Chiuso mentre è fermo, e poi mentre gira.
    let id = || -> libc::pid_t {
        fs::read_to_string(project.root.join("id"))
            .unwrap()
            .parse()
            .unwrap()
    };
    let stopped = id();
    assert!(alive(stopped));
    session.close();
    assert!(!alive(stopped));
    let mut session = project.start("Thread3.java", &[]);
    session.go();
    session.pump("pronti", |session| {
        session.output.contains("pronti").then_some(())
    });
    let running = id();
    assert!(alive(running) && running != stopped);
    let start = Instant::now();
    session.close();
    assert!(!alive(running));
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "{:?}",
        start.elapsed()
    );

    // Anche prima che la JVM sia partita, in vari momenti.
    for pause in [0, 100, 300, 600, 900] {
        let session = project.start("Thread3.java", &[]);
        thread::sleep(Duration::from_millis(pause));
        session.close();
    }
    let mut left = Command::new("pgrep");
    let left = left
        .arg("-f")
        .arg(project.root.display().to_string())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&left.stdout), "");
    let mine = format!("fucina-java-{}-", std::process::id());
    let folders = fs::read_dir(std::env::temp_dir()).unwrap().flatten();
    let folders = folders.filter(|entry| entry.file_name().to_string_lossy().starts_with(&mine));
    // Le altre prove possono averne ancora.
    let old = folders.filter(|entry| {
        let files = fs::read_dir(entry.path()).into_iter().flatten().flatten();
        files
            .into_iter()
            .any(|file| file.file_name() == "Thread3.class")
    });
    assert_eq!(old.count(), 0);
}

#[test]
#[ignore = "serve un JDK 21 o successivo"]
fn virtual_threads_can_be_stopped() {
    let code = "class Virtuali {
  public static void main(String[] args) throws Exception {
    Thread.ofVirtual().name(\"leggero\").start(() -> {
      int mio = 5;
      System.out.println(mio);
    }).join();
  }
}
";
    let project = Project::new(&[("Virtuali.java", code)]);
    let mut session = project.start("Virtuali.java", &[]);
    session.breakpoints(&project.root.join("Virtuali.java"), &[(5, "")]);
    session.go();
    let (_, thread, line) = session.stopped();
    assert_eq!(line, 5);
    assert_eq!(session.evaluate(thread, "mio").as_deref(), Ok("5"));
    let threads = session.ask("threads", Value::Null);
    let threads = threads["threads"].as_array().unwrap();
    assert!(
        threads.iter().any(|found| found["name"] == "leggero"),
        "{threads:?}"
    );
    session.resume("next", thread);
    assert_eq!(session.stopped().2, 6);
    session.resume("continue", thread);
    assert_eq!(session.finish(), "5\n|0");
}

/// Più di quanto Linux accetti in un argomento, con nomi da scrivere tra virgolette.
#[test]
#[ignore = "serve un JDK 11 o successivo"]
fn a_huge_classpath_is_read_from_a_file() {
    let code = "package it; public class Main { public static void main(String[] a) {\n\
        System.out.println(a[0] + Main.class.getResource(\"/segno.txt\").getPath().length() + \
        System.getProperty(\"java.class.path\").length()); // QUI\n} }\n";
    let strange = "librerie \"è\" \\n #1 'x'";
    let sign = format!("{strange}/segno.txt");
    let project = Project::new(&[("src/it/Main.java", code), (&sign, "")]);
    project.run("javac", &["-g", "-d", "out", "src/it/Main.java"]);
    let mut classpath = vec!["out"];
    classpath.extend(vec![strange; 5000]);
    let mut session = project.start("it.Main", &classpath);
    session.breakpoints(&project.root.join("src/it/Main.java"), &[(2, "")]);
    session.go();
    let (reason, thread, line) = session.stopped();
    assert_eq!((reason.as_str(), line), ("breakpoint", 2));
    let value = session.evaluate(thread, "a[0]").unwrap();
    assert!(value.contains("due parole"), "{value}");
    session.resume("continue", thread);
    let output = session.finish();
    assert!(
        output.starts_with("due parole") && output.ends_with("|0"),
        "{output}"
    );
}

#[test]
#[ignore = "serve un JDK 11 o successivo"]
fn failures_before_the_start_are_reported() {
    let project = Project::new(&[
        ("Rotto.java", "class Rotto { int x = \"no\"; }\n"),
        ("Vuoto.java", "class Vuoto { }\n"),
    ]);
    let mut session = project.start("Rotto.java", &[]);
    let launched = session.launched.take().unwrap();
    let error = session
        .pump("launch", |_| launched.try_recv().ok())
        .unwrap_err();
    assert!(error.contains("compilazione"), "{error}");
    assert!(
        session.output.contains("Rotto.java:1:"),
        "{}",
        session.output
    );
    session.close();
    // Senza `main` la JVM parte e lo dice da sé.
    let mut session = project.start("Vuoto.java", &[]);
    session.go();
    let output = session.finish();
    assert!(
        output.contains("main") && output.ends_with("|1"),
        "{output}"
    );
}

/// Un progetto con due moduli, di cui uno usa l'altro e una libreria.
fn with_tool(files: &[(&str, &str)], folder: &str) {
    let program = PathBuf::from(std::env::var_os(folder).unwrap());
    let main = "package it.prova;
public class Main {
  public static void main(String[] args) throws Exception {
    int n = it.prova.base.Base.valore();
    System.out.println(n + args[0] + Class.forName(\"org.slf4j.Logger\").getSimpleName());
    System.out.println(Main.class.getResource(\"/dato.txt\") != null);
  }
}
";
    let base = "package it.prova.base;
public class Base {
  public static int valore() {
    int mio = 41;
    return mio + 1;
  }
}
";
    let sources = [
        ("app/src/main/java/it/prova/Main.java", main),
        ("app/src/main/resources/dato.txt", "x"),
        ("base/src/main/java/it/prova/base/Base.java", base),
    ];
    let project = Project::new(&[files, &sources].concat());
    let mut session = project.start_with("it.prova.Main", &[], &[program]);
    session.breakpoints(&project.root.join(sources[2].0), &[(5, "")]);
    session.go();
    let (_, thread, line) = session.stopped();
    assert_eq!(line, 5);
    assert_eq!(session.evaluate(thread, "mio").as_deref(), Ok("41"));
    let stack = session.stack(thread);
    assert_eq!(
        stack[1]["source"]["path"],
        json!(project.root.join(sources[0].0))
    );
    session.resume("continue", thread);
    let output = session.finish();
    assert!(output.ends_with("42due paroleLogger\ntrue\n|0"), "{output}");
}

/// `FUCINA_MAVEN` è la cartella con `mvn`. Scarica plugin e librerie.
#[test]
#[ignore = "servono Maven, la rete e un JDK"]
fn maven_compiles_and_gives_the_classpath() {
    let pom = |inside: &str| {
        format!(
            "<project xmlns=\"http://maven.apache.org/POM/4.0.0\"><modelVersion>4.0.0</modelVersion>
{inside}</project>"
        )
    };
    let child = |name: &str, inside: &str| {
        pom(&format!(
            "<parent><groupId>it.prova</groupId><artifactId>tutto</artifactId><version>1</version></parent>
<artifactId>{name}</artifactId>{inside}"
        ))
    };
    let parent = pom(
        "<groupId>it.prova</groupId><artifactId>tutto</artifactId><version>1</version>
<packaging>pom</packaging><modules><module>base</module><module>app</module></modules>
<properties><maven.compiler.release>11</maven.compiler.release>
<project.build.sourceEncoding>UTF-8</project.build.sourceEncoding></properties>",
    );
    let app = child(
        "app",
        "<dependencies><dependency><groupId>it.prova</groupId><artifactId>base</artifactId>
<version>1</version></dependency><dependency><groupId>org.slf4j</groupId>
<artifactId>slf4j-api</artifactId><version>2.0.16</version></dependency></dependencies>",
    );
    let files = [
        ("pom.xml", parent.as_str()),
        ("base/pom.xml", &child("base", "")),
        ("app/pom.xml", &app),
    ];
    with_tool(&files, "FUCINA_MAVEN");
}

/// `FUCINA_GRADLE` è la cartella con `gradle`. Scarica le librerie.
#[test]
#[ignore = "servono Gradle, la rete e un JDK"]
fn gradle_compiles_and_gives_the_classpath() {
    let app = "plugins { id 'application' }
repositories { mavenCentral() }
dependencies { implementation project(':base'); implementation 'org.slf4j:slf4j-api:2.0.16' }
";
    let files = [
        (
            "settings.gradle",
            "rootProject.name = 'tutto'\ninclude 'base', 'app'\n",
        ),
        ("base/build.gradle", "plugins { id 'java-library' }\n"),
        ("app/build.gradle", app),
    ];
    with_tool(&files, "FUCINA_GRADLE");
}

#[test]
#[ignore = "serve un JDK 11 o successivo"]
fn hidden_variables_are_not_confused() {
    let code = "package it.prova;\npublic class Coperti {\n  static int x = 1;\n  static int y = 2;\n  \
        static int[] z = {3};\n  static class A { int n = 4; }\n  static class B extends A { int n = 5; }\n  \
        public static void main(String[] args) {\n    int x = 10; int[] z = {30}; B b = new B();\n    \
        System.out.println(Coperti.x + \" \" + x + \" \" + y + \" \" + Coperti.z[0] + z[0] + b.n + ((A) b).n);\n  \
        }\n}\n";
    let project = Project::new(&[("Coperti.java", code)]);
    let path = project.root.join("Coperti.java");
    let mut session = project.start("Coperti.java", &[]);
    session.breakpoints(&path, &[(10, "")]);
    session.go();
    let (_, thread, _) = session.stopped();
    let frame = session.stack(thread)[0]["id"].clone();
    let scopes = session.ask("scopes", json!({"frameId": frame}))["scopes"].clone();
    let statics = session.children(&scopes[1]["variablesReference"]);
    let names: Vec<_> = statics.iter().map(|found| &found["evaluateName"]).collect();
    assert_eq!(names, ["it.prova.Coperti.x", "y", "it.prova.Coperti.z"]);
    let element = session.children(&statics[2]["variablesReference"])[0]["evaluateName"].clone();
    for (expression, value) in [(&names[0].clone(), "7"), (&element, "8")] {
        let arguments = json!({"expression": expression, "value": value, "frameId": frame});
        assert_eq!(session.ask("setExpression", arguments)["value"], value);
    }
    let locals = session.children(&scopes[0]["variablesReference"]);
    let object = locals.iter().find(|found| found["name"] == "b").unwrap();
    let fields = session.children(&object["variablesReference"]);
    assert_eq!(fields[0]["evaluateName"], "b.n");
    // Quello della classe estesa non si può indicare.
    assert_eq!(fields[1]["value"], "4");
    assert_eq!(
        fields[1]["presentationHint"]["attributes"],
        json!(["readOnly"])
    );
    session.resume("continue", thread);
    assert_eq!(session.finish(), "7 10 2 83054\n|0");
}
