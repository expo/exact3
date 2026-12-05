use exact_engine_api::host_seams::web_runtime::WebDom;
use exact_engine_api::host_seams::{
    web_runtime::{ControlValue, WebEvent as Event, WebRunner as Runner},
    Outcome, Response, Viewport,
};
use serde_json::json;

#[allow(dead_code)]
#[path = "support/differential.rs"]
mod differential;

const SOURCE: &str = include_str!("../../apps/web-fixture/requests/reuse.contract");

fn boot() -> Runner<()> {
    Runner::boot_with_delivery_linked(
        RunnerLinks {
            router: Some(exact_engine_api::host_seams::web_runtime::checked_router),
            ..RunnerLinks::ALL
        },
        contract::compile(SOURCE).unwrap(),
        (),
        Kernel::with_monospace(),
        None,
        vec![],
        Default::default(),
        Viewport::default(),
        "/",
    )
    .unwrap()
}

fn dispatch(runner: &mut Runner<()>, id: &str, event: Event) {
    let [key] = runner.kernel().find_by_test_id(id)[..] else {
        panic!("expected one {id}");
    };
    let node = runner.kernel().node_by_key(key).unwrap().id;
    runner.dispatch(node, event).unwrap();
}

fn type_query(runner: &mut Runner<()>, text: &str) {
    dispatch(
        runner,
        "query",
        Event::Input(ControlValue::Text(text.into())),
    );
}

fn ask(runner: &mut Runner<()>, url: &str, forced: bool) -> u64 {
    let requests = runner.take_requests();
    assert_eq!(requests.len(), 1, "{url}");
    assert_eq!(requests[0].request.url, url);
    assert_eq!(requests[0].forced, forced);
    requests[0].ticket
}

fn answer(runner: &mut Runner<()>, ticket: u64) {
    assert!(runner.holds(ticket));
    assert!(runner
        .fulfill(
            ticket,
            Outcome::Response(Response {
                status: 200,
                headers: vec![],
                body: br#"{"title":"settled"}"#.to_vec(),
            }),
        )
        .unwrap()
        .is_some());
    assert!(!runner.holds(ticket));
    assert!(runner.take_requests().is_empty());
}

#[test]
fn settling_a_query_then_closing_its_gate_reasks_on_return() {
    let mut runner = boot();
    assert!(runner.take_requests().is_empty());
    type_query(&mut runner, "needle");
    let first = ask(&mut runner, "https://reuse.example/read/needle", true);
    answer(&mut runner, first);

    dispatch(&mut runner, "increment", Event::Press);
    assert!(runner.take_requests().is_empty());
    type_query(&mut runner, "");
    assert!(runner.take_requests().is_empty());
    type_query(&mut runner, "needle");
    let second = ask(&mut runner, "https://reuse.example/read/needle", true);
    assert_ne!(first, second);
    answer(&mut runner, second);
    println!("RUNNER query: 2 requests, both forced, same source and argument");
}

#[test]
fn settling_a_detail_then_going_back_reasks_on_return() {
    let mut runner = boot();
    assert!(runner.take_requests().is_empty());
    dispatch(&mut runner, "open-detail", Event::Press);
    let first = ask(&mut runner, "https://reuse.example/read/one", true);
    answer(&mut runner, first);

    let route = exact_engine_api::host_seams::web_runtime::checked_router(runner.plan())
        .unwrap()
        .unwrap();
    let nav = route.read(runner.slot("nav").unwrap()).unwrap();
    let detail = exact_route::top(&nav).unwrap();
    assert_eq!(detail.location(), "/detail/one");
    assert_eq!(runner.location_behind().as_deref(), Some("/"));
    assert!(runner.host_back(detail.id).unwrap().is_some());
    assert!(runner.take_requests().is_empty());
    dispatch(&mut runner, "open-detail", Event::Press);
    let second = ask(&mut runner, "https://reuse.example/read/one", true);
    assert_ne!(first, second);
    answer(&mut runner, second);
    println!("RUNNER detail: 2 requests, both forced, same source and argument");
}

#[test]
fn closing_a_pending_query_retires_its_ticket_before_reopening() {
    let mut runner = boot();
    type_query(&mut runner, "hold");
    let first = ask(&mut runner, "https://reuse.example/read/hold", true);
    dispatch(&mut runner, "increment", Event::Press);
    assert!(runner.holds(first));
    assert!(runner.take_requests().is_empty());
    type_query(&mut runner, "");
    assert!(!runner.holds(first));
    assert!(runner.take_requests().is_empty());
    type_query(&mut runner, "hold");
    let second = ask(&mut runner, "https://reuse.example/read/hold", true);
    assert_ne!(first, second);
    answer(&mut runner, second);
}

#[test]
#[ignore = "builds the native-browser request fixture on its local server origin"]
fn publish_late_resource() {
    let origin = std::env::var("EXACT_LATE_RESOURCE_ORIGIN").unwrap();
    let directory = std::env::var_os("EXACT_LATE_RESOURCE_DIR").unwrap();
    let source = format!(
        r#"source load() as shape string
  url "{origin}/rows"
component App
  resource answer = load() as shape string
  view
    column
      text answer testId="answer"
      text `${{pending(answer)}}` testId="pending"
      text "/*resource.mount*/" testId="mount-marker"
"#
    );
    let failures: Vec<_> = differential::publish(
        std::path::Path::new(&directory),
        "late",
        &source,
        [],
        &["release", "development"],
    )
    .into_iter()
    .flatten()
    .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "builds the native-browser request fixture on its local server origin"]
fn publish_resource_reuse() {
    let origin = std::env::var("EXACT_RESOURCE_REUSE_ORIGIN").unwrap();
    let directory = std::env::var_os("EXACT_RESOURCE_REUSE_DIR").unwrap();
    let source = SOURCE.replace("https://reuse.example", &origin);
    let declaration_end = "as shape Answer else empty()";
    assert_eq!(source.matches(declaration_end).count(), 1);
    let transient = source.replace(declaration_end, "as shape Answer else empty() transient");
    assert!(contract::compile(&transient).unwrap().resources[0].transient);
    for (id, source) in [("ordinary", source), ("transient", transient)] {
        let failures: Vec<_> = differential::publish(
            std::path::Path::new(&directory),
            id,
            &source,
            [("web_entries", json!(["/", "/detail/one"]))],
            &["release", "development"],
        )
        .into_iter()
        .flatten()
        .collect();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
