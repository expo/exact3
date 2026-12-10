//! A close while a served reply's replace is unanswered, refused during the end, or
//! committed with its answer still on its way: the reply is not an edit the app took, so
//! `unsaved` does not count it, and the close says it is not known stored, so a host tells
//! it from a clean close. `exact close` names it in a warning of its own, and a run's
//! teardown says it beside the run's output without failing the run. The next launch shows
//! what the store holds and asks the source again.

use super::*;

/// The served twin of the notes fixture.
fn served_app() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/served-products")
}

#[test]
fn a_close_with_a_replace_unanswered_says_it_dropped_the_reply() {
    let scratch = tempfile::tempdir().unwrap();
    let app = scratch.path().join("app");
    crate::copy_app(&served_app(), &app).unwrap();
    let (dir, data) = (scratch.path().join("s"), scratch.path().join("data"));
    let session = served_at(&app, &dir, &data, scratch, WAIT);
    session.gate.hold();
    let Ok(Answer::Work(work)) = session.client.call(Op::TakeWork) else {
        panic!("the session gives its work");
    };
    let [request] = <[_; 1]>::try_from(work).expect("the source's request");
    let reply = exact_engine_api::Reply::Response {
        status: 200,
        headers: vec![],
        body: br#"[{"id":1,"title":"Product one"}]"#.to_vec(),
    };
    let capability = request.capability;
    let answered = session.client.call(Op::Answer { capability, reply });
    assert!(matches!(answered, Ok(Answer::Verdict(_))), "{answered:?}");
    let began = Instant::now();
    while session.gate.holding() == 0 {
        assert!(began.elapsed() < BOUND, "the replace reaches the door");
        std::thread::sleep(Duration::from_millis(5));
    }
    session.gate.arm(|_| {});
    let closed = session.client.call(Op::Close);
    match closed {
        Ok(Answer::Unsaved { ended, .. }) => {
            let counts = (ended.unsaved, ended.refused, ended.unstored_replies);
            assert_eq!(counts, (0, 0, 1), "{ended:?}");
        }
        other => panic!("the close says nothing of the dropped reply: {other:?}"),
    }
}

/// Seed: the end counts no reply it dropped, and the close answers as a clean one.
#[test]
fn seeded_an_end_that_counts_no_dropped_reply_fails_the_check() {
    let name = "origin_tests::closed::dropped::a_close_with_a_replace_unanswered_says_it_dropped_the_reply";
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(UNCOUNTED, "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{said}");
    assert!(said.contains("1 failed"), "{said}");
    assert!(
        said.contains("the close says nothing of the dropped reply: Ok(Closed([]))"),
        "{said}"
    );
}

/// The served app in a fresh directory, its session at the app's own session directory,
/// the source's reply delivered and its replace held at the door: the session, the app,
/// its session directory and its data.
fn reply_held() -> (Served, PathBuf, PathBuf, PathBuf) {
    let (session, app, dir, data) = copied_from(&served_app(), WAIT);
    session.gate.hold();
    let Ok(Answer::Work(work)) = session.client.call(Op::TakeWork) else {
        panic!("the session gives its work");
    };
    let [request] = <[_; 1]>::try_from(work).expect("the source's request");
    let reply = exact_engine_api::Reply::Response {
        status: 200,
        headers: vec![],
        body: br#"[{"id":1,"title":"Product one"}]"#.to_vec(),
    };
    let capability = request.capability;
    let answered = session.client.call(Op::Answer { capability, reply });
    assert!(matches!(answered, Ok(Answer::Verdict(_))), "{answered:?}");
    let began = Instant::now();
    while session.gate.holding() == 0 {
        assert!(began.elapsed() < BOUND, "the replace reaches the door");
        std::thread::sleep(Duration::from_millis(5));
    }
    (session, app, dir, data)
}

/// The writer refuses the reply's replace as the end begins: the refusal spends its
/// capability, and the rows are not stored. The close counts it.
#[test]
fn a_replace_refused_during_the_close_is_counted() {
    let (session, ..) = reply_held();
    session.gate.arm(|c| c.refuse = true);
    match session.client.call(Op::Close) {
        Ok(Answer::Unsaved { ended, .. }) => {
            let counts = (ended.unsaved, ended.refused, ended.unstored_replies);
            assert_eq!(counts, (0, 0, 1), "{ended:?}");
        }
        other => panic!("the close says nothing of the refused reply: {other:?}"),
    }
}

/// Seed: the end counts only the replaces still unanswered.
#[test]
fn seeded_an_end_that_counts_no_refused_reply_fails_the_check() {
    let name = "origin_tests::closed::dropped::a_replace_refused_during_the_close_is_counted";
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(REFUSAL_UNCOUNTED, "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{said}");
    assert!(said.contains("1 failed"), "{said}");
    assert!(
        said.contains("the close says nothing of the refused reply: Ok(Closed([]))"),
        "{said}"
    );
}

