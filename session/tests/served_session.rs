//! The development session on an app whose one collection is served by a declared source:
//! the request leaves when the app opens, its reply's rows are committed to the partition
//! and shown in key order, a refused reply keeps the rows and sets the failure, and a
//! second session on the same directory shows the stored rows before its own reply.
//!
//! The fixture is the served twin of `origin-notes`: a product list from `products()`.
mod support;

use exact_engine_api::{CapabilityInfo, Reply, Work};
use exact_session::api::{Answer, Input, Op, Range, Until};
use exact_session::client::Client;
use exact_session::Started;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use support::Scratch;

/// A bound that only ends a hung test.
const BOUND_MS: u64 = 120_000;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/served-products")
}

/// Start the session for `app` in `<scratch>/<name>`, its collection kept under `data`.
fn start(scratch: &Scratch, name: &str, app: &Path, data: &Path) -> Result<Client, String> {
    let dir = scratch.0.join(name);
    let hosts = exact_session::Hosts::default();
    let unused = Arc::new(|_: &Path| unreachable!("the app has no app source"));
    let data = Some(data.to_path_buf());
    let client = match exact_session::start_app_with_data(&dir, app, hosts, unused, data)? {
        Started::New(_) => Client::connect(&dir).map_err(|e| e.to_string())?,
        Started::Attached => return Err(format!("a session already answers at {}", dir.display())),
    };
    match client.call(Op::Open("/".into())) {
        Ok(Answer::Opened(_)) => {}
        other => return Err(format!("open: {other:?}")),
    }
    Ok(client)
}

/// Wait until the node with `test_id` shows `text`.
fn shown(client: &Client, test_id: &str, text: &str) {
    let wait = Op::Wait {
        until: Until::Shows {
            test_id: test_id.into(),
            text: text.into(),
        },
        within_ms: BOUND_MS,
        host: None,
    };
    match client.call(wait) {
        Ok(Answer::Held(_)) => {}
        other => panic!("{test_id} shows {text:?}: {other:?}"),
    }
}

/// The one request the session gives: the source's, at open.
fn request(client: &Client) -> Work<CapabilityInfo> {
    let Ok(Answer::Work(work)) = client.call(Op::TakeWork) else {
        panic!("the session gives its work");
    };
    let [request] = <[_; 1]>::try_from(work).expect("one request, the source's");
    assert_eq!(request.method, "GET");
    assert_eq!(request.url, "https://products.example/items");
    request
}

fn answer(client: &Client, request: &Work<CapabilityInfo>, reply: Reply) {
    let answer = Op::Answer {
        capability: request.capability.clone(),
        reply,
    };
    let verdict = client.call(answer);
    assert!(
        matches!(verdict, Ok(Answer::Verdict(_))),
        "the answer is taken: {verdict:?}"
    );
}

fn ok(body: &str) -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![],
        body: body.as_bytes().to_vec(),
    }
}

/// The product titles the screen shows, in its order.
fn titles(client: &Client) -> Vec<String> {
    let Ok(Answer::Screen(Ok(screen))) = client.call(Op::Screen) else {
        panic!("the screen");
    };
    screen
        .into_iter()
        .filter(|text| text.starts_with("Product "))
        .collect()
}

const THREE: &str = r#"[{"id":3,"title":"Product three"},{"id":1,"title":"Product one"},{"id":2,"title":"Product two"}]"#;

/// The reply's rows are shown in key order, not reply order, and the collection is
/// current with no failure and no request out.
#[test]
fn a_served_reply_shows_its_rows_in_key_order() {
    let scratch = Scratch::new("served-order");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    let data = scratch.0.join("data");
    let client = start(&scratch, "s", &app, &data).expect("the session starts");
    shown(&client, "pending", "Asking");
    let request = request(&client);
    answer(&client, &request, ok(THREE));
    shown(&client, "items", "Product three");
    shown(&client, "ready", "Ready");
    shown(&client, "no-failure", "No failure");
    assert_eq!(
        titles(&client),
        ["Product one", "Product two", "Product three"]
    );
    let Ok(Answer::Screen(Ok(screen))) = client.call(Op::Screen) else {
        panic!("the screen");
    };
    assert!(
        !screen.iter().any(|text| text == "Asking"),
        "the request is no longer out: {screen:?}"
    );
    // The reply is in the journal, as the turn of the source's ticket.
    let ticket = request.capability.ticket;
    let Ok(Answer::Record(turns)) = client.call(Op::Record(Range::Since(None))) else {
        panic!("the turn record");
    };
    let delivered = turns.iter().any(|turn| {
        matches!(&turn.input, Input::Deliver { ticket: t, reply } if *t == ticket && reply.starts_with("response 200"))
    });
    assert!(delivered, "the source's reply is journaled: {turns:#?}");
    client.call(Op::Close).expect("the session ends");
}

