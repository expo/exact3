use exact_engine_api::{
    Acknowledgement, Answered, DialogAction, DialogCommand, Engine, Event, Observation, Question,
    Verdict,
};
use exact_scene::{NativeEvent, Observed, Phase};
use exact_session::{
    api::{Answer, Op},
    client::Client,
    Started,
};

const SOURCE: &str = r#"routes nav
  tab home "/"
    next "/next"

component App
  state draft = ""
  state guards = 0
  state closes = 0
  state pressed = 0
  state tick = 0
  state inertGuard = false
  state inertPress = false
  state swap = false
  action pushVisit
    nav = push(nav, "/next")
  action edit(value: string)
    draft = value
  action guard
    guards = guards + 1
  action showDialog
    showModal("confirm")
  action closeDialog
    close("confirm")
  action onClosed
    closes = closes + 1
  action onPress
    pressed = pressed + 1
  action tickLabel
    tick = tick + 1
  action coverGuard
    inertGuard = true
  action coverPress
    inertPress = true
  action swapGuard
    swap = !swap
  view
    main navigationBack="guard" navigationKey=`${top(nav).id}` testId="navigation"
      for tab in nav.tabs key=tab.name
        for entry in tab.stack key=entry.id
          column navigationKey=`${entry.id}`
            if entry.name == "next" && draft != ""
              column inert=inertGuard
                button id=swap ? "other" : "guard" press=guard
                  text "Guard"
                button id=swap ? "guard" : "other" press=guard
                  text "Alternate guard"
            text entry.name
      input value=draft input=edit testId="field" aria-label="Draft"
      text draft testId="draft"
      text `${guards} ${closes} ${pressed} ${tick}` testId="counters"
      button press=pushVisit testId="push"
        text "Push"
      button press=showDialog testId="show"
        text "Show"
      button press=closeDialog testId="close"
        text "Close"
      button press=tickLabel testId="tick"
        text "Tick"
      button press=coverGuard testId="cover-guard"
        text "Cover guard"
      button press=coverPress testId="cover-press"
        text "Cover press"
      button press=swapGuard testId="swap"
        text "Swap guard"
      column inert=inertPress
        button press=onPress testId="probe"
          text "Probe"
      button commandfor="confirm" command="show-modal" testId="activate"
        text "Activate"
      dialog id="confirm" close=onClosed testId="confirm"
        text "Confirm"
        button commandfor="confirm" command="close" testId="accept"
          text "Accept"
"#;

#[path = "shipped/host.rs"]
mod host;
use host::*;

#[path = "shipped/claims.rs"]
mod claims;

type Case = fn(Host);
const CASES: [(&str, Case); 9] = [
    ("a native Back", native_back),
    ("b show acknowledgement", show_ack),
    ("c commanded dismissal", commanded_dismissal),
    ("d duplicate native dismissal", native_dismissal),
    ("e duplicate completed observation", duplicate_observation),
    (
        "e acknowledgement between deliveries",
        observation_across_ack,
    ),
    ("e refused admission can retry", observation_retry),
    ("g inert guard", inert_guard),
    ("h newly inert press", inert_press),
];

fn native_back(mut host: Host) {
    host.next_dirty();
    assert!(host.guarded_bit());
    assert_eq!(host.input(Event::Back), Verdict::Accepted, "dirty Back");
    assert_eq!(host.count("guards"), "1");
    assert_eq!(host.engine.url(), "/next");
    host.publish();
    assert_eq!(host.edit(""), Verdict::Accepted);
    host.publish();
    assert_eq!(host.input(Event::Back), Verdict::Accepted, "clean Back");
    assert_eq!(host.engine.url(), "/");
    assert_eq!(host.count("guards"), "1");
}

fn show_ack(mut host: Host) {
    host.command("show", DialogAction::ShowModal);
}

fn commanded_dismissal(mut host: Host) {
    let dialog = host.command("show", DialogAction::ShowModal);
    host.report_stack(&[dialog]);
    host.command("close", DialogAction::Close);
    assert_eq!(
        host.native("confirm", NativeEvent::Close),
        Verdict::Accepted
    );
    assert_eq!(host.count("closes"), "1");
    host.report_stack(&[]);
    assert_eq!(host.native("confirm", NativeEvent::Close), Verdict::Dropped);
    assert_eq!(host.count("closes"), "1");
}

