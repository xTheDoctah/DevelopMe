//! I processi figli che l'adapter chiede di seguire: più connessioni, una sola sessione.

use super::*;

/// Un processo figlio visto dall'adapter: ciò che riceve e come risponde.
struct Child {
    sent: mpsc::Receiver<Value>,
    adapter: Sender<Incoming>,
}

impl Child {
    /// La richiesta dell'adapter, fino al programma che gira.
    fn start(bench: &Bench, name: &str, cx: &mut VisualTestContext) -> Self {
        let (client, sent) = Client::fake();
        let (adapter, events) = async_channel::unbounded();
        bench.workspace.update(cx, |workspace, cx| {
            workspace
                .debugger
                .update(cx, |debugger, _| debugger.spare((client, events)))
        });
        let configuration = json!({"type": "prova", "name": name, "chiave": 5});
        let arguments = json!({"request": "attach", "configuration": configuration});
        let request = json!({"type": "request", "seq": 9, "command": "startDebugging",
            "arguments": arguments});
        bench.say(request, cx);
        assert_eq!(bench.next("startDebugging", cx)["success"], true);
        let child = Self { sent, adapter };
        let hello = child.next("initialize", cx);
        assert_eq!(hello["arguments"]["adapterID"], "prova");
        assert_eq!(hello["arguments"]["supportsStartDebuggingRequest"], true);
        child.answer(
            &hello,
            json!({"supportsConfigurationDoneRequest": true}),
            cx,
        );
        assert_eq!(child.next("attach", cx)["arguments"], configuration);
        // js-debug lo dice due volte.
        child.event("initialized", Value::Null, cx);
        child.event("initialized", Value::Null, cx);
        for id in [1, 2] {
            let asked = child.next("setBreakpoints", cx);
            let found = json!({"breakpoints": [{"id": id, "verified": true}]});
            child.answer(&asked, found, cx);
        }
        child.next("configurationDone", cx);
        child.nothing(cx);
        child
    }

    fn next(&self, command: &str, cx: &mut VisualTestContext) -> Value {
        cx.run_until_parked();
        let message = self.sent.try_recv();
        let message = message.unwrap_or_else(|_| panic!("manca {command}"));
        assert_eq!(message["command"], command, "{message}");
        message
    }

    fn nothing(&self, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        if let Ok(message) = self.sent.try_recv() {
            panic!("di troppo: {message}");
        }
    }

    fn say(&self, message: Value, cx: &mut VisualTestContext) {
        self.adapter.try_send(Incoming::Message(message)).unwrap();
        cx.run_until_parked();
    }

    fn event(&self, name: &str, body: Value, cx: &mut VisualTestContext) {
        self.say(json!({"type": "event", "event": name, "body": body}), cx);
    }

    fn answer(&self, request: &Value, body: Value, cx: &mut VisualTestContext) {
        let seq = &request["seq"];
        let answer = json!({"type": "response", "request_seq": seq, "success": true, "body": body});
        self.say(answer, cx);
    }

    /// Si ferma da solo, e risponde per i thread e lo stack.
    fn halt(&self, thread: i64, frame: Value, cx: &mut VisualTestContext) {
        let body = json!({"reason": "breakpoint", "threadId": thread});
        self.event("stopped", body, cx);
        let threads = self.next("threads", cx);
        let one = json!({"threads": [{"id": thread, "name": "main"}]});
        self.answer(&threads, one, cx);
        let stack = self.next("stackTrace", cx);
        self.answer(&stack, json!({ "stackFrames": [frame] }), cx);
        self.next("scopes", cx);
    }
}

