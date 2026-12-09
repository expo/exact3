//! How a session starts and ends: of concurrent starts one serves, a wait over its bound
//! is refused without stopping it, and a session that fails gives up its socket.
mod support;

use exact_session::api::{Answer, Code, Op, Until};
use exact_session::client::Client;
use exact_session::Started;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::time::Duration;
use support::{app, Scratch, Stub};

/// Eight starts at once, in each of twenty directories: each directory gets one engine.
#[test]
fn of_concurrent_starts_one_serves_and_the_rest_attach() {
    let scratch = Scratch::new("race");
    let rounds: Vec<(usize, usize)> = (0..20)
        .map(|round| starts(&scratch.0.join(format!("s{round}"))))
        .collect();
    assert_eq!(rounds, vec![(1, 1); 20]);
}

/// How many of eight concurrent starts in `dir` started a session, and how many engines
/// they built.
fn starts(dir: &std::path::Path) -> (usize, usize) {
    let (built, gate) = (Arc::new(AtomicUsize::new(0)), Arc::new(Barrier::new(8)));
    let starts: Vec<_> = (0..8)
        .map(|_| {
            let (dir, built, gate) = (dir.to_path_buf(), built.clone(), gate.clone());
            std::thread::spawn(move || {
                gate.wait();
                let started = exact_session::start(&dir, move || {
                    built.fetch_add(1, Ordering::SeqCst);
                    exact_session::core_engine(&app())
                });
                matches!(started, Ok(Started::New(_)))
            })
        })
        .collect();
    let new = starts.into_iter().map(|t| t.join().unwrap());
    (new.filter(|&n| n).count(), built.load(Ordering::SeqCst))
}

#[test]
fn a_wait_over_the_longest_bound_is_refused_and_the_session_runs_on() {
    let scratch = Scratch::new("bound");
    // Read with a timeout, so a wait the session accepts fails here instead of hanging.
    let stream = UnixStream::connect(exact_session::socket(&scratch.start("s"))).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let client = Client::over(stream).unwrap();
    for within_ms in [exact_session::api::LONGEST_WAIT_MS + 1, u64::MAX] {
        let until = Until::Settled(1);
        let waited = client.call(Op::Wait {
            until,
            within_ms,
            host: None,
        });
        assert_eq!(waited.map(drop).map_err(|r| r.code), Err(Code::Malformed));
    }
    assert!(matches!(client.call(Op::Url), Ok(Answer::Url(_))));
}

#[test]
fn a_session_whose_engine_fails_gives_up_its_socket_and_the_next_start_is_new() {
    let scratch = Scratch::new("fails");
    let dir = scratch.start_with("s", || Stub::new(None));
    let client = Client::connect(&dir).unwrap();
    let fail = exact_engine_api::Question::Find {
        test_id: "fail".into(),
    };
    let failed = client.call(Op::Sync(fail)).map(drop).map_err(|r| r.code);
    assert_eq!(failed, Err(Code::Closed));
    let gone = (0..200).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        Client::connect(&dir).is_err()
    });
    assert!(gone, "the socket still answers");
    let again = exact_session::start(&dir, || exact_session::core_engine(&app()));
    assert!(matches!(again, Ok(Started::New(_))));
}

/// A session kept under a 200-byte directory starts, a second start and a client reached
/// through another spelling of that directory find it, and its close removes its socket.
/// The seed is the socket under the directory, which `sun_path` cannot hold.
#[test]
fn a_session_under_a_long_path_starts_is_found_and_removes_its_socket() {
    let scratch = Scratch::new("long");
    let mut dir = scratch.0.clone();
    while dir.as_os_str().len() < 200 {
        dir.push("d".repeat(40));
    }
    let dir = dir.join("s");
    let seed = std::os::unix::net::UnixListener::bind(dir.join("sock"));
    assert!(
        seed.is_err(),
        "a socket under the directory fits; lengthen it"
    );
    let started = exact_session::start(&dir, exact_session::core_engine_for(&app(), &dir));
    assert!(
        matches!(started, Ok(Started::New(_))),
        "the first start serves"
    );
    let again = exact_session::start(&dir, || exact_session::core_engine(&app()));
    assert!(
        matches!(again, Ok(Started::Attached)),
        "the second attaches"
    );
    let spelled = dir.join("../s");
    let client = Client::connect(&spelled).unwrap();
    assert!(matches!(client.call(Op::Url), Ok(Answer::Url(_))));
    let socket = exact_session::socket(&dir);
    assert_eq!(socket, exact_session::socket(&spelled));
    exact_session::close(&dir).unwrap();
    let gone = (0..200).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        !socket.exists()
    });
    assert!(gone, "the socket outlives its session");
}

#[test]
fn scratch_removes_a_proxy_socket_outside_its_directory() {
    let scratch = Scratch::new("proxy-cleanup");
    let front = scratch.0.join("app/.exact/proxy");
    support::proxy(&front, &scratch.start("real"), support::Seed::ReadsTitle);
    let socket = exact_session::socket(&front);
    assert!(
        socket.exists(),
        "the listener must actually bind its socket"
    );
    drop(scratch);
    assert!(!socket.exists(), "the scratch owns its proxy's socket name");
}
