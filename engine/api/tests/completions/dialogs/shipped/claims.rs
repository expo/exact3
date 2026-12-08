use super::host::*;
use super::SOURCE;
use exact_engine_api::{
    Acknowledgement, Answered, DialogAction, Engine, Event, Observation, Question, Verdict,
};
use exact_scene::{NativeEvent, Observed, Phase};
use exact_session::{
    api::{Answer, Op},
    client::Client,
    Started,
};

const DIALOG: &str = r#"component App
  state pressed = 0
  state closes = 0
  state tick = 0
  state reopen = false
  action showDialog
    showModal("confirm")
  action closeDialog
    close("confirm")
  action onClosed
    closes = closes + 1
    if reopen
      showModal("confirm")
  action onPress
    pressed = pressed + 1
  action tickLabel
    tick = tick + 1
  action reopenAfterClose
    reopen = true
  view
    column
      button press=showDialog testId="show"
        text "Show"
      button press=closeDialog testId="close"
        text "Close"
      button press=tickLabel testId="tick"
        text "Tick"
      button press=reopenAfterClose testId="reopen"
        text "Reopen after close"
      text `${tick}`
      scroll overflow="auto" width=64 height=32 testId="scroll"
        text "Scrollable" height=128
      column id="confirm" role="alertdialog" popover="manual" close=onClosed testId="confirm"
        text "Confirm"
        button press=onPress popovertarget="confirm" popovertargetaction="hide" testId="accept"
          text "Accept"
"#;

const ROUTED: &str = r#"routes nav
  tab home "/"
    next "/next"

component App
  action pushVisit
    nav = push(nav, "/next")
  view
    main navigationKey=`${top(nav).id}` testId="navigation"
      for tab in nav.tabs key=tab.name
        for entry in tab.stack key=entry.id
          column navigationKey=`${entry.id}`
            text entry.name
      button press=pushVisit testId="push"
        text "Push"
"#;

const COUNTER: &str = r#"component App
  state pressed = 0
  action increment
    pressed = pressed + 1
  view
    button press=increment testId="probe"
      text `${pressed}`
"#;

fn plan(source: &str) -> Vec<u8> {
    contract::compile(source).unwrap().encode()
}

fn both<T: std::fmt::Debug + PartialEq>(
    row: &str,
    expected: T,
    mut run: impl FnMut(Arrangement) -> T,
) {
    let mut failures = Vec::new();
    for arrangement in ARRANGEMENTS {
        let actual = run(arrangement);
        println!("CLAIM | {row} | {arrangement:?} | {actual:?}");
        if actual != expected {
            failures.push(arrangement);
        }
    }
    assert!(
        failures.is_empty(),
        "{row}: expected {expected:?} in {failures:?}"
    );
}

fn seed_dialog(_host: &mut Host, _seed: Option<&'static str>) {
    #[cfg(debug_assertions)]
    if let Some(seed) = _seed {
        _host.engine.seed_dialog_publisher(seed);
    }
}

fn ticks(host: &mut Host) {
    for _ in 0..2 {
        host.expect_press("tick");
        assert_eq!(host.publish(), Some(vec![]));
    }
}

#[test]
fn an_open_alert_drops_a_press_two_acknowledgements_late() {
    let plan = plan(DIALOG);
    both("1", (Verdict::Dropped, "0".into()), |arrangement| {
        let mut host = Host::new(&plan, arrangement);
        let dialog = host.command("show", DialogAction::ShowModal);
        host.report_stack(&[dialog]);
        let identity = host.identity();
        let captured = host.target("accept");
        // A host reports a press with the revision it is showing, so only a
        // report delayed by two acknowledgements is affected here.
        ticks(&mut host);
        let current = host.target("accept");
        assert_eq!(current.revision, captured.revision + 2);
        assert_eq!(current.generation, captured.generation);
        let verdict = host.shown_as(
            identity,
            captured,
            Event::Native {
                target: captured,
                kind: NativeEvent::Activate,
                request: 0,
                value: String::new(),
            },
        );
        (verdict, host.count("pressed"))
    });
}