#[gpui::test]
fn a_child_process_is_part_of_the_session(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let workspace = &bench.workspace;
    let child = Child::start(&bench, "figlio [7]", cx);
    child.halt(1, bench.frame(10, 1, 3), cx);
    bench.nothing(cx);
    assert_eq!(state(workspace, cx), State::Stopped);
    assert_eq!(execution(workspace, cx), ("b.py".into(), Some(2)));

    // I comandi vanno a chi è fermo, i breakpoint a tutti.
    press("run.step-over", cx);
    assert_eq!(child.next("next", cx)["arguments"]["threadId"], 1);
    toggle(workspace, &bench.paths[0], 3, cx);
    let ours = bench.next("setBreakpoints", cx);
    let theirs = child.next("setBreakpoints", cx);
    assert_eq!(ours["arguments"], theirs["arguments"]);
    let answer = |verified: bool| {
        let one = json!({"verified": verified, "message": "breakpoint.provisionalBreakpoint"});
        json!({ "breakpoints": [one, one] })
    };
    let rejected = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let session = workspace.debugger.read(cx).session().unwrap();
            let rejected = session.rejected();
            let rejected = rejected.map(|(_, line, reason)| (line, reason.to_owned()));
            rejected.collect::<Vec<_>>()
        })
    };
    // Finché nessuno lo accetta; poi basta uno.
    bench.answer(&ours, answer(false), cx);
    assert_eq!(
        rejected(cx).len(),
        1,
        "l'altro lo aveva accettato il figlio"
    );
    assert!(rejected(cx)[0].1.contains("non è ancora stato caricato"));
    child.answer(&theirs, answer(true), cx);
    assert_eq!(rejected(cx), []);

    // Finisce il figlio: la sessione va avanti.
    child.event("terminated", Value::Null, cx);
    child.next("disconnect", cx);
    assert_eq!(state(workspace, cx), State::Running);
    bench.event("exited", json!({"exitCode": 0}), cx);
    bench.event("terminated", Value::Null, cx);
    bench.next("disconnect", cx);
    assert_eq!(state(workspace, cx), State::Idle);
}

#[gpui::test]
fn two_processes_can_be_stopped_together(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let workspace = &bench.workspace;
    let child = Child::start(&bench, "Subprocess 7", cx);
    bench.halted(cx);
    let body = json!({"reason": "breakpoint", "threadId": 1});
    child.event("stopped", body, cx);
    // Non prende il posto di quello che si guarda, ma si può scegliere.
    assert_eq!(execution(workspace, cx), ("b.py".into(), Some(2)));
    let one = json!({"threads": [{"id": 1, "name": "main"}]});
    let ours = bench.next("threads", cx);
    bench.answer(&ours, one.clone(), cx);
    let theirs = child.next("threads", cx);
    child.answer(&theirs, one.clone(), cx);
    let names = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let threads = &workspace.debugger.read(cx).session().unwrap().threads;
            let names = threads.iter().map(|thread| thread.name.clone());
            names.collect::<Vec<_>>()
        })
    };
    assert_eq!(names(cx), ["main", "main, processo 7"]);
    click("debug-thread-1-1", cx);
    let stack = child.next("stackTrace", cx);
    let frames = json!({"stackFrames": [bench.frame(10, 0, 2)]});
    child.answer(&stack, frames, cx);
    child.next("scopes", cx);
    assert_eq!(execution(workspace, cx), ("a.py".into(), Some(1)));

    // Riprendendo uno, si torna all'altro ancora fermo.
    press("run.resume", cx);
    child.next("continue", cx);
    bench.next("threads", cx);
    let stack = bench.next("stackTrace", cx);
    bench.answer(&stack, json!({"stackFrames": [bench.frame(12, 1, 3)]}), cx);
    bench.next("scopes", cx);
    assert_eq!(execution(workspace, cx), ("b.py".into(), Some(2)));
    child.nothing(cx);

    // Con un passo no, se finisce presto.
    child.event(
        "stopped",
        json!({"reason": "breakpoint", "threadId": 1}),
        cx,
    );
    let asked = [bench.next("threads", cx), child.next("threads", cx)];
    press("run.step-over", cx);
    bench.next("next", cx);
    child.answer(&asked[1], one, cx);
    assert_eq!(state(workspace, cx), State::Running);
    bench.stopped_again(cx);
    child.next("threads", cx);
    assert_eq!(state(workspace, cx), State::Stopped);
    // Se il passo non finisce, invece, dopo un po' si mostra l'altro.
    press("run.step-over", cx);
    bench.next("next", cx);
    child.nothing(cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    child.next("threads", cx);
    child.next("stackTrace", cx);

    press("run.stop", cx);
    child.next("disconnect", cx);
    bench.next("disconnect", cx);
}

