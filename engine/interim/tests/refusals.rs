//! An input whose turn the engine cannot commit is a refused turn, never a panic: it names
//! its cause, leaves the URL, the slots and the scene as they were, and the next input runs
//! (LLP 1172.005 E12). Found by the hostless walk (LLP 1172.025 A8) on the routed fixture.
use exact_engine_api::*;
use exact_engine_interim::Interim;
use std::path::Path;

fn routed() -> Interim {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-fixture/routes");
    Interim::new(&app.join("app.contract"), 3).expect("the routed fixture builds")
}

fn node(engine: &mut Interim, test_id: &str) -> Node {
    match engine.sync(Question::Find {
        test_id: test_id.into(),
    }) {
        Ok(Answered::Node(Some(node))) => node,
        other => panic!("no node `{test_id}`: {other:?}"),
    }
}

fn press(engine: &mut Interim, test_id: &str) -> Verdict {
    let node = node(engine, test_id);
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    engine.run()
}

fn texts(engine: &mut Interim, test_id: &str) -> Vec<String> {
    let node = node(engine, test_id);
    match engine.sync(Question::Text { node }) {
        Ok(Answered::Texts(texts)) => texts,
        other => panic!("no text under `{test_id}`: {other:?}"),
    }
}

fn send_with_held_refresh() -> (Interim, Work<exact_engine_interim::Capability>) {
    let source = r#"shape Amount
  value: number

source load() as shape Amount
  url "https://reply.example/value"

source save() as shape Amount
  url "https://reply.example/value"
  method "PATCH"

component App
  resource current = load() as shape Amount else empty()
  mutation saved as shape Amount refreshes current
  action sendValue
    send saved = save()
  view
    column
      button press=sendValue testId="send"
        text "Send"
      match saved
        case some(amount)
          column
            for i in range(1 / amount.value) key=i
              text `${i}`
        case none
          text "No value"
      match failure(saved)
        case some(f)
          text f.message testId="failure"
        case none
          text "No failure" testId="failure"
"#;
    let app = tempfile::tempdir().unwrap();
    let path = app.path().join("app.contract");
    std::fs::write(&path, source).unwrap();
    let mut engine = Interim::new(&path, 7).unwrap();
    engine.open("/").unwrap();
    let [load] = engine.take_work().try_into().unwrap();
    assert_eq!(
        engine.deliver(&load.capability, number_reply(1)),
        Verdict::Accepted
    );
    assert_eq!(press(&mut engine, "send"), Verdict::Accepted);
    let [send] = engine.take_work().try_into().unwrap();
    assert_eq!(send.method, "PATCH");
    assert!(engine.take_work().is_empty(), "the send holds the refresh");
    (engine, send)
}