#[test]
fn a_commanded_dismissal_survives_two_applied_revisions() {
    for retained in [8, 64] {
        let plan = plan(&format!(
            "{DIALOG}{}",
            "      text \"Retained\"\n".repeat(retained)
        ));
        both("2a", (Verdict::Accepted, "1".into()), |arrangement| {
            let mut host = Host::new(&plan, arrangement);
            let dialog = host.command("show", DialogAction::ShowModal);
            host.report_stack(&[dialog]);
            let opened = host.target("confirm");
            host.command("close", DialogAction::Close);
            let identity = host.identity();
            let captured = host.target("confirm");
            host.report_stack(&[]);
            ticks(&mut host);
            assert_eq!(host.target("confirm").revision, captured.revision + 2);
            #[cfg(debug_assertions)]
            host.engine.take_dialog_delivery_work();
            let start = std::time::Instant::now();
            let wrong_revision = Event::Native {
                target: opened,
                kind: NativeEvent::Close,
                request: 0,
                value: String::new(),
            };
            assert_eq!(
                host.shown_as(identity, opened, wrong_revision),
                Verdict::Dropped
            );
            assert_eq!(host.count("closes"), "0");
            let verdict = host.shown_as(
                identity,
                captured,
                Event::Native {
                    target: captured,
                    kind: NativeEvent::Close,
                    request: 0,
                    value: String::new(),
                },
            );
            #[cfg(debug_assertions)]
            assert_eq!(host.engine.take_dialog_delivery_work()[3], 2);
            println!(
                "dismissals in {arrangement:?} with {retained} retained rows: {:?}",
                start.elapsed()
            );
            (verdict, host.count("closes"))
        });
    }
}

#[test]
fn a_dismissal_cannot_close_the_next_presentation() {
    dismissal_cannot_close_next(None);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "2b: expected (Accepted, Dropped, \"1\")")]
fn checking_only_the_mounted_dialog_fails_the_dismissal_check() {
    dismissal_cannot_close_next(Some("presentation"));
}

fn dismissal_cannot_close_next(seed: Option<&'static str>) {
    let plan = plan(DIALOG);
    both(
        "2b",
        (Verdict::Accepted, Verdict::Dropped, "1".into()),
        |arrangement| {
            let mut host = Host::new(&plan, arrangement);
            seed_dialog(&mut host, seed);
            host.expect_press("reopen");
            let dialog = host.command("show", DialogAction::ShowModal);
            host.report_stack(&[dialog]);
            host.command("close", DialogAction::Close);
            let captured = host.target("confirm");
            let identity = host.identity();
            let event = Event::Native {
                target: captured,
                kind: NativeEvent::Close,
                request: 0,
                value: String::new(),
            };
            host.report_stack(&[]);
            let first = host.shown_as(identity, captured, event.clone());
            let commands = host.publish().unwrap_or_default();
            assert_eq!(commands.len(), usize::from(first == Verdict::Accepted));
            if let Some(command) = commands.first() {
                assert_eq!(
                    (command.target, command.action),
                    (dialog, DialogAction::ShowModal)
                );
                assert_eq!(host.target("confirm").revision, captured.revision + 1);
                host.report_stack(&[dialog]);
            }
            let second = host.shown_as(identity, captured, event);
            (first, second, host.count("closes"))
        },
    );
}

#[test]
#[ignore = "awaits the ordinary scroll entry carrying the issuing construction"]
fn the_captured_scroll_works_with_a_selected_dialog() {
    assert_eq!(captured_scroll(Arrangement::Ordinary), Verdict::Accepted);
}

#[test]
fn the_image_scroll_works_with_a_selected_dialog() {
    assert_eq!(captured_scroll(Arrangement::Image), Verdict::Accepted);
}

fn captured_scroll(arrangement: Arrangement) -> Verdict {
    let plan = plan(DIALOG);
    let mut host = Host::with_scroll(&plan, arrangement);
    let target = host.target("scroll");
    let value = b"12".to_vec();
    let record = Observation {
        session: SESSION,
        revision: target.revision,
        // The ordinary captured entry writes 1. The image entry uses its header.
        generation: match arrangement {
            Arrangement::Ordinary => 1,
            Arrangement::Image => host.generation(),
        },
        node: target.node,
        node_generation: target.generation,
        interaction: 0,
        kind: Observed::Scroll as u32,
        phase: Phase::Changed as u32,
        value_offset: 0,
        value_count: value.len() as u32,
    };
    match &host.publication {
        Publication::Ordinary(_) => host.input(Event::Observed { record, value }),
        Publication::Image(image, _) => {
            let resolved = image
                .scroll_target::<_, false>(&host.engine, target)
                .unwrap();
            host.engine.image_scroll(record, value, 12., resolved)
        }
    }
}