/// A bounded list beside the collection, `state samples: number[4] = [1, 2]`, shown in the
/// view: the app opens and shows its rows, and a style trace of the list succeeds, since
/// the running plan is the plan a recompile gives.
#[test]
fn a_bounded_list_beside_the_collection_opens_and_its_list_traces() {
    let scratch = Scratch::new("served-bounded");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    let path = app.join("app.contract");
    let source = std::fs::read_to_string(&path).unwrap();
    let edited = source
        .replacen(
            "component Products:\n",
            "component Products:\n  state samples: number[4] = [1, 2]\n",
            1,
        )
        .replacen(
            "    column:\n",
            "    column:\n      for s, i in samples key=i:\n        text `sample ${s}`\n",
            1,
        );
    assert_eq!(edited.matches("samples").count(), 2, "both anchors matched");
    std::fs::write(&path, edited).unwrap();
    let data = scratch.0.join("data");
    let client = start(&scratch, "s", &app, &data).expect("the session starts");
    let request = request(&client);
    answer(&client, &request, ok(THREE));
    shown(&client, "items", "Product three");
    assert_eq!(
        titles(&client),
        ["Product one", "Product two", "Product three"]
    );
    let trace = client.call(Op::StyleTrace {
        target: "items".into(),
        property: "height".into(),
    });
    assert!(
        matches!(&trace, Ok(Answer::StyleTrace(Ok(_)))),
        "the style trace: {trace:?}"
    );
    client.call(Op::Close).expect("the session ends");
}

/// The text the node with `test_id` shows, once it shows something.
fn text_of(client: &Client, test_id: &str) -> String {
    let find = Op::Sync(exact_engine_api::Question::Find {
        test_id: test_id.into(),
    });
    let Ok(Answer::Answered(exact_engine_api::Answered::Node(Some(_)))) = client.call(find) else {
        panic!("{test_id} is shown");
    };
    let Ok(Answer::Screen(Ok(screen))) = client.call(Op::Screen) else {
        panic!("the screen");
    };
    screen.join("\n")
}

/// A second session on the same directory shows the stored rows before its reply, with
/// the request out; a refused reply (its second row lacks `title`) keeps them and sets
/// `failure(items)` naming row 2 and the field; a network failure and a non-2xx keep them
/// with the codes the ordinary source road gives (`offline`, `error`).
#[test]
fn stored_rows_show_before_the_reply_and_stay_through_each_refusal() {
    let scratch = Scratch::new("served-relaunch");
    let app = scratch.0.join("app");
    exact_session::copy_app(&fixture(), &app).unwrap();
    let data = scratch.0.join("data");
    let first = start(&scratch, "s", &app, &data).expect("the first session starts");
    let asked = request(&first);
    answer(&first, &asked, ok(THREE));
    shown(&first, "no-failure", "No failure");
    shown(&first, "items", "Product three");
    let shown_first = titles(&first);
    first.call(Op::Close).expect("the first session ends");

    let failures: [(Reply, &str, &[&str]); 3] = [
        (
            ok(r#"[{"id":4,"title":"Product four"},{"id":5}]"#),
            "shape",
            &["row 2", "`title`"],
        ),
        (
            Reply::Failed {
                kind: exact_engine_api::FailureKind::Network,
                message: "no route to products.example".into(),
            },
            "offline",
            &["no route to products.example"],
        ),
        (
            Reply::Response {
                status: 503,
                headers: vec![],
                body: b"busy".to_vec(),
            },
            "error",
            &["HTTP 503 from https://products.example"],
        ),
    ];
    for (reply, code, named) in failures {
        let client = start(&scratch, "s", &app, &data).expect("the next session starts");
        // The stored rows, before the reply, with the request out: in place equals rebuild.
        shown(&client, "items", "Product three");
        shown(&client, "pending", "Asking");
        assert_eq!(titles(&client), shown_first);
        let asked = request(&client);
        answer(&client, &asked, reply);
        shown(&client, "failure-code", code);
        let screen = text_of(&client, "failure-message");
        for part in named {
            assert!(screen.contains(part), "{code}: {part:?} in {screen}");
        }
        assert!(!screen.contains("Asking"), "no request is out: {screen}");
        assert_eq!(titles(&client), shown_first, "{code}: the rows stay");
        client.call(Op::Close).expect("the session ends");
    }
}