fn number_reply(value: u8) -> Reply {
    Reply::Response {
        status: 200,
        headers: Vec::new(),
        body: format!(r#"{{"value":{value}}}"#).into_bytes(),
    }
}

fn invalid_send_receipt() -> (Verdict, String) {
    let (mut engine, send) = send_with_held_refresh();
    let reply = Reply::Called(Ok(exact_plan::Value::Number(1.).to_bytes()));
    let index = engine.next_turn_index();
    let verdict = engine
        .deliver_recorded(&send.capability, reply.clone(), |_| {})
        .unwrap();
    let cause = "an app call's answer was delivered to HTTP work";
    assert_eq!(texts(&mut engine, "failure"), [cause]);
    assert_eq!(
        engine.detail(index).unwrap().refusal.as_deref(),
        Some(cause)
    );
    let [refresh] = engine.take_work().try_into().unwrap();
    assert_eq!(
        (refresh.method.as_str(), refresh.target.as_str()),
        ("GET", "current")
    );
    let [turn] = engine.turns(index).try_into().unwrap();
    assert_eq!(turn.verdict, verdict);
    assert_eq!(turn.released, [Interim::info(&refresh.capability).ticket]);
    assert_eq!(engine.deliver(&send.capability, reply), Verdict::Consumed);
    assert!(engine.take_work().is_empty());
    (verdict, serde_json::to_string(&turn).unwrap())
}

fn check_invalid_send_receipt(receipt: &str) -> Result<(), String> {
    let expected = concat!(
        r#"{"index":3,"cause":{"Deliver":2},"reads":[],"writes":[],"verdict":"ReplyRefused","#,
        r#""released":[3],"cancelled":[],"url":"/"}"#
    );
    if receipt != expected {
        return Err(format!("expected {expected}, observed {receipt}"));
    }
    Ok(())
}

#[test]
fn the_invalid_reply_receipt_check_refuses_the_old_verdict() {
    let (_, receipt) = invalid_send_receipt();
    let verdict = r#""verdict":"ReplyRefused""#;
    assert_eq!(receipt.matches(verdict).count(), 1);
    let seeded = receipt.replacen(verdict, r#""verdict":"CommitRefused""#, 1);
    let error = check_invalid_send_receipt(&seeded).unwrap_err();
    assert_eq!(error, format!("expected {receipt}, observed {seeded}"));
    println!("seed refused: {error}");
}

#[test]
fn an_invalid_reply_spends_a_send_and_releases_its_held_refresh() {
    let (verdict, receipt) = invalid_send_receipt();
    check_invalid_send_receipt(&receipt).unwrap();
    assert!(verdict.delivered());
}

#[test]
fn a_valid_reply_whose_commit_refuses_keeps_the_commit_verdict() {
    let (mut engine, send) = send_with_held_refresh();
    let index = engine.next_turn_index();
    assert_eq!(
        engine.deliver(&send.capability, number_reply(0)),
        Verdict::CommitRefused
    );
    let cause = engine.detail(index).unwrap().refusal.clone().unwrap();
    assert!(cause.contains("RangeCount"), "{cause}");
    assert_eq!(texts(&mut engine, "failure"), [cause]);
    assert_eq!(
        engine.deliver(&send.capability, number_reply(0)),
        Verdict::Consumed
    );
}

/// The walk's shortest sequence: `open /items/1; press refused`, whose action pushes
/// `/items/b?unread=1`, a URL with a query parameter no route declares.
#[test]
fn a_pushed_url_the_location_table_refuses_is_a_refused_turn() {
    let mut engine = routed();
    engine.open("/items/1").expect("opens");
    let (url, scene) = (engine.url(), engine.walk().unwrap());
    let turns = engine.turns(0).len();
    assert_eq!(press(&mut engine, "refused"), Verdict::CommitRefused);
    let turn = &engine.turns(0)[turns];
    assert_eq!(
        (turn.verdict, turn.writes.len(), &turn.url),
        (Verdict::CommitRefused, 0, &url)
    );
    let refusal = engine
        .detail(turn.index)
        .and_then(|d| d.refusal.clone())
        .unwrap_or_default();
    for named in ["`/items/b?unread=1`", "route `item`", "unread"] {
        assert!(
            refusal.contains(named),
            "the refusal does not name {named}: {refusal}"
        );
    }
    assert_eq!((engine.url(), engine.walk().unwrap()), (url, scene));
    assert_eq!(press(&mut engine, "increment"), Verdict::Accepted);
    assert_eq!(texts(&mut engine, "count"), ["1"]);
    assert_eq!(press(&mut engine, "next"), Verdict::Accepted);
    assert_eq!(engine.url(), "/items/b?q=second");
}

/// A structural binding refuses after the action has staged a write, a send and a new
/// resource key. The host holds the original read across the refusal.
#[test]
fn a_refused_edit_preserves_the_next_edits_state_and_requests() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/refused_edit.contract");
    let compiled = exact_engine_interim::Compiled::new(&fixture).unwrap();
    let run = |attempt_refused: bool| {
        let mut engine = Interim::compiled(&compiled, 7).unwrap();
        engine.open("/").unwrap();
        let [old] = engine.take_work().try_into().expect("one initial read");
        assert_eq!(old.method, "GET");
        assert_eq!(old.url, "https://edits.example/rows/0");
        assert!(engine.take_cancelled().is_empty());
        let initial = engine.take_revision().unwrap().unwrap().header;
        assert_eq!(
            engine.acknowledge(Acknowledgement::new(
                7,
                initial.revision,
                initial.generation
            )),
            Verdict::Accepted
        );
        let scene = engine.walk().unwrap().unwrap();
        if attempt_refused {
            assert_eq!(press(&mut engine, "refuse"), Verdict::CommitRefused);
            let turn = engine.turns(0).pop().unwrap();
            let cause = engine
                .detail(turn.index)
                .unwrap()
                .refusal
                .as_deref()
                .unwrap();
            assert!(cause.contains("RangeCount"), "{cause}");
            assert!(turn.writes.is_empty(), "{:?}", turn.writes);
            assert_eq!(engine.walk().unwrap().unwrap(), scene);
            assert!(engine.take_revision().unwrap().is_none());
            let leaked = engine.take_work();
            assert!(
                leaked.is_empty(),
                "a refused edit released HTTP work: {leaked:?}"
            );
            assert!(
                engine.take_cancelled().is_empty(),
                "a refused edit cancelled a live request"
            );
        }
        assert_eq!(press(&mut engine, "edit"), Verdict::Accepted);
        assert_eq!(texts(&mut engine, "version"), ["1"]);
        let edited = engine.walk().unwrap().unwrap();
        let turn = engine.turns(0).pop().unwrap();
        let [write] = turn.writes.as_slice() else {
            panic!("expected one write: {:?}", turn.writes)
        };
        assert_eq!(
            (write.slot.as_str(), write.value.as_str()),
            ("version", "1")
        );
        assert_eq!(
            engine.take_cancelled(),
            [Interim::info(&old.capability).ticket]
        );
        let work = engine.take_work();
        assert_eq!(work.len(), 2);
        let find_work = |target| work.iter().find(|w| w.target == target).unwrap();
        let (read, save) = (find_work("row"), find_work("saved"));
        for (request, method) in [(read, "GET"), (save, "PATCH")] {
            assert_eq!(request.method, method);
            assert_eq!(request.url, "https://edits.example/rows/1");
        }
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&save.body).unwrap(),
            serde_json::json!({"version": 1})
        );
        let reply = |title| Reply::Response {
            status: 200,
            headers: vec![],
            body: serde_json::to_vec(&serde_json::json!({"title": title})).unwrap(),
        };
        assert_eq!(
            engine.deliver(&read.capability, reply("New")),
            Verdict::Accepted
        );
        assert_eq!(
            engine.deliver(&old.capability, reply("Old")),
            Verdict::Cancelled
        );
        assert_eq!(
            engine.deliver(&read.capability, reply("Duplicate")),
            Verdict::Consumed
        );
        assert_eq!(texts(&mut engine, "title"), ["New"]);
        assert!(engine.take_work().is_empty());
        assert!(engine.take_cancelled().is_empty());
        // A refused attempt may consume an internal ticket number. Compare the requests
        // in release order and exercise each capability against its own session.
        let requests = work
            .into_iter()
            .map(|w| (w.target, w.method, w.url, w.headers, w.body, w.forced))
            .collect::<Vec<_>>();
        (
            turn.writes,
            requests,
            edited,
            engine.walk().unwrap().unwrap(),
        )
    };
    assert_eq!(run(true), run(false));
}

