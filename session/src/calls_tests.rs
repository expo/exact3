//! App calls in the session (LLP 1172.005 E20), on Caltrain: what the state journals and
//! lists, which engine a session builds, and the seeds each check refuses. Here the
//! carrier is Caltrain's crate through the adapter on a thread of its own; the process
//! carrier runs in `tests/calls_cli.rs`.
use crate::api::{Answer, Called, Op};
use crate::state::State;
use crate::test_driver::CompileMode::Development;
use exact_engine_api::{Answered, Event, Question, Verdict};
use exact_engine_calls::AppSources;
use exact_engine_carrier::Adapter;
use exact_engine_interim::{Calling, Interim};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seed {
    /// A reopen replays without the journal's answers and asks the carrier every call again.
    ReopenAsks,
    /// A late answer to a call no longer outstanding is delivered.
    AppliesLate,
    /// Equal calls are listed as one.
    SharesTicket,
}

type Checked = Result<(), String>;
macro_rules! ensure {
    ($cond:expr, $($why:tt)+) => {
        if !$cond {
            return Err(format!($($why)+));
        }
    };
}

fn app(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../apps")
        .join(name)
}
fn make() -> Result<Calling<AppSources>, String> {
    crate::calling(&app("caltrain"))
}
fn caltrain(seed: Option<Seed>) -> State<Calling<AppSources>> {
    let mut state = State::new(make().unwrap(), Box::new(make), None, "s".into());
    state.seed = seed;
    state
}

/// Answer what the state asks, on another thread, until it asks nothing: how many it asked.
fn answer(state: &mut State<Calling<AppSources>>) -> usize {
    let mut asked = 0;
    loop {
        let calls = state.take_asked();
        if calls.is_empty() {
            return asked;
        }
        asked += calls.len();
        let replies = std::thread::scope(|s| {
            let carrier = s.spawn(|| {
                let mut adapter = Adapter(caltrain_data::Caltrain);
                let mut answer = |c: &crate::state::Asked| adapter.answer(&c.source, &c.args);
                calls
                    .iter()
                    .map(|c| {
                        (
                            c.epoch,
                            c.ticket,
                            c.saved.clone().unwrap_or_else(|| answer(c)),
                        )
                    })
                    .collect::<Vec<_>>()
            });
            carrier.join().unwrap()
        });
        for (epoch, ticket, reply) in replies {
            state.called(epoch, ticket, reply);
        }
    }
}

fn node(state: &mut State<Calling<AppSources>>, test_id: &str) -> Result<u32, String> {
    let find = Op::Sync(Question::Find {
        test_id: test_id.into(),
    });
    match state.handle(find) {
        Ok(Answer::Answered(Answered::Node(Some(node)))) => Ok(node),
        other => Err(format!("{test_id}: {other:?}")),
    }
}
fn texts(state: &mut State<Calling<AppSources>>, test_id: &str) -> Result<Vec<String>, String> {
    let node = node(state, test_id)?;
    match state.handle(Op::Sync(Question::Text { node })) {
        Ok(Answer::Answered(Answered::Texts(texts))) => Ok(texts),
        other => Err(format!("{test_id}: {other:?}")),
    }
}
fn input(state: &mut State<Calling<AppSources>>, event: Event) -> Checked {
    let ran = state.handle(Op::Input(event));
    ensure!(
        matches!(ran, Ok(Answer::Verdict(Verdict::Accepted))),
        "input: {ran:?}"
    );
    Ok(())
}
fn calls(state: &mut State<Calling<AppSources>>) -> Vec<Called> {
    match state.handle(Op::Calls) {
        Ok(Answer::Calls(calls)) => calls,
        other => panic!("{other:?}"),
    }
}