fn native_dismissal(mut host: Host) {
    assert_eq!(
        host.native("activate", NativeEvent::Activate),
        Verdict::Accepted
    );
    let dialog = host.node("confirm");
    host.report_stack(&[dialog]);
    assert_eq!(
        host.native("confirm", NativeEvent::Close),
        Verdict::Accepted
    );
    host.report_stack(&[]);
    assert_eq!(host.native("confirm", NativeEvent::Close), Verdict::Dropped);
    assert_eq!(host.count("closes"), "1");
}

fn assert_one_attempt(host: &mut Host, observation: Event, between: Option<Acknowledgement>) {
    let first = host.input(observation.clone());
    if let Some(stamp) = between {
        assert_eq!(host.acknowledge(stamp), Ok(vec![]));
    }
    let duplicate = host.input(observation);
    assert_eq!(
        (first, duplicate, host.count("guards").as_str()),
        (Verdict::Accepted, Verdict::Dropped, "1"),
        "the completed interaction dispatches its guard once",
    );
}

fn duplicate_observation(mut host: Host) {
    host.next_dirty();
    let observation = host.observation(1);
    assert_one_attempt(&mut host, observation, None);
}

fn observation_across_ack(mut host: Host) {
    host.next_dirty();
    host.expect_press("tick");
    let stamp = host.apply().expect("unrelated label changed");
    let observation = host.observation(1);
    assert_one_attempt(&mut host, observation, Some(stamp));
}

fn observation_retry(mut host: Host) {
    host.next_dirty();
    let observation = host.observation(1);
    host.expect_press("swap");
    assert_eq!(host.input(observation.clone()), Verdict::Dropped);
    assert_eq!(host.count("guards"), "0");
    host.expect_press("swap");
    assert_eq!(
        host.input(observation),
        Verdict::Accepted,
        "retry against the restored guard"
    );
    assert_eq!(host.count("guards"), "1");
}

fn inert_guard(mut host: Host) {
    host.next_dirty();
    host.expect_press("cover-guard");
    host.publish();
    let guarded = host.guarded_bit();
    let back = host.input(Event::Back);
    assert_eq!(
        (
            guarded,
            back,
            host.engine.url().as_str(),
            host.count("guards").as_str()
        ),
        (false, Verdict::Accepted, "/", "0"),
        "an inert guard is absent from the entry and Back dispatch",
    );
}

fn inert_press(mut host: Host) {
    let target = host.target("probe");
    host.expect_press("cover-press");
    let verdict = host.shown(target, Event::Press { node: target.node });
    assert_eq!(
        (verdict, host.count("pressed").as_str()),
        (Verdict::Dropped, "0")
    );
}

