//! What the host allocates at each bound and one past it (LLP 1189 §5.12
//! H4), read from the allocator: a reply over its bound, or not UTF-8,
//! is refused before anything of its size is allocated, and a request body
//! and a `console` line are checked before they are copied or joined. One
//! test, so no other test's allocations are read with it.
#[path = "../../../js/conformance/tests/support/allocation_counter.rs"]
mod allocation_counter;
use allocation_counter::{LIVE, PEAK};
use exact_js_vm_api::platform::Operation;
use exact_js_vm_api::{Host, HostArg, RequestId, Shape, Value};
use exact_runner::{Outcome, Response, MAX_HOST_WORK_BYTES};
use exact_runner_js_host::{Bounds, ModuleHost, Work};
use std::sync::atomic::Ordering::Relaxed;

const GRANTS: &str = "net.fetch https://api.test";

/// The most `f` held allocated at once beyond what was live before it.
fn peak(f: impl FnOnce()) -> usize {
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    f();
    PEAK.load(Relaxed) - before
}

fn host() -> ModuleHost {
    ModuleHost::new(GRANTS, Bounds::default(), 1).unwrap()
}

fn fetch_args(body: Option<String>) -> Vec<HostArg> {
    let pairs = Shape::List(Box::new(Shape::List(Box::new(Shape::String))));
    vec![
        HostArg::String("POST".into()),
        HostArg::String("https://api.test/items".into()),
        HostArg::Plan(Value::list(vec![]), pairs),
        body.map_or(HostArg::Null, HostArg::String),
    ]
}

/// A host holding one fetch, and its token.
fn asked() -> (ModuleHost, u64) {
    let mut host = host();
    host.post(RequestId(1), Operation::Fetch as u32, fetch_args(None));
    let [Work::Run { token, .. }] = host.take_work()[..] else {
        panic!()
    };
    (host, token)
}

fn reply(headers: Vec<(String, String)>, body: Vec<u8>) -> Outcome {
    Outcome::Response(Response {
        status: 200,
        headers,
        body,
    })
}

/// What answering one fetch with `outcome` allocated.
fn replied(outcome: Outcome) -> usize {
    let (mut host, token) = asked();
    peak(move || host.arrived(0, token, outcome).unwrap())
}

const SMALL: usize = 4 << 10;

#[test]
fn each_bound_allocates_its_size_at_the_bound_and_nothing_of_it_past() {
    let mut readings = Vec::new();
    let max = Bounds::default().body;
    // A response body: at the bound, past it, and at it but not UTF-8.
    let at = replied(reply(vec![], vec![b'x'; max]));
    let past = replied(reply(vec![], vec![b'x'; max + 1]));
    let invalid = replied(reply(vec![], vec![0xff; max]));
    readings.push(("response body", at, past, invalid));
    // Response headers: at the bound and one past it.
    let pair = |n: usize| (format!("x-{n}"), "v".repeat(200));
    let at = replied(reply((0..256).map(pair).collect(), vec![]));
    let past = replied(reply((0..257).map(pair).collect(), vec![]));
    readings.push(("response headers", at, past, 0));
    // A request body.
    let request = |n: usize| {
        let args = fetch_args(Some("x".repeat(n)));
        let mut host = host();
        peak(move || host.post(RequestId(1), Operation::Fetch as u32, args))
    };
    let (at, past) = (
        request(MAX_HOST_WORK_BYTES),
        request(MAX_HOST_WORK_BYTES + 1),
    );
    readings.push(("request body", at, past, 0));
    // A console line, its values joined past the bound.
    let line = Bounds::default().line;
    let console = |n: usize| {
        let values = Value::list(vec![Value::str(&"x".repeat(n)); 4]);
        let args = vec![
            HostArg::String("log".into()),
            HostArg::Plan(values, Shape::List(Box::new(Shape::String))),
        ];
        let mut host = host();
        peak(move || {
            host.call_sync(Operation::ConsoleWrite as u32, args)
                .unwrap();
        })
    };
    let (at, past) = (console(line / 8), console(line));
    readings.push(("console line", at, past, 0));
    for (what, at, past, invalid) in &readings {
        println!(
            "{what}: {at} B allocated at the bound, {past} B one past it, {invalid} B not UTF-8"
        );
    }
    let [body, headers, request, console] = &readings[..] else {
        panic!()
    };
    assert!(body.1 >= max && body.1 < 2 * max, "{body:?}");
    assert!(body.2 < SMALL && body.3 < SMALL, "{body:?}");
    assert!(headers.1 >= 256 * 200 && headers.2 < SMALL, "{headers:?}");
    assert!(
        request.1 >= MAX_HOST_WORK_BYTES && request.2 < SMALL,
        "{request:?}"
    );
    assert!(
        console.1 <= line + SMALL && console.2 <= line + SMALL,
        "{console:?}"
    );
}