/// Home, opened and answered; a press after it; then a reopen of Home's checkpoint, which
/// must reach that checkpoint and those texts asking the carrier nothing.
fn reopen_asks_nothing(seed: Option<Seed>) -> Checked {
    let mut state = caltrain(seed);
    state.handle(Op::Open("/".into())).map_err(|r| r.message)?;
    ensure!(answer(&mut state) >= 6, "the open asked too little");
    let home = state.checkpoint();
    let named = texts(&mut state, "station-name")?;
    ensure!(
        named.contains(&"Mountain View".to_string()),
        "station: {named:?}"
    );
    let board = texts(&mut state, "board-north")?;
    let change = node(&mut state, "change-station")?;
    input(&mut state, Event::Press { node: change })?;
    answer(&mut state);
    let reopened = state.handle(Op::Reopen(home.clone()));
    ensure!(reopened.is_ok(), "the reopen: {:?}", reopened.err());
    ensure!(
        state.take_asked().is_empty(),
        "the reopen asked the carrier"
    );
    ensure!(
        state.checkpoint() == home,
        "the reopen reached {}",
        state.checkpoint()
    );
    ensure!(
        texts(&mut state, "station-name")? == named,
        "the station's name changed"
    );
    ensure!(
        texts(&mut state, "board-north")? == board,
        "the departures changed"
    );
    let settled = calls(&mut state).iter().all(|c| c.settled != "outstanding");
    ensure!(settled, "a call is outstanding after the reopen");
    Ok(())
}

/// On the station picker, `search` asked for "m", then "", then "m": the first answer comes
/// after it was cancelled and is neither delivered nor journaled, and the third, equal to
/// the first, is listed apart under a ticket of its own.
fn late_and_equal(seed: Option<Seed>) -> Checked {
    let mut state = caltrain(seed);
    state.handle(Op::Open("/".into())).map_err(|r| r.message)?;
    answer(&mut state);
    let change = node(&mut state, "change-station")?;
    input(&mut state, Event::Press { node: change })?;
    answer(&mut state);
    let field = node(&mut state, "station-search")?;
    let mut asked = vec![];
    for text in ["m", "", "m"] {
        let text = text.into();
        input(&mut state, Event::Text { node: field, text })?;
        asked.extend(
            state
                .take_asked()
                .into_iter()
                .filter(|a| a.source == "search"),
        );
    }
    ensure!(asked.len() == 3, "three searches: {}", asked.len());
    let (first, third) = (&asked[0], &asked[2]);
    let turns = state.turns();
    let late = Adapter(caltrain_data::Caltrain).answer(&first.source, &first.args);
    let delivered = state.called(first.epoch, first.ticket, late);
    ensure!(
        !delivered && state.turns() == turns,
        "a late answer was delivered"
    );
    let reply = Adapter(caltrain_data::Caltrain).answer(&third.source, &third.args);
    ensure!(
        state.called(third.epoch, third.ticket, reply),
        "the current answer"
    );
    let listed = calls(&mut state);
    let of = |t| listed.iter().find(|c| c.ticket == t);
    let (one, three) = (of(first.ticket), of(third.ticket));
    ensure!(
        one.is_some_and(|c| c.settled == "cancelled"),
        "the first: {one:?}"
    );
    ensure!(
        three.is_some_and(|c| c.settled == "answered"),
        "the third: {three:?}"
    );
    ensure!(
        one.map(|c| &c.args) == three.map(|c| &c.args),
        "the two are equal calls"
    );
    Ok(())
}

#[test]
#[ignore = "blocks in its own row, apart from notes: cargo test -p exact-session --lib --test calls_cli -- --ignored caltrain_"]
fn caltrain_reopen_replays_the_journals_answers_and_asks_the_carrier_nothing() {
    reopen_asks_nothing(None).unwrap();
}

#[test]
#[ignore = "blocks in its own row, apart from notes: cargo test -p exact-session --lib --test calls_cli -- --ignored caltrain_"]
fn caltrain_seeded_a_reopen_that_reruns_the_carrier() {
    let refused = reopen_asks_nothing(Some(Seed::ReopenAsks)).unwrap_err();
    assert!(refused.starts_with("the reopen: "), "{refused}");
}

#[test]
#[ignore = "blocks in its own row, apart from notes: cargo test -p exact-session --lib --test calls_cli -- --ignored caltrain_"]
fn caltrain_late_answer_applies_nothing_and_equal_calls_are_two() {
    late_and_equal(None).unwrap();
}