fn journal_field(plan: &[u8], duplicate: bool) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let plan = plan.to_owned();
    let Started::New(worker) =
        exact_session::embed(dir.path(), move || session_engine(&plan)).unwrap()
    else {
        panic!("expected a new session")
    };
    let client = Client::connect(dir.path()).unwrap();
    let result = (|| {
        let call = |op| client.call(op).map_err(|error| error.message);
        let take = |shown: &mut exact_scene::Snapshot| -> Result<(), String> {
            let Answer::Revision(Ok(Some(revision))) = call(Op::TakeRevision)? else {
                return Err("expected a presentation".into());
            };
            let h = revision.header;
            shown.apply(&revision)?;
            let answer = call(Op::Acknowledge(Acknowledgement::new(
                h.session,
                h.revision,
                h.generation,
            )))?;
            if !matches!(answer, Answer::Verdict(Verdict::Accepted)) {
                return Err(format!("acknowledgement: {answer:?}"));
            }
            Ok(())
        };
        let find = |test_id: &str| -> Result<u32, String> {
            match call(Op::Sync(Question::Find {
                test_id: test_id.into(),
            }))? {
                Answer::Answered(Answered::Node(Some(node))) => Ok(node),
                other => Err(format!("find {test_id}: {other:?}")),
            }
        };
        let post = |event, expected| {
            let answer = call(Op::Input(event))?;
            match answer {
                Answer::Verdict(verdict) if verdict == expected => Ok(()),
                _ => Err(format!("expected input {expected:?}: {answer:?}")),
            }
        };
        if let Answer::Opened(Err(error)) = call(Op::Open("/".into()))? {
            return Err(format!("open: {error:?}"));
        }
        let mut shown = exact_scene::Snapshot::default();
        take(&mut shown)?;
        if duplicate {
            post(
                Event::Press {
                    node: find("push")?,
                },
                Verdict::Accepted,
            )?;
            take(&mut shown)?;
            post(
                Event::Text {
                    node: find("field")?,
                    text: "dirty".into(),
                },
                Verdict::Accepted,
            )?;
            take(&mut shown)?;
            let h = shown.header;
            let node = find("navigation")?;
            let record = Observation::new(
                SESSION,
                h.revision,
                h.generation,
                node,
                shown.item(node).unwrap().node.generation,
                1,
                Observed::Navigation as u32,
                Phase::Completed as u32,
            );
            let event = Event::Observed {
                record,
                value: Vec::new(),
            };
            post(event.clone(), Verdict::Accepted)?;
            post(event, Verdict::Dropped)?;
            if !matches!(call(Op::Reopen(client.checkpoint()))?, Answer::Url(url) if url == "/next")
            {
                return Err("reopen after a dropped duplicate must keep the guarded visit".into());
            }
            let value = call(Op::Sync(Question::Text {
                node: find("counters")?,
            }))?;
            return match value {
                Answer::Answered(Answered::Texts(text)) if text == ["1 0 0 0"] => Ok(()),
                other => Err(format!("guard count after reopening: {other:?}")),
            };
        }
        for text in ["first", "second"] {
            let node = find("field")?;
            let h = shown.header;
            let value = text.as_bytes().to_vec();
            let record = Observation {
                value_count: value.len() as u32,
                ..Observation::new(
                    SESSION,
                    h.revision,
                    h.generation,
                    node,
                    shown.item(node).unwrap().node.generation,
                    1,
                    Observed::Value as u32,
                    Phase::Completed as u32,
                )
            };
            post(Event::Observed { record, value }, Verdict::Accepted)?;
            take(&mut shown)?;
            match call(Op::Reopen(client.checkpoint()))? {
                Answer::Url(_) => {}
                other => return Err(format!("reopen after {text}: {other:?}")),
            }
            let generation = shown.header.generation;
            shown = exact_scene::Snapshot::default();
            take(&mut shown)?;
            assert_ne!(shown.header.generation, generation);
            let value = call(Op::Sync(Question::Text {
                node: find("draft")?,
            }))?;
            if !matches!(&value, Answer::Answered(Answered::Texts(texts)) if texts == &[text]) {
                return Err(format!("restored field after {text}: {value:?}"));
            }
        }
        Ok(())
    })();
    exact_session::close(dir.path()).unwrap();
    worker.join();
    result
}

fn image_reopen(plan: &[u8]) {
    let mut host = Host::new(plan, Arrangement::Image);
    for text in ["first", "second"] {
        assert_eq!(host.edit(text), Verdict::Accepted);
        host.publish();
        let checkpoint = document(&host);
        let journal = host.engine.turns(1);
        // Reopening reconstructs the engine and companion and replays the recorded field actions.
        host = Host::new(plan, Arrangement::Image);
        for turn in journal {
            let exact_engine_api::Cause::Event(Event::Text { node, text }) = turn.cause else {
                panic!("the image field turn must record its input");
            };
            assert_eq!(host.node("field"), node);
            assert_eq!(host.edit(&text), turn.verdict);
            host.publish();
        }
        assert_eq!(document(&host), checkpoint);
        assert_eq!(host.count("draft"), format!("\"{text}\""));
    }
}

#[test]
fn shipped_host_sequences() {
    let plan = contract::compile(SOURCE).unwrap().encode();
    let mut failed = Vec::new();
    let mut check = |case, arrangement, result: std::thread::Result<()>| match result {
        Ok(()) => println!("MATRIX | {case} | {arrangement:?} | pass"),
        Err(error) => {
            let reason = error
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| error.downcast_ref::<&str>().copied())
                .unwrap_or("test panicked");
            println!(
                "MATRIX | {case} | {arrangement:?} | {}",
                reason.replace('\n', " ")
            );
            failed.push((case, arrangement));
        }
    };
    for (case, run) in CASES {
        for arrangement in ARRANGEMENTS {
            check(
                case,
                arrangement,
                std::panic::catch_unwind(|| run(Host::new(&plan, arrangement))),
            );
        }
    }
    check(
        "f edit, checkpoint and reopen twice",
        Arrangement::Ordinary,
        std::panic::catch_unwind(|| journal_field(&plan, false).unwrap()),
    );
    check(
        "f edit, checkpoint and reopen twice",
        Arrangement::Image,
        std::panic::catch_unwind(|| image_reopen(&plan)),
    );
    check(
        "e reopen after a duplicate",
        Arrangement::Ordinary,
        std::panic::catch_unwind(|| journal_field(&plan, true).unwrap()),
    );
    assert!(failed.is_empty(), "{failed:?}");
}

