//! Negative fixtures for what a session computes: its state is its own, a second start
//! attaches, and a closed session refuses by id instead of hanging.
mod support;

use exact_engine_api::Engine;
use exact_session::api::{Answer, Code, Op};
use exact_session::client::Client;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use support::{app, Scratch};

#[test]
fn two_sessions_in_one_process_do_not_see_each_others_state() {
    let scratch = Scratch::new("two");
    let mut a = Client::connect(&scratch.start("a")).unwrap();
    let mut b = Client::connect(&scratch.start("b")).unwrap();
    assert_eq!(
        a.open("/notes/1").map_err(|r| r.detail),
        Ok("/notes/1".into())
    );
    assert_eq!(b.open("/").map_err(|r| r.detail), Ok("/".into()));
    assert_eq!((a.url(), b.url()), ("/notes/1".into(), "/".into()));
    let urls = |c: &Client| -> Vec<String> { c.outstanding().into_iter().map(|w| w.url).collect() };
    let detail = "https://notes.example/notes/1".to_string();
    assert!(urls(&a).contains(&detail), "{:?}", urls(&a));
    assert!(!urls(&b).contains(&detail), "{:?}", urls(&b));
    assert_ne!(a.checkpoint(), b.checkpoint());
}

#[test]
fn a_second_start_attaches_rather_than_starting_another_engine() {
    let scratch = Scratch::new("attach");
    let dir = scratch.start("a");
    let mut first = Client::connect(&dir).unwrap();
    first.open("/notes/2").unwrap();
    let built = Arc::new(AtomicUsize::new(0));
    let counted = built.clone();
    let again = exact_session::start(&dir, move || {
        counted.fetch_add(1, Ordering::SeqCst);
        exact_session::core_engine(&app())
    });
    assert!(matches!(again, Ok(exact_session::Started::Attached)));
    assert_eq!(built.load(Ordering::SeqCst), 0);
    let second = Client::connect(&dir).unwrap();
    assert_eq!(second.url(), "/notes/2");
}

#[test]
fn a_request_on_a_closed_session_is_refused_by_id_not_hung() {
    let scratch = Scratch::new("closed");
    let dir = scratch.start("a");
    let waiting = Client::connect(&dir).unwrap();
    let closer = Client::connect(&dir).unwrap();
    assert!(matches!(closer.call(Op::Close), Ok(Answer::Closed(_))));
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || tell.send(waiting.call(Op::Url).map(drop).map_err(|r| r.code)));
    let answered = told.recv_timeout(Duration::from_secs(5));
    assert_eq!(answered.expect("answered, not hung"), Err(Code::Closed));
    assert!(Client::connect(&dir).is_err(), "the socket is gone");
}

/// The proxy's seeds share this file's helpers; the wait's own behaviour is checked here
/// and through the CLI.
#[test]
fn a_wait_is_woken_by_the_turn_that_satisfies_it_and_a_miss_names_the_last_value() {
    let scratch = Scratch::new("wait");
    let dir = scratch.start("a");
    let mut driver = Client::connect(&dir).unwrap();
    driver.open("/").unwrap();
    let ticket = driver.outstanding()[0].capability.ticket;
    let missed = driver.call(Op::Wait {
        until: exact_session::api::Until::Settled(ticket),
        within_ms: 10,
        host: None,
    });
    let missed = missed.map_err(|r| (r.code, r.message));
    assert_eq!(
        missed.unwrap_err(),
        (
            Code::Missed,
            format!("not within the bound; last seen: request {ticket} outstanding")
        )
    );
    let waiter = Client::connect(&dir).unwrap();
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || {
        let until = exact_session::api::Until::Shows {
            test_id: "list".into(),
            text: "Ideas".into(),
        };
        let held = waiter.call(Op::Wait {
            until,
            within_ms: 10_000,
            host: None,
        });
        tell.send(held.map_err(|r| r.message)).unwrap();
    });
    assert!(
        told.recv_timeout(Duration::from_millis(100)).is_err(),
        "not yet"
    );
    let body = std::fs::read(app().join("data/notes.json")).unwrap();
    let reply = exact_engine_api::Reply::Response {
        status: 200,
        headers: vec![],
        body,
    };
    let capability = driver.outstanding()[0].capability.clone();
    assert_eq!(
        driver.deliver(&capability, reply),
        exact_engine_api::Verdict::Accepted
    );
    let held = told
        .recv_timeout(Duration::from_secs(5))
        .expect("woken by the delivery");
    assert!(
        matches!(held, Ok(Answer::Held(ref seen)) if seen == r#"["Groceries", "Ideas"]"#),
        "{held:?}"
    );
}

/// Two sessions of one app: a completion one released is not the other's to accept (A7).
#[test]
fn a_completion_from_another_session_of_the_same_app_is_refused() {
    let scratch = Scratch::new("cross");
    let mut a = Client::connect(&scratch.start("a")).unwrap();
    let mut b = Client::connect(&scratch.start("b")).unwrap();
    a.open("/").unwrap();
    b.open("/").unwrap();
    let theirs = a.outstanding()[0].capability.clone();
    let ours = b.outstanding()[0].capability.clone();
    assert_ne!(theirs, ours, "each session mints its own capabilities");
    let reply = exact_engine_api::Reply::Response {
        status: 200,
        headers: vec![],
        body: std::fs::read(app().join("data/notes.json")).unwrap(),
    };
    let crossed = b.deliver(&theirs, reply.clone());
    assert_eq!(crossed, exact_engine_api::Verdict::WrongSession);
    assert_eq!(
        b.outstanding().len(),
        1,
        "the refused completion settled nothing"
    );
    assert_eq!(b.deliver(&ours, reply), exact_engine_api::Verdict::Accepted);
}