impl Bench {
    /// Il passo è finito, mentre anche il figlio è fermo.
    fn stopped_again(&self, cx: &mut VisualTestContext) {
        self.event("stopped", json!({"reason": "step", "threadId": 1}), cx);
        self.next("threads", cx);
        self.next("stackTrace", cx);
    }
}

#[gpui::test]
fn the_session_lasts_as_long_as_its_processes(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let workspace = &bench.workspace;
    let child = Child::start(&bench, "figlio", cx);
    bench.event("exited", json!({"exitCode": 2}), cx);
    bench.event("terminated", Value::Null, cx);
    assert_eq!(state(workspace, cx), State::Running, "resta il figlio");
    // Chi è finito non riceve altro.
    toggle(workspace, &bench.paths[0], 3, cx);
    child.next("setBreakpoints", cx);
    bench.nothing(cx);
    child
        .adapter
        .try_send(Incoming::Closed(String::new()))
        .unwrap();
    bench.next("disconnect", cx);
    assert_eq!(state(workspace, cx), State::Idle);
    assert!(output(workspace, cx).contains("codice di uscita 2"));
}

#[gpui::test]
fn a_child_that_cannot_be_followed_does_not_end_the_session(cx: &mut TestAppContext) {
    let (bench, cx) = Bench::running(cx);
    let request = json!({"type": "request", "seq": 3, "command": "startDebugging",
        "arguments": {"request": "launch", "configuration": {"name": "figlio"}}});
    bench.say(request, cx);
    let refusal = bench.next("startDebugging", cx);
    assert_eq!(refusal["success"], false);
    assert_eq!(state(&bench.workspace, cx), State::Running);
}

/// Le condizioni, i loro errori, le espressioni osservate e i valori cambiati, con un figlio.
#[gpui::test]
fn conditions_and_watches_reach_the_children(cx: &mut TestAppContext) {
    let (bench, hello, cx) = Bench::new(cx);
    let (workspace, path) = (&bench.workspace, &bench.paths[0]);
    values::set_condition(workspace, path, 1, "n > 3", cx);
    let can = json!({"supportsConfigurationDoneRequest": true,
        "supportsConditionalBreakpoints": true, "supportsSetExpression": true});
    bench.answer(&hello, can, cx);
    bench.next("launch", cx);
    bench.event("initialized", Value::Null, cx);
    let expected = json!([{"line": 2, "condition": "n > 3"}]);
    let ours = bench.next("setBreakpoints", cx);
    assert_eq!(ours["arguments"]["breakpoints"], expected);
    let unknown = json!({"breakpoints": [{"id": 1, "verified": false, "message": "manca"}]});
    bench.answer(&ours, unknown, cx);
    let other = bench.next("setBreakpoints", cx);
    bench.answer(&other, json!({"breakpoints": [{"verified": true}]}), cx);
    bench.next("configurationDone", cx);
    let problem = |cx: &VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            let found = workspace.breakpoints.read(cx).of(path);
            let session = workspace.debugger.read(cx).session().unwrap();
            session.problems(path, found)[0].clone()
        })
    };
    assert_eq!(problem(cx).as_deref(), Some("manca"));
    // Il figlio lo accetta: non è più rifiutato.
    let child = Child::start(&bench, "figlio", cx);
    assert_eq!(problem(cx), None);
    values::set_condition(workspace, path, 1, "n >", cx);
    for asked in [
        bench.next("setBreakpoints", cx),
        child.next("setBreakpoints", cx),
    ] {
        let sent = &asked["arguments"]["breakpoints"][0]["condition"];
        assert_eq!(sent, "n >");
    }

    child.halt(1, bench.frame(10, 1, 3), cx);
    values::watch("n + 1", cx);
    let asked = child.next("evaluate", cx);
    assert_eq!(asked["arguments"]["expression"], "n + 1");
    child.answer(&asked, json!({"result": "42"}), cx);
    workspace.update(cx, |workspace, cx| {
        workspace.debugger.update(cx, |debugger, cx| {
            let row = debugger.rows()[0].id;
            let assignment = debugger.assignment(row).unwrap();
            debugger.assign(&assignment, "9", cx);
        })
    });
    let asked = child.next("setExpression", cx);
    assert_eq!(asked["arguments"]["frameId"], 10);
    bench.nothing(cx);
}