#[test]
#[ignore = "blocks in its own row, apart from notes: cargo test -p exact-session --lib --test calls_cli -- --ignored caltrain_"]
fn caltrain_seeded_a_late_reply_to_a_cancelled_call_applied() {
    let refused = late_and_equal(Some(Seed::AppliesLate)).unwrap_err();
    assert_eq!(refused, "a late answer was delivered");
}

#[test]
#[ignore = "blocks in its own row, apart from notes: cargo test -p exact-session --lib --test calls_cli -- --ignored caltrain_"]
fn caltrain_seeded_two_equal_calls_sharing_one_ticket() {
    let refused = late_and_equal(Some(Seed::SharesTicket)).unwrap_err();
    assert!(refused.starts_with("the third: None"), "{refused}");
}

/// A session of `app` started under a scratch directory, deciding its engine by `calls`:
/// how often its carrier was asked for, and what an open and the call listing answered.
fn opened(
    app: &Path,
    name: &str,
    carrying: crate::Carrying,
    calls: fn(&Interim, &Path) -> bool,
) -> (Answer, Vec<Called>) {
    let dir = std::env::temp_dir().join(format!("exact-calls-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let hosts = crate::Hosts::default();
    let started = crate::start_chosen(
        &dir,
        app,
        (hosts, None, None, None, Development),
        carrying,
        calls,
    )
    .unwrap();
    assert!(matches!(started, crate::Started::New(_)));
    let client = crate::client::Client::connect(&dir).unwrap();
    let opened = client.call(Op::Open("/".into())).unwrap();
    let listed = client.call(Op::Calls).unwrap();
    crate::close(&dir).unwrap();
    let Answer::Calls(listed) = listed else {
        panic!("{listed:?}")
    };
    (opened, listed)
}

fn counted() -> (crate::Carrying, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let carrying: crate::Carrying = Arc::new(move |_| {
        count.fetch_add(1, SeqCst);
        Err("this check starts no carrier".into())
    });
    (carrying, asked)
}

fn by_plan(plain: &Interim, _: &Path) -> bool {
    !plain.own_app_sources().is_empty()
}

/// Hello and notes have no app source: their sessions build the engine without calls and
/// ask for no carrier, though each has a `data` directory.
fn no_carrier_without_app_sources(tag: &str, calls: fn(&Interim, &Path) -> bool) -> Checked {
    for name in ["hello", "notes"] {
        let (carrying, asked) = counted();
        let (opened, listed) = opened(&app(name), &format!("{tag}-{name}"), carrying, calls);
        ensure!(
            matches!(opened, Answer::Opened(Ok(_))),
            "{name}: {opened:?}"
        );
        ensure!(listed.is_empty(), "{name} listed calls");
        ensure!(asked.load(SeqCst) == 0, "{name} asked for a carrier");
    }
    Ok(())
}

#[test]
fn an_app_without_app_sources_starts_no_carrier() {
    no_carrier_without_app_sources("plan", by_plan).unwrap();
}

#[test]
fn seeded_a_carrier_started_for_an_app_with_no_app_source() {
    let by_crate = |_: &Interim, app: &Path| app.join("data").is_dir();
    let refused = no_carrier_without_app_sources("crate", by_crate).unwrap_err();
    assert_eq!(refused, "hello asked for a carrier");
}

/// Caltrain without its data crate: the open passes, and each call fails naming its source
/// and the fix, through the carrier `exact-session` builds.
fn unanswered_names_its_source(tag: &str, calls: fn(&Interim, &Path) -> bool) -> Checked {
    let pid = std::process::id();
    let copy = std::env::temp_dir().join(format!("exact-caltrain-nodata-{tag}-{pid}"));
    let _ = std::fs::remove_dir_all(&copy);
    crate::copy_app(&app("caltrain"), &copy).map_err(|e| e.to_string())?;
    std::fs::remove_dir_all(copy.join("data")).map_err(|e| e.to_string())?;
    let named = format!("nodata-{tag}");
    let (opened, listed) = opened(&copy, &named, crate::built_carrier(), calls);
    let _ = std::fs::remove_dir_all(&copy);
    ensure!(
        matches!(opened, Answer::Opened(Ok(_))),
        "the open: {opened:?}"
    );
    let location = listed.iter().find(|c| c.source == "defaultLocation");
    let settled = location.map_or("", |c| c.settled.as_str());
    let named = settled.starts_with("failed: defaultLocation: ");
    let fixed = settled.contains("a Cargo package at `data/`");
    ensure!(named && fixed, "defaultLocation settled {settled:?}");
    Ok(())
}

#[test]
#[ignore = "blocks in its own row, apart from notes: cargo test -p exact-session --lib --test calls_cli -- --ignored caltrain_"]
fn caltrain_call_no_carrier_answers_fails_naming_its_source_and_the_fix() {
    unanswered_names_its_source("plan", by_plan).unwrap();
}

#[test]
#[ignore = "blocks in its own row, apart from notes: cargo test -p exact-session --lib --test calls_cli -- --ignored caltrain_"]
fn caltrain_seeded_a_failed_call_reported_as_a_commit_refusal_with_no_source_named() {
    let refused = unanswered_names_its_source("plain", |_, _| false).unwrap_err();
    assert!(refused.contains("CommitRefused"), "{refused}");
}

#[test]
fn start_for_without_a_carrier_fails_released_calls_immediately() {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let dir = std::env::temp_dir().join(format!("exact-calls-unavailable-{}", std::process::id()));
    let application = app("caltrain");
    let crate::Started::New(session) =
        crate::start_for(Some(&application), &dir, make, crate::Hosts::default()).unwrap()
    else {
        panic!("a new session");
    };
    let stream = UnixStream::connect(crate::socket(&dir)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let client = crate::client::Client::over(stream).unwrap();
    let opened = client.call(Op::Open("/".into()));
    let inspection = opened.is_ok().then(|| client.call(Op::Calls));
    crate::close(&dir).unwrap();
    session.join();

    assert!(matches!(opened, Ok(Answer::Opened(Ok(_)))), "{opened:?}");
    let Some(Ok(Answer::Calls(calls))) = inspection else {
        panic!("the call listing: {inspection:?}");
    };
    assert!(
        calls.iter().all(|call| call.settled != "outstanding"),
        "{calls:?}"
    );
    assert!(
        calls.iter().any(|call| call.source == "defaultLocation"
            && call
                .settled
                .starts_with("failed: defaultLocation: no app carrier is configured")),
        "{calls:?}"
    );
}

#[test]
fn a_restored_outstanding_call_keeps_its_original_dispatch() {
    let mut state = caltrain(None);
    state.handle(Op::Open("/".into())).unwrap();
    let checkpoint = state.checkpoint();
    let mut parked = state.take_asked().into_iter();
    let first = parked.next().expect("the first call");
    state.handle(Op::Reopen(checkpoint)).unwrap();
    let dispatched = state.take_asked();
    let mut carrier = Adapter(caltrain_data::Caltrain);
    let reply = carrier.answer(&first.source, &first.args);
    let landed = state.called(first.epoch, first.ticket, reply);
    assert!(
        landed && dispatched.is_empty(),
        "the restored call {} routed={landed}, duplicate dispatches={}",
        first.source,
        dispatched.len()
    );
    for call in parked {
        let reply = carrier.answer(&call.source, &call.args);
        state.called(call.epoch, call.ticket, reply);
    }
    answer(&mut state);
    assert!(texts(&mut state, "station-name")
        .unwrap()
        .contains(&"Mountain View".into()));
}

#[test]
fn a_restored_call_uses_the_reply_already_received_from_its_carrier() {
    let mut state = caltrain(None);
    state.handle(Op::Open("/".into())).unwrap();
    let checkpoint = state.checkpoint();
    let first = state.take_asked().remove(0);
    let reply = Adapter(caltrain_data::Caltrain).answer(&first.source, &first.args);
    assert!(state.called(first.epoch, first.ticket, reply.clone()));
    state.handle(Op::Reopen(checkpoint.clone())).unwrap();
    assert_eq!(state.checkpoint(), checkpoint);
    let [resumed] = state
        .take_asked()
        .try_into()
        .ok()
        .expect("only the saved reply is ready");
    assert_eq!(resumed.epoch, first.epoch);
    assert_eq!(resumed.ticket, first.ticket);
    assert_eq!(resumed.saved, Some(reply.clone()));
    assert!(state.called(resumed.epoch, resumed.ticket, reply));
    assert!(calls(&mut state)
        .iter()
        .any(|call| call.ticket == first.ticket && call.settled == "answered"));
}

#[test]
fn two_residents_and_a_restart_refuse_another_constructions_saved_reply() {
    use crate::client::Client;
    use exact_engine_api::{Engine, Reply};

    let root = std::env::temp_dir().join(format!("resident-reply-{}", std::process::id()));
    let app = app("notes");
    let dir = |name| root.join(name);
    let start = |directory: &Path| {
        let (carrying, _) = counted();
        let crate::Started::New(resident) = crate::start_chosen(
            directory,
            &app,
            (Default::default(), None, None, None, Development),
            carrying,
            by_plan,
        )
        .unwrap() else {
            panic!("a newly started session")
        };
        let mut client = Client::connect(directory).unwrap();
        client.open("/").unwrap();
        let [work] = client.take_work().try_into().unwrap();
        (resident, client, work)
    };
    let (first, _, original) = start(&dir("one"));
    let mut first = Some(first);
    let bytes = serde_json::to_vec(&original.capability).unwrap();
    let answer = || Reply::Response {
        status: 200,
        headers: vec![],
        body: b"[]".to_vec(),
    };
    for name in ["two", "one"] {
        if name == "one" {
            crate::close(&dir("one")).unwrap();
            first.take().unwrap().join();
        }
        let (resident, mut client, current) = start(&dir(name));
        let old = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(original.capability.session, current.capability.session);
        assert_eq!(original.capability.ticket, current.capability.ticket);
        let before = client.checkpoint();
        let refused = client.deliver(&old, answer());
        let after = client.checkpoint();
        let settled = client.deliver(&current.capability, answer());
        crate::close(&dir(name)).unwrap();
        resident.join();
        assert_eq!(refused, Verdict::StaleGeneration, "{name}");
        assert_eq!(before, after, "{name}");
        assert_eq!(settled, Verdict::Accepted, "{name}");
    }
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn a_cancelled_carrier_return_leaves_the_journal_and_can_settle_a_restored_release() {
    let mut state = caltrain(None);
    state.handle(Op::Open("/".into())).unwrap();
    answer(&mut state);
    let change = node(&mut state, "change-station").unwrap();
    input(&mut state, Event::Press { node: change }).unwrap();
    answer(&mut state);
    let field = node(&mut state, "station-search").unwrap();
    let text = |value: &str| Event::Text {
        node: field,
        text: value.into(),
    };
    input(&mut state, text("m")).unwrap();
    let checkpoint = state.checkpoint();
    let first = state
        .take_asked()
        .into_iter()
        .find(|call| call.source == "search")
        .unwrap();
    input(&mut state, text("z")).unwrap();
    let other = state
        .take_asked()
        .into_iter()
        .find(|call| call.source == "search")
        .unwrap();
    assert_ne!(first.args, other.args);
    let before = state.checkpoint();
    let turns = state.turns();
    let mut carrier = Adapter(caltrain_data::Caltrain);
    let reply = carrier.answer(&first.source, &first.args);
    assert!(!state.called(first.epoch, first.ticket, reply.clone()));
    assert_eq!(state.checkpoint(), before);
    assert_eq!(state.turns(), turns);
    state.handle(Op::Reopen(checkpoint)).unwrap();
    let [restored] = state
        .take_asked()
        .try_into()
        .ok()
        .expect("one saved result");
    assert_eq!(
        (restored.epoch, restored.ticket),
        (first.epoch, first.ticket)
    );
    assert_eq!(restored.saved, Some(reply.clone()));
    assert!(state.called(restored.epoch, restored.ticket, reply));
    assert!(!state.called(
        other.epoch,
        other.ticket,
        carrier.answer(&other.source, &other.args)
    ));
}