/// A host's scroll observation resolves to a scroll, run inside the observation's own turn:
/// the container stands at the reported offset, and the turn records the observation.
#[test]
fn a_scroll_observation_moves_its_container_in_its_own_turn() {
    use exact_scene::{Observation, Observed, Phase};
    let source = "component App\n  view\n    scroll overflow=\"auto\" width=64 height=32 testId=\"scroll\"\n      text \"content\" height=128\n";
    let app = std::env::temp_dir().join(format!("exact-interim-scroll-{}", std::process::id()));
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("app.contract"), source).unwrap();
    let mut engine = Interim::new(&app.join("app.contract"), 7).unwrap();
    std::fs::remove_dir_all(&app).unwrap();
    engine.open("/").unwrap();
    let node = node(&mut engine, "scroll");
    let r = engine.take_revision().unwrap().unwrap();
    engine.acknowledge(Acknowledgement::new(
        7,
        r.header.revision,
        r.header.generation,
    ));
    let generation = r.nodes.iter().find(|n| n.node == node).unwrap().generation;
    let record = Observation {
        session: 7,
        revision: r.header.revision,
        generation: 1,
        node,
        node_generation: generation,
        interaction: 1,
        kind: Observed::Scroll as u32,
        phase: Phase::Changed as u32,
        value_offset: 0,
        value_count: 2,
    };
    assert_eq!(
        engine.post(Event::Observed {
            record,
            value: b"10".to_vec()
        }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    let turns = engine.turns(0);
    assert!(matches!(
        turns.last().unwrap().cause,
        Cause::Event(Event::Observed { .. })
    ));
    let by = Event::Scroll {
        node,
        motion: ScrollMotion::By(0.0),
        position: None,
    };
    assert_eq!(engine.post(by), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    let at = engine.turns(0).last().unwrap().cause.clone();
    let Cause::Event(Event::Scroll {
        position: Some(p), ..
    }) = at
    else {
        panic!("{at:?}")
    };
    assert_eq!(p.offset, 10.0);
}

/// A list whose end action removes it: the scroll that reached its end runs the action, and
/// the list is gone when the engine reads it back. The scroll is the turn the action ran in.
#[test]
fn a_scroll_whose_edge_action_removes_its_list_is_a_turn() {
    let source = "component App\n  state shown = true\n  action hide\n    shown = false\n  view\n    column\n      if shown\n        list virtualized=true height=64 width=64 estimated-item-height=32 reach-margin=\"0px\" reachend=hide testId=\"list\"\n          for x in range(8) key=x\n            text `${x}` height=32\n";
    let app = std::env::temp_dir().join(format!("exact-interim-edge-{}", std::process::id()));
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("app.contract"), source).unwrap();
    let mut engine = Interim::new(&app.join("app.contract"), 7).unwrap();
    std::fs::remove_dir_all(&app).unwrap();
    engine.open("/").unwrap();
    let node = node(&mut engine, "list");
    let scroll = Event::Scroll {
        node,
        motion: ScrollMotion::End,
        position: None,
    };
    assert_eq!(engine.post(scroll), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    let find = engine.sync(Question::Find {
        test_id: "list".into(),
    });
    assert!(matches!(find, Ok(Answered::Node(None))), "{find:?}");
}

/// An engine built from an app compiled once gives the turns, their details and the scene
/// an engine built from source gives, input for input.
fn same_as_from_source(built: impl Fn() -> Interim) -> Result<(), String> {
    let mut source = routed();
    let mut compiled = built();
    for engine in [&mut source, &mut compiled] {
        engine.open("/items/1").map_err(|r| r.detail)?;
        for id in ["increment", "refused", "next", "increment"] {
            press(engine, id);
        }
    }
    let details = |e: &Interim| -> Vec<_> {
        (0..e.turns(0).len() as u64)
            .map(|t| e.detail(t).cloned())
            .collect()
    };
    if source.turns(0) != compiled.turns(0) {
        return Err("the turns differ".into());
    }
    if details(&source) != details(&compiled) {
        return Err("the turns' details differ".into());
    }
    match source.walk()? == compiled.walk()? {
        true => Ok(()),
        false => Err("the scenes differ".into()),
    }
}

fn compiled_routed() -> exact_engine_interim::Compiled {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-fixture/routes");
    exact_engine_interim::Compiled::new(&app.join("app.contract")).unwrap()
}

#[test]
fn an_engine_from_an_app_compiled_once_is_the_engine_from_its_source() {
    let app = compiled_routed();
    same_as_from_source(|| Interim::compiled(&app, 3).unwrap()).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn existing_turn_and_detail_readers_agree_with_fresh_slot_snapshots() {
    same_as_from_source(|| {
        let mut engine = routed();
        engine.seed_uncached_slots();
        engine
    })
    .unwrap();
}

/// A constructor that drops the development source map loses each write's source and each
/// turn's detail.
#[test]
fn seeded_a_compiled_engine_without_its_source_map_is_refused() {
    let app = compiled_routed();
    let bare = || {
        // As a host whose registry selects the checked router builds it.
        let router = Some(exact_engine_interim::checked_router as _);
        let links = exact_engine_interim::Links {
            router,
            ..exact_engine_interim::Links::ALL
        };
        let bytes = app.plan().encode();
        let platform = Box::new(Mono);
        Interim::from_plan(
            &bytes,
            3,
            platform,
            exact_engine_interim::DEFAULT_VIEWPORT,
            links,
        )
        .unwrap()
    };
    assert!(same_as_from_source(bare).is_err());
}

struct Mono;
impl Platform for Mono {
    fn measure(&self, text: &str, size: f32, _: f32) -> Metrics {
        let width = text.chars().count() as f32 * size * 0.6;
        Metrics {
            width,
            height: size,
            baseline: size,
        }
    }
}

#[test]
fn a_reply_commit_preserves_a_dependent_source_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app.contract");
    std::fs::write(
        &app,
        r#"
shape Item
  title: string
source load() as shape Item
  url "https://fixture.example/item"
component App
  resource item = load() as shape Item else empty(title="Loading")
  resource audit = check(item.title) when item.title != "Loading" as shape Item
  view
    text item.title testId="title"
"#,
    )
    .unwrap();
    let mut engine = Interim::new(&app, 7).unwrap();
    engine.open("/").unwrap();
    let [work] = engine.take_work().try_into().unwrap();
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body: br#"{"title":"Loaded"}"#.to_vec(),
    };
    assert_eq!(
        engine.deliver(&work.capability, reply.clone()),
        Verdict::CommitRefused
    );
    assert_eq!(texts(&mut engine, "title"), ["Loading"]);
    assert!(engine.take_work().is_empty());
    let refusal = engine
        .detail(1)
        .and_then(|detail| detail.refusal.as_deref());
    assert!(
        refusal.is_some_and(|cause| cause.contains("UnknownSource")),
        "{refusal:?}"
    );
    assert_eq!(engine.deliver(&work.capability, reply), Verdict::Consumed);
}

#[test]
fn an_invalid_send_reply_retires_the_previous_clock_arm() {
    use exact_engine_interim::CapturedInputs;

    let source = r#"shape Item
  title: string
source load() as shape Item
  url "https://fixture.example/item"
source save() as shape Item
  url "https://fixture.example/item"
  method "PATCH"
component App
  resource item = load() as shape Item else empty(title="Loading")
  mutation saved as shape Item refreshes item
  state count = 0
  action saveItem
    send saved = save()
  action tick
    count = count + 1
  task timer when true
    after(10, tick)
  view
    column
      button press=saveItem testId="save"
        text "Save"
      text item.title
      text `${count}`
"#;
    let app = tempfile::tempdir().unwrap();
    let path = app.path().join("app.contract");
    std::fs::write(&path, source).unwrap();
    let mut engine = Interim::<CapturedInputs<true, false>>::from_captured_app(&path, 7).unwrap();
    engine.open("/").unwrap();
    let [load] = engine.take_work().try_into().expect("one read");
    assert_eq!(
        engine.deliver(
            &load.capability,
            Reply::Response {
                status: 200,
                headers: vec![],
                body: br#"{"title":"Loaded"}"#.to_vec(),
            }
        ),
        Verdict::Accepted
    );
    let Answered::Node(Some(node)) = engine
        .sync(Question::Find {
            test_id: "save".into(),
        })
        .unwrap()
    else {
        panic!("the send button must be mounted");
    };
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    let arm = engine.armed_deadline().unwrap();
    let [send] = engine.take_work().try_into().expect("one send");
    assert_eq!(send.method, "PATCH");
    assert!(engine.take_work().is_empty(), "the send holds the refresh");
    let reply = Reply::Called(Ok(exact_plan::Value::Number(1.).to_bytes()));
    assert_eq!(
        engine.deliver(&send.capability, reply),
        Verdict::ReplyRefused
    );
    let [refresh] = engine
        .take_work()
        .try_into()
        .expect("failure released the refresh");
    assert_eq!(refresh.target, "item");

    let before = engine.turns(0);
    let posted = engine.post_deadline(arm, 10.);
    let verdict = if posted == Verdict::Queued {
        engine.run()
    } else {
        posted
    };
    assert_eq!(verdict, Verdict::OwnerGone);
    assert_eq!(engine.turns(0), before);
}

/// A list whose row 80 cannot be built while `divisor` is 0, so `seekBad` is refused by
/// the turn's own update when the row is in the window and by its seek when it is not.
const SEEKS: &str = r#"component App
  state count = 0
  state divisor = 1
  action bump
    count = count + 1
  action seek
    count = count + 2
    scrollIntoView("feed", 80)
  action seekTop
    scrollIntoView("feed", 0)
  action seekBad
    count = count + 100
    divisor = 0
    scrollIntoView("feed", 80)
  view
    column
      button "Bump" press=bump testId="bump"
      button "Seek" press=seek testId="seek"
      button "Top" press=seekTop testId="seekTop"
      button "Bad" press=seekBad testId="seekBad"
      text `${count}` testId="count"
      list id="feed" testId="feed" virtualized=true height=60 estimated-item-height=20
        for j in range(100) key=j
          column testId=`row-${j}`
            text `${j}`
            for probe in range(1 / (j == 80 ? divisor : 1)) key=probe
              text "probe"
"#;

/// What a session shows: its scene, with the rows its list holds, and its URL.
fn shown(engine: &mut Interim) -> (Option<exact_scene::Tables>, String) {
    (engine.walk().unwrap(), engine.url())
}

/// Whether the list holds the row that cannot be built while `divisor` is 0.
fn holds_row_80(engine: &mut Interim) -> bool {
    let found = engine.sync(Question::Find {
        test_id: "row-80".into(),
    });
    matches!(found, Ok(Answered::Node(Some(_))))
}

/// Whether `session` shows what a session opened afresh shows after `accepted` alone.
fn as_from_scratch(
    compiled: &exact_engine_interim::Compiled,
    session: &mut Interim,
    accepted: &[&str],
) -> Result<(), String> {
    let mut fresh = Interim::compiled(compiled, 7).unwrap();
    fresh.open("/").unwrap();
    for turn in accepted {
        assert_eq!(press(&mut fresh, turn), Verdict::Accepted, "{turn}");
    }
    if shown(session) == shown(&mut fresh) {
        Ok(())
    } else {
        Err(format!("the session differs from {accepted:?} alone"))
    }
}

/// Generated turns, accepted and refused. Each has the verdict its action gives and leaves
/// the window where a model of the seeks puts it; after each refusal the session is the
/// one a fresh session reaches by the accepted turns alone, and a reference with one more
/// edit is not. Whether a refusal came after the commit's first write is observed where
/// the phases are, in the runner's own sequence (`runner::staged_tests`).
#[test]
fn a_generated_sequence_is_a_fresh_session_after_each_refusal() {
    let app = tempfile::tempdir().unwrap();
    let path = app.path().join("app.contract");
    std::fs::write(&path, SEEKS).unwrap();
    let compiled = exact_engine_interim::Compiled::new(&path).unwrap();
    let (mut refused, mut outside_the_window) = (0, 0);
    for seed in 1..=6u64 {
        let mut random = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut engine = Interim::compiled(&compiled, 7).unwrap();
        engine.open("/").unwrap();
        let mut accepted = Vec::new();
        let mut at_row_80 = false;
        for step in 0..40 {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            let turn = ["bump", "seek", "seekTop", "seekBad", "seekBad"][(random % 5) as usize];
            let at = format!("seed {seed}, step {step}, {turn}");
            assert_eq!(holds_row_80(&mut engine), at_row_80, "{at}: the window");
            let verdict = press(&mut engine, turn);
            if turn == "seekBad" {
                assert_eq!(verdict, Verdict::CommitRefused, "{at}");
                refused += 1;
                outside_the_window += usize::from(!at_row_80);
                as_from_scratch(&compiled, &mut engine, &accepted)
                    .unwrap_or_else(|e| panic!("{at}: {e}"));
                let mut leaked = accepted.clone();
                leaked.push("bump");
                as_from_scratch(&compiled, &mut engine, &leaked)
                    .expect_err("a reference with one more edit must differ");
            } else {
                assert_eq!(verdict, Verdict::Accepted, "{at}");
                accepted.push(turn);
                at_row_80 = match turn {
                    "seek" => true,
                    "seekTop" => false,
                    _ => at_row_80,
                };
            }
        }
        as_from_scratch(&compiled, &mut engine, &accepted).unwrap();
    }
    assert!(
        refused >= 30 && outside_the_window >= 10,
        "{refused} refusals, {outside_the_window} of a row outside the window"
    );
}