#[derive(Clone, Copy)]
enum Action {
    Press(&'static str),
    Type(&'static str),
    Back,
    Dismiss,
    AcceptSheet,
    CompletePop,
}

fn generated_actions(bits: usize) -> [Action; 6] {
    use Action::*;
    let choices = [
        [Press("show"), Press("tick")],
        [Dismiss, AcceptSheet],
        [Type(""), Type("changed")],
        [Back, Press("close")],
        [Press("show"), Press("tick")],
        [CompletePop, Back],
    ];
    std::array::from_fn(|i| choices[i][(bits >> i) & 1])
}

#[derive(PartialEq)]
struct Outcome {
    verdicts: Vec<Verdict>,
    commands: Vec<DialogCommand>,
    handlers: [String; 3],
    url: String,
    document: serde_json::Value,
}

fn document(host: &Host) -> serde_json::Value {
    use serde_json::{json, to_value};
    match &host.publication {
        Publication::Ordinary(shown) => {
            let tables = shown.tables();
            let nodes: Vec<_> = tables
                .items
                .iter()
                .map(|item| (&item.node, &item.children))
                .collect();
            json!([tables.roots, nodes, tables.sides])
        }
        Publication::Image(_, shown) => {
            let tables = shown.tables();
            let nodes: Vec<_> = tables
                .items
                .iter()
                .map(|item| (&item.node, &item.children))
                .collect();
            let mut sides = to_value(tables.sides).unwrap();
            let sides = sides.as_object_mut().unwrap();
            for extension in ["images", "imagery"] {
                assert!(sides
                    .remove(extension)
                    .is_some_and(|value| value.as_object().unwrap().is_empty()));
            }
            json!([tables.roots, nodes, sides])
        }
    }
}

fn generated_outcome(plan: &[u8], arrangement: Arrangement, actions: [Action; 6]) -> Outcome {
    let mut host = Host::new(plan, arrangement);
    host.next_dirty();
    let dialog = host.node("confirm");
    let mut verdicts = Vec::new();
    let mut commands = Vec::new();
    let mut open = false;
    for action in actions {
        match action {
            Action::Press(id) => verdicts.push(host.press(id)),
            Action::Type(text) => verdicts.push(host.edit(text)),
            Action::Back => verdicts.push(host.input(Event::Back)),
            Action::Dismiss if open => {
                verdicts.push(host.native("confirm", NativeEvent::Close));
                open = false;
                host.report_stack(&[]);
            }
            Action::AcceptSheet if open => {
                verdicts.push(host.native("accept", NativeEvent::Activate));
                verdicts.push(host.native("confirm", NativeEvent::Close));
                open = false;
                host.report_stack(&[]);
            }
            Action::Dismiss | Action::AcceptSheet => {}
            Action::CompletePop => {
                let event = host.observation(1);
                verdicts.push(host.input(event.clone()));
                verdicts.push(host.input(event));
            }
        };
        for command in host.publish().into_iter().flatten() {
            match command.action {
                DialogAction::ShowModal => {
                    open = true;
                    host.report_stack(&[dialog]);
                }
                DialogAction::Close => {
                    verdicts.push(host.native("confirm", NativeEvent::Close));
                    open = false;
                    host.report_stack(&[]);
                }
                action => panic!("unexpected dialog action {action:?}"),
            }
            commands.push(command);
        }
        host.publish();
    }
    Outcome {
        verdicts,
        commands,
        handlers: ["guards", "closes", "pressed"].map(|name| host.count(name)),
        url: host.engine.url(),
        document: document(&host),
    }
}

#[test]
fn generated_shipped_host_sequences() {
    let plan = contract::compile(SOURCE).unwrap().encode();
    let started = std::time::Instant::now();
    let mut mismatches = Vec::new();
    for bits in 0..64 {
        let actions = generated_actions(bits);
        let ordinary = generated_outcome(&plan, Arrangement::Ordinary, actions);
        let image = generated_outcome(&plan, Arrangement::Image, actions);
        if ordinary != image {
            mismatches.push((
                bits,
                ordinary.verdicts != image.verdicts,
                ordinary.commands != image.commands,
                ordinary.handlers != image.handlers,
                ordinary.url != image.url,
                ordinary.document != image.document,
            ));
        }
    }
    println!(
        "64 generated host sequences in {:?}; differing sequences: {:?} (verdict, commands, handlers, URL, document)",
        started.elapsed(),
        mismatches,
    );
    assert!(mismatches.is_empty());
}

#[test]
fn a_newly_inert_press_cannot_show_an_unrouted_dialog() {
    let plan = contract::compile(
        r#"component App
  state inertParent = false
  state pressed = 0
  action cover
    inertParent = true
  action show
    pressed = pressed + 1
    showModal("confirm")
  view
    column
      button press=cover testId="cover-press"
        text "Cover"
      column inert=inertParent
        button press=show testId="probe"
          text "Show"
      dialog id="confirm" testId="confirm"
        text "Confirm"
"#,
    )
    .unwrap()
    .encode();
    for arrangement in ARRANGEMENTS {
        let mut host = Host::new(&plan, arrangement);
        let target = host.target("probe");
        host.expect_press("cover-press");
        assert_eq!(
            host.shown(target, Event::Press { node: target.node }),
            Verdict::Dropped
        );
        assert_eq!(host.count("pressed"), "0");
        assert_eq!(host.publish(), Some(vec![]));
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_shipping_faults_fail_the_host_cases() {
    let plan = contract::compile(SOURCE).unwrap().encode();
    for (seed, arrangement, run, expected) in [
        (
            "ordinary back",
            Arrangement::Image,
            native_back as Case,
            "dirty Back",
        ),
        (
            "interaction",
            Arrangement::Ordinary,
            observation_across_ack,
            "dispatches its guard once",
        ),
        (
            "interaction",
            Arrangement::Image,
            observation_across_ack,
            "dispatches its guard once",
        ),
        (
            "record dropped navigation",
            Arrangement::Ordinary,
            observation_retry,
            "retry against the restored guard",
        ),
        (
            "record dropped navigation",
            Arrangement::Image,
            observation_retry,
            "retry against the restored guard",
        ),
        (
            "inert guard",
            Arrangement::Ordinary,
            inert_guard,
            "an inert guard is absent",
        ),
        (
            "inert guard",
            Arrangement::Image,
            inert_guard,
            "an inert guard is absent",
        ),
    ] {
        let mut host = Host::new(&plan, arrangement);
        host.engine.seed_dialog_publisher(seed);
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(host)))
            .expect_err("the shipping case accepted the seeded fault");
        let why = failure
            .downcast_ref::<String>()
            .expect("an assertion must refuse the fault");
        assert!(why.contains(expected), "{seed} {arrangement:?}: {why}");
        println!("{seed} {arrangement:?}: {expected}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn shipped_navigation_work_follows_the_observation_and_ancestry() {
    for retained in [8, 64] {
        let source = format!("{SOURCE}{}", "      text \"Retained\"\n".repeat(retained));
        let plan = contract::compile(&source).unwrap().encode();
        for arrangement in ARRANGEMENTS {
            for seed in [None, Some("navigation walk")] {
                if seed.is_some() && matches!(arrangement, Arrangement::Ordinary) {
                    continue;
                }
                let mut host = Host::new(&plan, arrangement);
                host.next_dirty();
                host.expect_press("tick");
                let stamp = host.apply().expect("the unrelated label changed");
                let observation = host.observation(1);
                if let Some(seed) = seed {
                    host.engine.seed_dialog_publisher(seed);
                }
                host.engine.take_image_navigation_work();
                let start = std::time::Instant::now();
                assert_one_attempt(&mut host, observation, Some(stamp));
                let [prepared, settled, reads, attempts] = host.engine.take_image_navigation_work();
                let bounded = prepared == 0 && settled <= 1 && reads <= 5 && attempts == 1;
                assert_eq!(
                    bounded,
                    seed.is_none(),
                    "{arrangement:?}, {retained} rows: {reads} reads and {attempts} attempts"
                );
                println!("{arrangement:?}, {retained} rows, {seed:?}: {prepared} prepared, {settled} settled, {reads} reads and {attempts} attempts in {:?}", start.elapsed());
            }
            let mut host = Host::new(&plan, arrangement);
            host.next_dirty();
            host.expect_press("cover-guard");
            host.publish();
            host.engine.take_dialog_delivery_work();
            let start = std::time::Instant::now();
            assert_eq!(host.input(Event::Back), Verdict::Accepted);
            assert_eq!(host.engine.url(), "/");
            let work = host.engine.take_dialog_delivery_work();
            assert_eq!(work[4], 1);
            assert!(work[5] <= 12, "{arrangement:?}, {retained} rows: {work:?}");
            println!(
                "{arrangement:?}, {retained} rows: inert guard {work:?} in {:?}",
                start.elapsed()
            );
        }
    }
}