fn back_between_reopens_on_session(plan: Vec<u8>) -> (String, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let Started::New(worker) =
        exact_session::embed(dir.path(), move || session_engine(&plan)).unwrap()
    else {
        panic!("expected a new session")
    };
    let client = Client::connect(dir.path()).unwrap();
    let call = |op| {
        client
            .call(op)
            .unwrap_or_else(|error| panic!("{}", error.message))
    };
    let find = |test_id: &str| match call(Op::Sync(Question::Find {
        test_id: test_id.into(),
    })) {
        Answer::Answered(Answered::Node(Some(node))) => node,
        other => panic!("find {test_id}: {other:?}"),
    };
    let mut shown = exact_scene::Snapshot::default();
    let mut publish = || {
        let Answer::Revision(Ok(Some(revision))) = call(Op::TakeRevision) else {
            panic!("expected a revision")
        };
        shown.apply(&revision).unwrap();
        let h = shown.header;
        let stamp = Acknowledgement::new(h.session, h.revision, h.generation);
        assert!(matches!(
            call(Op::Acknowledge(stamp)),
            Answer::Verdict(Verdict::Accepted)
        ));
    };
    assert!(matches!(call(Op::Open("/".into())), Answer::Opened(Ok(_))));
    publish();
    assert!(matches!(
        call(Op::Input(Event::Press { node: find("push") })),
        Answer::Verdict(Verdict::Accepted)
    ));
    publish();
    assert!(matches!(
        call(Op::Input(Event::Text {
            node: find("field"),
            text: "dirty".into()
        })),
        Answer::Verdict(Verdict::Accepted)
    ));
    publish();
    let reopen = || match client.call(Op::Reopen(client.checkpoint())) {
        Ok(Answer::Url(url)) => url,
        Ok(other) => format!("{other:?}"),
        Err(error) => format!("{:?}: {}", error.code, error.message),
    };
    assert_eq!(reopen(), "/next");
    let back = call(Op::Input(Event::Back));
    let second = reopen();
    let count = match call(Op::Sync(Question::Text {
        node: find("counters"),
    })) {
        Answer::Answered(Answered::Texts(text)) => {
            text[0].split_whitespace().next().unwrap().to_owned()
        }
        other => panic!("read restored guard count: {other:?}"),
    };
    exact_session::close(dir.path()).unwrap();
    worker.join();
    let Answer::Verdict(back) = back else {
        panic!("{back:?}")
    };
    (format!("{back:?}"), second, count)
}

fn back_between_image_reopens(plan: &[u8]) -> (String, String, String) {
    // The standalone host reconstructs its companion from the recorded turns.
    // A reset retires the acknowledged presentation before a replacement take.
    let mut host = Host::new(plan, Arrangement::Image);
    host.next_dirty();
    let replay = || {
        let mut restored = Host::new(plan, Arrangement::Image);
        restored.next_dirty();
        assert_eq!(restored.engine.url(), host.engine.url());
        assert_eq!(restored.count("draft"), host.count("draft"));
        assert!(restored.engine.finish_journal_replay());
        restored.publication = Publication::Image(
            exact_engine_images::ImageScene::new(SESSION).unwrap(),
            Default::default(),
        );
        restored
    };
    let back = replay().input(Event::Back);
    let mut restored = replay();
    let replayed = restored.input(Event::Back);
    assert_eq!(
        replayed, back,
        "the second reopen replays the recorded Back"
    );
    (
        format!("{back:?}"),
        restored.engine.url(),
        restored.count("guards"),
    )
}

#[test]
fn back_between_reopens_reproduces_without_a_replacement_take() {
    let plan = plan(SOURCE);
    both(
        "4",
        ("Dropped".into(), "/next".into(), "0".into()),
        |arrangement| match arrangement {
            Arrangement::Ordinary => back_between_reopens_on_session(plan.clone()),
            Arrangement::Image => back_between_image_reopens(&plan),
        },
    );
}