/// The sentence both readers say for one reply not known stored.
const ONE_REPLY: &str =
    "1 reply of the collection's source was not known stored when the session ended";

/// `exact close` with the reply's replace unanswered: its result carries the count, and a
/// warning of its own says the reply is not an edit and is asked for again; the close
/// passes.
#[test]
fn exact_close_says_a_reply_not_known_stored() {
    let (session, app, ..) = reply_held();
    session.gate.arm(|_| {});
    let closed = crate::cli::close(&close_request(&app));
    let said: Vec<_> = (closed.findings.iter())
        .map(|d| (d.message.as_str(), d.lost.as_deref().unwrap_or_default()))
        .collect();
    println!("exact close: {} {said:?}", closed.result);
    assert_eq!(closed.result["unstored_replies"], 1, "{}", closed.result);
    assert_eq!(closed.result["unsaved"], 0, "{}", closed.result);
    let lost = "A reply is not an edit the app took: the next launch shows what the store \
                holds and asks the source again.";
    assert_eq!(said, [(ONE_REPLY, lost)]);
    let verdict = exact_op::Verdict::of(&closed.findings, false);
    assert_eq!(
        verdict,
        exact_op::Verdict::Pass,
        "nothing the person did is lost"
    );
}

/// A run's teardown over the same close: the run passes, and its answer carries the
/// sentence for the run's output.
#[test]
fn a_run_whose_close_drops_a_reply_passes_and_says_so() {
    let (session, _, dir, _) = reply_held();
    session.gate.arm(|_| {});
    let closed = crate::close(&dir).map_err(|r| r.message);
    let after = crate::after_close(Ok("passed"), closed);
    println!("teardown: {after:?}");
    let (value, said) = after.expect("the run passes");
    assert_eq!(value, "passed");
    let [sentence] = <[_; 1]>::try_from(said).expect("one sentence");
    assert!(sentence.starts_with(ONE_REPLY), "{sentence}");
    assert!(sentence.contains("asks the source again"), "{sentence}");
}

/// The served app at `app` with a view that traps in every turn in which the request is
/// not pending.
fn trapping(app: &Path) {
    let contract = app.join("app.contract");
    let source = std::fs::read_to_string(&contract).unwrap();
    let anchor = "component Products:\n  view:\n    column:\n";
    assert_eq!(source.matches(anchor).count(), 1, "the trap's anchor");
    let trap = "component Products:\n  state zero = 0\n  view:\n    column:\n      if !pending(items):\n        for i in range(1 / zero) key=i:\n          text \"never\"\n";
    std::fs::write(&contract, source.replace(anchor, trap)).unwrap();
}

/// The writer refuses the reply's replace before the close, and the session delivers the
/// refusal; then the close. The end's count of replies not known stored.
fn refused_before_the_close(trap: bool) -> usize {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let app = root.join("app");
    crate::copy_app(&served_app(), &app).unwrap();
    if trap {
        trapping(&app);
    }
    let (dir, data) = (root.join("s"), root.join("data"));
    let session = served_at(&app, &dir, &data, scratch, WAIT);
    session.gate.hold();
    let Ok(Answer::Work(work)) = session.client.call(Op::TakeWork) else {
        panic!("the session gives its work");
    };
    let [request] = <[_; 1]>::try_from(work).expect("the source's request");
    let reply = exact_engine_api::Reply::Response {
        status: 200,
        headers: vec![],
        body: br#"[{"id":1,"title":"Product one"}]"#.to_vec(),
    };
    let capability = request.capability;
    let answered = session.client.call(Op::Answer { capability, reply });
    assert!(matches!(answered, Ok(Answer::Verdict(_))), "{answered:?}");
    let began = Instant::now();
    while session.gate.holding() == 0 {
        assert!(began.elapsed() < BOUND, "the replace reaches the door");
        std::thread::sleep(Duration::from_millis(5));
    }
    session.gate.refuse_now();
    let delivered = session.client.call(Op::TakeWork);
    assert!(matches!(delivered, Ok(Answer::Work(_))), "{delivered:?}");
    session.gate.arm(|_| {});
    match session.client.call(Op::Close) {
        Ok(Answer::Unsaved { ended, .. }) => {
            assert_eq!((ended.unsaved, ended.refused), (0, 0), "{ended:?}");
            ended.unstored_replies
        }
        Ok(Answer::Closed(_)) => 0,
        other => panic!("the close answered {other:?}"),
    }
}

/// Every publication after the refusal traps, so no turn that stood showed its failure:
/// the close counts the reply.
#[test]
fn a_replace_refused_before_the_close_whose_failure_never_showed_is_counted() {
    assert_eq!(refused_before_the_close(true), 1);
}

/// The view showed the refusal's failure: the close counts nothing.
#[test]
fn a_replace_refused_before_the_close_and_shown_is_not_counted() {
    assert_eq!(refused_before_the_close(false), 0);
}
