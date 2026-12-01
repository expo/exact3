//! The product host's work driven through the real runner (LLP 1189 §5.12
//! H1, H5): each request it makes is a source's answer, and what it
//! cancels, a cleared timer, a socket it stopped and a retired realm's
//! work, is cancelled there: the runner keeps no continuation back for it
//! and has the host abort its stream.
use exact_js_vm_api::platform::Operation;
use exact_js_vm_api::{Host, HostArg, RequestId, Value};
use exact_runner::runner::{DataSource, Runner};
use exact_runner::{Answer, DataError, Message, Outcome, Store};
use exact_runner_js_host::{Bounds, ModuleHost, Work};
use std::sync::{Arc, Mutex};

const GRANTS: &str = "net.fetch https://api.test\nnet.websocket wss://feed.test";

/// A data source whose answers are the requests the host made for a
/// module's calls: `ask("timer")`, `ask("socket")` and `ask("fetch")`. It
/// reports no abort: what the host cancels the runner hears through each
/// request's own generation.
struct Module {
    host: Arc<Mutex<ModuleHost>>,
}

impl DataSource for Module {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        unreachable!("the source answers later")
    }

    fn answer(&mut self, _: &mut Store, _: &str, args: &[Value]) -> Result<Answer, DataError> {
        let mut host = self.host.lock().unwrap();
        let (op, args) = match args[0].as_str() {
            Some("timer") => (
                Operation::TimerSchedule,
                vec![HostArg::Number(1.), HostArg::Number(100.)],
            ),
            Some("socket") => (
                Operation::SocketOpen,
                vec![
                    HostArg::Number(1.),
                    HostArg::String("wss://feed.test/live".into()),
                ],
            ),
            _ => (
                Operation::Fetch,
                vec![
                    HostArg::String("GET".into()),
                    HostArg::String("https://api.test/items".into()),
                    HostArg::Plan(
                        Value::list(vec![]),
                        exact_js_vm_api::Shape::List(Box::new(exact_js_vm_api::Shape::String)),
                    ),
                    HostArg::Null,
                ],
            ),
        };
        host.post(RequestId(op as u64), op as u32, args);
        let work = host.take_work();
        let [Work::Run { request, .. }] = &work[..] else {
            panic!("{work:?}")
        };
        Ok(Answer::Later(request.clone()))
    }

    fn parse(
        &mut self,
        _: &mut Store,
        _: &str,
        _: &[Value],
        _: Outcome,
    ) -> Result<Answer, DataError> {
        Ok(Answer::Now(Value::str("done")))
    }
}

fn app(asks: &[&str]) -> String {
    let mut src = String::from("component App\n");
    for (i, ask) in asks.iter().enumerate() {
        src.push_str(&format!(
            "  resource r{i} = ask(\"{ask}\") as shape string\n"
        ));
    }
    src.push_str("  view\n    column\n");
    for i in 0..asks.len() {
        src.push_str(&format!("      text r{i}\n"));
    }
    src
}

fn boot(asks: &[&str]) -> (Runner<Module>, Arc<Mutex<ModuleHost>>) {
    let host = Arc::new(Mutex::new(
        ModuleHost::new(GRANTS, Bounds::default(), 1).unwrap(),
    ));
    let source = Module { host: host.clone() };
    let plan = contract::compile(&app(asks)).unwrap();
    let kernel = exact_kernel::Kernel::with_monospace();
    let runner = Runner::boot(plan, source, kernel, Default::default(), "/").unwrap();
    (runner, host)
}

/// What the runner does with the host's cancels at its next pump: it hears
/// them, answers each request it still holds and has the host abort them.
/// The requests the host was told to abort, each once (the runner may name
/// one again as its refusal is applied).
fn pump(r: &mut Runner<Module>) -> Vec<u64> {
    r.collect_aborts();
    while let Some((ticket, outcome)) = r.take_request_refusal(false) {
        r.fulfill(ticket, outcome).unwrap();
    }
    let mut aborted = r.take_explicit_aborts();
    aborted.sort_unstable();
    aborted.dedup();
    aborted
}

#[test]
fn a_cleared_timer_never_fires_in_the_runner() {
    let (mut r, host) = boot(&["timer"]);
    // The runner keeps the continuation back until its clock reaches 100.
    r.advance(10.).unwrap();
    assert!(r.take_requests().is_empty());
    let cleared =
        (host.lock().unwrap()).call_sync(Operation::TimerCancel as u32, vec![HostArg::Number(1.)]);
    assert!(cleared.is_ok());
    let aborted = pump(&mut r);
    r.advance(200.).unwrap();
    let released = r.take_requests();
    assert!(
        released.is_empty(),
        "cleared at 10, released at 200 ({aborted:?} aborted): {:?}",
        (released.iter())
            .map(|r| (r.ticket, r.request.continuation, r.request.due_ms))
            .collect::<Vec<_>>()
    );
}

/// The socket's ticket with the runner, once it opened.
fn opened(r: &mut Runner<Module>) -> (u64, u64) {
    let out = r.take_requests();
    let [socket] = &out[..] else {
        panic!("{} requests", out.len())
    };
    let open = Outcome::Message(Message {
        event: "open".into(),
        ..Message::default()
    });
    r.fulfill(socket.ticket, open).unwrap();
    assert_eq!(r.streams().len(), 1);
    (socket.ticket, socket.request.fetch.unwrap())
}

#[test]
fn a_socket_refused_for_an_oversized_frame_is_closed_in_the_runner() {
    let (mut r, host) = boot(&["socket"]);
    let (ticket, token) = opened(&mut r);
    let frame = Outcome::Message(Message {
        data: "x".repeat(exact_runner::request::MODULE_FRAME_BYTES + 1),
        ..Message::default()
    });
    host.lock().unwrap().arrived(1, token, frame).unwrap();
    let aborted = pump(&mut r);
    assert_eq!(aborted, [ticket], "the host was not told to abort it");
    assert!(r.streams().is_empty(), "the stream is open in the runner");
}

#[test]
fn a_socket_closed_before_it_opened_is_closed_in_the_runner() {
    let (mut r, host) = boot(&["socket"]);
    let out = r.take_requests();
    let ticket = out[0].ticket;
    let args = vec![
        HostArg::Number(1.),
        HostArg::Number(1000.),
        HostArg::String(String::new()),
    ];
    (host.lock().unwrap()).post(RequestId(9), Operation::SocketClose as u32, args);
    let aborted = pump(&mut r);
    assert_eq!(aborted, [ticket], "the connecting stream was not aborted");
}

#[test]
fn a_retired_realm_leaves_no_continuation_or_stream_in_the_runner() {
    let (mut r, host) = boot(&["fetch", "timer", "socket"]);
    let out = r.take_requests();
    assert_eq!(out.len(), 2, "the timer is kept back");
    let tickets: Vec<u64> = out.iter().map(|r| r.ticket).collect();
    host.lock().unwrap().retire();
    let aborted = pump(&mut r);
    for ticket in &tickets {
        assert!(
            aborted.contains(ticket),
            "{ticket} of {tickets:?}: {aborted:?}"
        );
    }
    assert!(r.streams().is_empty(), "the stream is open in the runner");
    r.advance(200.).unwrap();
    let released = r.take_requests();
    assert!(
        released.is_empty(),
        "the retired realm's timer was released"
    );
}