#[test]
fn a_refused_label_revision_leaves_the_acknowledged_guard_in_place() {
    for retained in [8, 64] {
        let plan = plan(&format!(
            "{SOURCE}{}",
            "      text \"Retained\"\n".repeat(retained)
        ));
        both(
            "5",
            (Verdict::Accepted, "1".into(), "/next".into()),
            |arrangement| {
                let mut host = Host::new(&plan, arrangement);
                host.next_dirty();
                let observation = host.observation(17);
                let revision = host.target("navigation").revision;
                #[cfg(debug_assertions)]
                host.engine.take_image_navigation_work();
                let start = std::time::Instant::now();
                host.expect_press("tick");
                let verdict = match &mut host.publication {
                    Publication::Ordinary(_) => {
                        let h = host.engine.take_revision().unwrap().unwrap().header;
                        assert_eq!(h.revision, revision + 1);
                        host.engine.refuse(Acknowledgement::new(
                            h.session,
                            h.revision,
                            h.generation,
                        ))
                    }
                    Publication::Image(image, _) => {
                        let h = image
                            .take_with_access(&mut host.engine, None)
                            .unwrap()
                            .unwrap()
                            .header;
                        assert_eq!(h.revision, revision + 1);
                        image.refuse(Acknowledgement::new(h.session, h.revision, h.generation))
                    }
                };
                assert_eq!(verdict, Verdict::Accepted);
                let mut refused = observation.clone();
                let Event::Observed { record, .. } = &mut refused else {
                    unreachable!()
                };
                record.revision += 1;
                assert_eq!(host.input(refused), Verdict::Dropped);
                assert_eq!(host.count("guards"), "0");
                let back = host.input(observation.clone());
                assert_eq!(host.input(observation), Verdict::Dropped);
                #[cfg(debug_assertions)]
                {
                    let work = host.engine.take_image_navigation_work();
                    assert!(
                        work[0] <= 1 && work[1] == 0 && work[2] <= 5 && work[3] == 1,
                        "{work:?}"
                    );
                    println!(
                        "navigation after refusal in {arrangement:?} with {retained} retained rows: {work:?}"
                    );
                }
                println!(
                    "navigation after refusal in {arrangement:?} with {retained} retained rows: {:?}",
                    start.elapsed()
                );
                (back, host.count("guards"), host.engine.url())
            },
        );
    }
}

#[test]
#[ignore = "UIKit posts Event::Back through exact_clock_shown_back. See a_routed_image_link_and_completed_platform_pop_reach_the_engine in exact-apple-images."]
fn a_plain_publisher_accepts_the_completed_navigation() {
    assert_eq!(
        plain_navigation(Arrangement::Image),
        (Verdict::Accepted, "/".into())
    );
}

#[test]
fn the_ordinary_publisher_pops_an_unguarded_visit() {
    assert_eq!(
        plain_navigation(Arrangement::Ordinary),
        (Verdict::Accepted, "/".into())
    );
}

fn plain_navigation(arrangement: Arrangement) -> (Verdict, String) {
    let plan = plan(ROUTED);
    let mut host = Host::with_selection(&plan, arrangement, false);
    host.expect_press("push");
    assert_eq!(host.publish(), Some(vec![]));
    assert_eq!(host.engine.url(), "/next");
    let observation = host.observation(1);
    (host.input(observation), host.engine.url())
}

#[test]
fn a_plain_counter_does_no_dialog_work() {
    for retained in [1, 8] {
        let source = format!(
            "{COUNTER}{}",
            "      text \"Static\"\n".repeat(retained - 1)
        );
        let plan = plan(&source);
        for arrangement in ARRANGEMENTS {
            let mut host = Host::with_selection(&plan, arrangement, false);
            #[cfg(debug_assertions)]
            {
                host.engine.take_dialog_calls();
                host.engine.take_dialog_work();
                host.engine.take_dialog_delivery_work();
            }
            let start = std::time::Instant::now();
            host.expect_press("probe");
            let press_time = start.elapsed();
            assert_eq!(host.count("pressed"), "1");
            #[cfg(debug_assertions)]
            let press = (
                host.engine.take_dialog_calls(),
                host.engine.take_dialog_work(),
                host.engine.take_dialog_delivery_work(),
            );
            let start = std::time::Instant::now();
            assert_eq!(host.publish(), Some(vec![]));
            assert_eq!(host.publish(), None);
            let take_time = start.elapsed();
            let image_bytes = std::mem::size_of::<exact_engine_images::ImageScene>();
            println!(
                "CLAIM | 7 | {arrangement:?} | retained={retained} ImageScene={image_bytes}B press={press_time:?} take={take_time:?}"
            );
            #[cfg(debug_assertions)]
            {
                let take = (
                    host.engine.take_dialog_calls(),
                    host.engine.take_dialog_work(),
                    host.engine.take_dialog_delivery_work(),
                );
                let image = match &host.publication {
                    Publication::Ordinary(_) => None,
                    Publication::Image(image, _) => {
                        Some((image.work.get(), image.dialog_selection_reads()))
                    }
                };
                println!(
                    "CLAIM WORK | 7 | {arrangement:?} | retained={retained} press={press:?} take={take:?} image={image:?}"
                );
                assert_eq!(press, ([0; 3], [0; 5], [0; 6]));
                assert_eq!(take, ([0; 3], [0; 5], [0; 6]));
            }
        }
    }
}

#[path = "presentation_cases.rs"]
mod presentation_cases;
