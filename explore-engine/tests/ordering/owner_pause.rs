use super::{Probe, Timed, compile, timed};
use crate::findings;
use exact_engine_api::{Cause, Deadlines, Engine, Event, Verdict};
use exact_explore_engine::{Harness, Subject};
use exact_explore_runner::Prepared;
use exact_model::{
    Answer, Command, Completion, DoorSubject, Life, PressMode, Schedule, Verdict as ModelVerdict,
    fixtures::Fixture,
};
use exact_plan::Plan;
use exact_scene::Text;

#[derive(Clone, Copy)]
enum WorkLifetime {
    Root,
    RootClearedOnCover,
    Visit,
    VisitHoldingRead,
}

fn routed_plan(lifetime: WorkLifetime) -> Plan {
    let visit_gated = matches!(
        lifetime,
        WorkLifetime::Visit | WorkLifetime::VisitHoldingRead
    );
    let visit_gate = r#"started and top(nav).name == "entry""#;
    let task_gate = if visit_gated { visit_gate } else { "started" };
    let read_gate = if matches!(lifetime, WorkLifetime::Visit) {
        visit_gate
    } else {
        "started"
    };
    let key = if visit_gated { "top(nav).id" } else { "1" };
    let clear_send = if visit_gated {
        "    saved = none\n"
    } else {
        ""
    };
    let stop_on_cover = if matches!(lifetime, WorkLifetime::RootClearedOnCover) {
        "    started = false\n"
    } else {
        ""
    };
    compile(&format!(
        r#"shape Answer
  enabled: bool
source read() as shape Answer
  url "https://fixture.example/read"
source save() as shape Answer
  url "https://fixture.example/save"
routes nav
  home "/"
    entry "/entry"
    cover "/cover"
component App
  state started = false
  state ticks = 0
  state sends = 0
  resource answer = read() when {read_gate} as shape Answer else empty()
  mutation saved as shape Answer then savedAnswer
  action savedAnswer
    sends = sends + 1
  action homeToEntry
    nav = push(nav, path("entry"))
  action entryToCover
    nav = push(nav, path("cover"))
{clear_send}{stop_on_cover}  action popEntry
    nav = back(nav)
{clear_send}  action start
    started = true
    send saved = save()
  action tick
    ticks = ticks + 1
  task alarm when {task_gate} key={key}
    after(5, tick)
  view
    column navigationBack="back"
      for visit in stack(nav) key=visit.id
        column navigationKey=`${{visit.id}}`
          if visit.name == "home"
            button "Entry" press=homeToEntry
          if visit.name == "entry"
            button "Start" press=start
            button "Cover" press=entryToCover
            button "Pop" press=popEntry
          text `${{visit.name}}:${{ticks}}/${{answer.enabled}}/${{sends}}`
"#
    ))
}

#[test]
fn routed_visit_work_uses_the_session_root() {
    check_routed_work(&routed_plan(WorkLifetime::Root)).unwrap();

    let stopped = check_routed_work(&routed_plan(WorkLifetime::RootClearedOnCover)).unwrap_err();
    assert_eq!(stopped, "cover: the timer is no longer armed");
    println!("engine seed refused: {stopped}");
}

#[test]
fn owner_pause_holds_child_replies_only_in_the_model() {
    let table = findings();
    let mut rows = table["contract"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["name"].as_str() == Some("owner-pause"));
    let row = rows
        .next()
        .expect("owner pause must name a contracted difference");
    assert!(rows.next().is_none(), "duplicate owner-pause contract");
    assert_eq!(
        row["test"].as_str(),
        Some(stringify!(
            owner_pause_holds_child_replies_only_in_the_model
        ))
    );
    check_compiler_refusals(row["compiler_check"].as_str().unwrap());
    assert_eq!(
        row["model_check"].as_str(),
        Some("cargo test -p exact-model refusal_at_the_door_consumes_nothing")
    );

    let fixtures = row["fixtures"].as_array().unwrap();
    assert!(!fixtures.is_empty());
    for id in fixtures {
        let id = u16::try_from(id.as_integer().unwrap()).unwrap();
        let app = Fixture::from_id(id).unwrap();
        let commands = |key: &str| {
            let tail = row[key].as_str().unwrap();
            Schedule::from_text(&format!("exact-schedule 2 {id} 0\n{tail}"))
                .unwrap()
                .commands
        };
        let schedule = commands("schedule");
        let control = commands("control");
        assert_eq!(control.as_slice(), &schedule[3..]);
        check_model_pause(app, &schedule, false).unwrap();
        assert_control_lands(model_with_work(app).step(control[0].clone()));

        let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
        let mut engine = engine_with_setup(&harness, app);
        assert_pause_refused(&mut engine, schedule[0].clone());
        assert_control_lands(engine.try_step(control[0].clone()).unwrap());
        assert_eq!(engine.not_driven(), None);
        println!("{app:?}: the engine refuses owner pause and accepts the original work");

        if app == Fixture::RetiredReply {
            // The pause never applied. The unseeded schedule and
            // refusal_at_the_door_consumes_nothing pin delivery to a paused owner.
            let offered = check_model_pause(app, &schedule, true).unwrap_err();
            assert_eq!(
                offered,
                "hidden owner's reply: expected OwnerPaused, got Accepted"
            );
            println!("pause-never-applied seed refused: {offered}");
        }
    }
}

fn engine_with_setup(harness: &Harness, app: Fixture) -> Subject<'_> {
    let mut engine = harness.subject(PressMode::Posted);
    for command in app.setup() {
        engine.try_step(command).unwrap();
        assert!(
            engine.problems().is_empty(),
            "{app:?}: {:?}",
            engine.problems()
        );
    }
    engine
}

fn assert_pause_refused(engine: &mut Subject<'_>, pause: Command) {
    let before = engine.observe();
    let records = engine.records();
    let refusal = engine.try_step(pause).unwrap_err();
    assert_eq!(refusal.lacks, "Engine has no entry to pause one owner");
    assert_eq!(engine.observe(), before);
    assert_eq!(engine.records(), records);
}

fn assert_control_lands(response: exact_model::Response) {
    assert_eq!(response.verdict, ModelVerdict::Accepted);
    assert_eq!(response.observation.state[&0], 1);
}

#[test]
fn owner_pause_fixtures_without_issued_child_replies() {
    let table = findings();
    let row = table["contract"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"].as_str() == Some("owner-pause-without-child-work"))
        .expect("owner pause without child work must name a contracted difference");
    assert_eq!(
        row["test"].as_str(),
        Some(stringify!(
            owner_pause_fixtures_without_issued_child_replies
        ))
    );
    check_compiler_refusals(row["compiler_check"].as_str().unwrap());
    let listed = row["fixtures"].as_array().unwrap().iter();
    let listed: Vec<_> = listed.map(|id| id.as_integer().unwrap()).collect();
    let pinned = [
        (Fixture::Counter, false),
        (Fixture::Durable, true),
        (Fixture::RefusedCommit, false),
        (Fixture::Unrecoverable, true),
        (Fixture::DurableOrdered, true),
    ];
    let ids: Vec<_> = pinned.iter().map(|(app, _)| *app as i64).collect();
    assert_eq!(listed, ids, "the record lists the fixtures this test pins");
    for (app, _) in pinned {
        model_pause_holds_the_senders_press(app, PauseSeed::None)
            .unwrap_or_else(|why| panic!("{app:?}: {why}"));
    }
    // Seed: a model whose pause answers Accepted and leaves the owner active.
    let seeded =
        model_pause_holds_the_senders_press(Fixture::Counter, PauseSeed::NoOp).unwrap_err();
    assert_eq!(seeded, "the model's pause left owner 3 Some(Active)");
    println!("no-op pause seed refused: {seeded}");
    // Seed: a model whose drain answers Idle and keeps the paused owner's press.
    let seeded =
        model_pause_holds_the_senders_press(Fixture::Counter, PauseSeed::IdleDrain).unwrap_err();
    assert_eq!(
        seeded,
        "the paused owner's drain answers Idle, not OwnerPaused"
    );
    println!("idle-drain seed refused: {seeded}");
    for (app, root_work) in pinned {
        let pause = Command::Life {
            owner: 3,
            life: Life::HiddenPaused,
        };
        let mut model = model_with_work(app);
        let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
        let mut engine = engine_with_setup(&harness, app);
        assert_pause_refused(&mut engine, pause.clone());
        assert_eq!(model.step(pause).verdict, ModelVerdict::Accepted);
        if root_work {
            let issued = model.observe().outbox;
            assert_eq!(issued.len(), 1);
            let identity = &issued[0].identity;
            assert_eq!(identity.owner, 0);
            let reply = Command::Deliver {
                ticket: identity.ticket,
                completion: Completion {
                    sequence: 0,
                    answer: Answer::Value(1),
                },
            };
            assert_control_lands(model.step(reply.clone()));
            assert_control_lands(engine.try_step(reply).unwrap());
            assert_eq!(engine.not_driven(), None);
            println!("{app:?}: the root reply lands on both sides");
        } else {
            assert!(model.observe().outbox.is_empty());
            assert!(engine.observe().outbox.is_empty());
            println!("{app:?}: no issued reply in either fixture's setup");
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum PauseSeed {
    None,
    /// The pause answers Accepted and leaves the owner active.
    NoOp,
    /// The drain answers Idle and keeps the press.
    IdleDrain,
}

/// What the model's pause does on a fixture with no child-issued work: the
/// owner is paused, the press it queued before the pause is held through a
/// drain that answers OwnerPaused, and it runs once the owner is active again.
fn model_pause_holds_the_senders_press(app: Fixture, seed: PauseSeed) -> Result<(), String> {
    let mut model = model_with_work(app);
    let press = Command::Call {
        call: exact_model::Call::Posted,
        owner: 3,
        action: 0,
    };
    let queued = model.step(press).verdict;
    if queued != ModelVerdict::Queued {
        return Err(format!("the sender's press answers {queued:?}"));
    }
    let state = model.observe().state;
    if seed != PauseSeed::NoOp {
        let pause = Command::Life {
            owner: 3,
            life: Life::HiddenPaused,
        };
        assert_eq!(model.step(pause).verdict, ModelVerdict::Accepted);
    }
    let owners = model.observe().owners;
    let life = owners
        .iter()
        .find(|owner| owner.id == 3)
        .map(|owner| owner.life);
    if life != Some(Life::HiddenPaused) {
        return Err(format!("the model's pause left owner 3 {life:?}"));
    }
    let held = match seed {
        PauseSeed::IdleDrain => ModelVerdict::Idle,
        _ => model.step(Command::Drain).verdict,
    };
    if model.observe().state != state || model.observe().queued.is_empty() {
        return Err(format!(
            "the paused owner's press ran at the drain: {held:?}"
        ));
    }
    if held != ModelVerdict::OwnerPaused {
        return Err(format!(
            "the paused owner's drain answers {held:?}, not OwnerPaused"
        ));
    }
    let active = Command::Life {
        owner: 3,
        life: Life::Active,
    };
    assert_eq!(model.step(active).verdict, ModelVerdict::Accepted);
    let ran = model.step(Command::Drain).verdict;
    if ran != ModelVerdict::Accepted || !model.observe().queued.is_empty() {
        return Err(format!(
            "the held press answers {ran:?} after the owner is active"
        ));
    }
    println!("{app:?}: the paused owner's press is held ({held:?}) and runs once active");
    Ok(())
}

fn check_compiler_refusals(check: &str) {
    // A child's mutation is a root row of its use's own, lifted only where
    // no view unmounts it, so no view pauses it; a child's task is refused.
    for (kind, source, id, message) in [
        (
            "mutation",
            "component A\n  state on = true\n  view\n    if on\n      Composer()\ncomponent Composer\n  mutation sent as shape string\n  view\n    text \"x\"\n",
            "syntax-child-request-place",
            "`Composer` owns mutation `sent`, and this use sits under an `if`",
        ),
        (
            "task",
            "component A\n  view\n    Sheet()\ncomponent Sheet\n  state n = 0\n  task reveal mount\n    after(1, bump)\n  action bump\n    n = n + 1\n  view\n    text \"x\"\n",
            "type-child-resource",
            "only the root, the root file's first component (`A`), may declare a `task`: a timer is the app's; `Sheet` is a child",
        ),
    ] {
        let file = contract_syntax::parse(source).unwrap();
        let error = contract_types::check(&file, contract_lower::tags::style)
            .err()
            .unwrap_or_else(|| {
                panic!("compiler admitted a child {kind}; reopen owner pause ({check})")
            });
        assert_eq!(error.id, id);
        assert!(error.message.starts_with(message), "{}", error.message);
        println!("{kind} compiler refusal [{}]: {}", error.id, error.message);
    }
}

fn model_with_work(app: Fixture) -> exact_model::Model<Fixture> {
    let mut model = app.model();
    for command in app.setup() {
        model.step(command);
    }
    model
}

fn check_model_pause(
    app: Fixture,
    commands: &[Command],
    pause_never_applied: bool,
) -> Result<(), String> {
    let [
        Command::Life {
            owner,
            life: Life::HiddenPaused,
        },
        offer @ Command::Deliver { ticket, .. },
        resume @ Command::Life {
            owner: resumed,
            life: Life::Active,
        },
        retry,
    ] = commands
    else {
        panic!("the schedule must pause, offer the reply, resume and retry");
    };
    assert_eq!(resumed, owner);
    assert_eq!(retry, offer);
    let mut model = model_with_work(app);
    let issued = model.observe().outbox;
    assert_ne!(*owner, 0);
    assert!(
        issued
            .iter()
            .any(|work| work.identity.owner == *owner && work.identity.ticket == *ticket),
        "{app:?}: ticket {ticket} must belong to child {owner}"
    );
    let pause = if pause_never_applied {
        Command::Life {
            owner: *owner,
            life: Life::HiddenKept,
        }
    } else {
        commands[0].clone()
    };
    assert_eq!(model.step(pause).verdict, ModelVerdict::Accepted);
    assert!(model.records().last().unwrap().released.is_empty());
    let before = model.observe();
    let response = model.step(offer.clone());
    if response.verdict != ModelVerdict::OwnerPaused {
        return Err(format!(
            "hidden owner's reply: expected OwnerPaused, got {:?}",
            response.verdict
        ));
    }
    assert_eq!(response.observation, before);
    assert_eq!(before.state[&0], 0);
    let resumed = model.step(resume.clone());
    assert_eq!(resumed.verdict, ModelVerdict::Accepted);
    assert!(resumed.records.last().unwrap().released.is_empty());
    assert_control_lands(model.step(retry.clone()));
    let duplicate = if app == Fixture::Subscription {
        ModelVerdict::OutOfOrder
    } else {
        ModelVerdict::Consumed
    };
    assert_eq!(model.step(retry.clone()).verdict, duplicate);
    println!(
        "{app:?} model owner {owner}: OwnerPaused, then Accepted on the original ticket {ticket}"
    );
    Ok(())
}

fn visits(probe: &Probe<Timed>) -> Vec<u64> {
    probe
        .shown
        .entries()
        .into_iter()
        .map(|(entry, _)| entry.visit)
        .collect()
}

fn check_routed_work(plan: &Plan) -> Result<(), String> {
    for (cover, remove, top) in [
        (false, false, "entry"),
        (true, false, "cover"),
        (true, true, "home"),
    ] {
        let mut probe = Probe::new(timed(plan));
        probe.show();
        probe.raw("Entry");
        probe.run_inputs();
        let entry = *visits(&probe).last().unwrap();
        assert_eq!(probe.engine.url(), "/entry");
        probe.raw("Start");
        probe.run_inputs();
        let arm = probe.engine.armed_deadline().expect("start armed a timer");
        let mut work = probe.engine.take_work();
        work.sort_by(|left, right| left.url.cmp(&right.url));
        assert_eq!(
            work.iter()
                .map(|work| work.url.as_str())
                .collect::<Vec<_>>(),
            [
                "https://fixture.example/read",
                "https://fixture.example/save"
            ]
        );

        if cover {
            probe.raw("Cover");
            probe.run_inputs();
            assert_eq!(probe.engine.url(), "/cover");
        }
        if remove {
            for url in ["/entry", "/"] {
                assert_eq!(probe.engine.post(Event::Back), Verdict::Queued);
                probe.run_inputs();
                assert_eq!(probe.engine.url(), url);
            }
        }
        let list = visits(&probe);
        assert_eq!(
            list.len(),
            if remove {
                1
            } else if cover {
                3
            } else {
                2
            }
        );
        assert_eq!(list.contains(&entry), !remove);
        let Some(current) = probe.engine.armed_deadline() else {
            return Err(format!("{top}: the timer is no longer armed"));
        };
        assert!(probe.engine.take_cancelled().is_empty());
        assert_eq!(stamp(&probe, top), "0/false/0");

        let old_arm = if cover {
            let verdict = probe.engine.post_deadline(arm, arm.time.at_ms);
            assert_eq!(verdict, Verdict::OwnerGone);
            assert!(probe.engine.turns(probe.next).is_empty());
            assert!(probe.engine.take_revision().unwrap().is_none());
            Some(verdict)
        } else {
            None
        };
        assert_eq!(current.time.at_ms, arm.time.at_ms);
        assert_eq!(current.owner == arm.owner, !cover);

        let wakes = probe.next;
        let posted = probe.engine.post_deadline(current, current.time.at_ms);
        assert_eq!(posted, Verdict::Queued);
        let fired = probe.engine.run();
        assert_eq!(fired, Verdict::Accepted);
        probe.collect();
        assert!(matches!(
            probe.journal.last().unwrap().cause,
            Cause::ClockFired(_)
        ));
        assert_eq!(probe.next - wakes, 1);
        assert!(probe.engine.deadline().is_none());
        probe.show();
        assert_eq!(stamp(&probe, top), "1/false/0");

        let mut replies = Vec::new();
        for work in work {
            let verdict = probe
                .engine
                .deliver(&work.capability, super::fixture_reply());
            assert_eq!(verdict, Verdict::Accepted);
            replies.push(verdict);
            probe.show();
        }
        assert_eq!(stamp(&probe, top), "1/true/1");
        assert!(probe.engine.take_work().is_empty());
        println!(
            "{top}, retained={}, old arm={old_arm:?}, timer={posted:?}/{fired:?}, replies={replies:?}, shown={}",
            !remove,
            stamp(&probe, top)
        );
        if cover && !remove {
            assert_eq!(probe.engine.post(Event::Back), Verdict::Queued);
            probe.run_inputs();
            assert_eq!(probe.engine.url(), "/entry");
            assert_eq!(*visits(&probe).last().unwrap(), entry);
            assert_eq!(stamp(&probe, "entry"), "1/true/1");
        }
    }
    Ok(())
}

fn stamp(probe: &Probe<Timed>, page: &str) -> String {
    let prefix = format!("{page}:");
    probe
        .shown
        .reading_order()
        .into_iter()
        .filter_map(|node| probe.shown.row::<Text>(node))
        .find_map(|(_, text)| text.as_str().strip_prefix(&prefix))
        .expect("current page shows the work's state")
        .to_owned()
}

#[derive(Clone, Copy, Debug)]
enum VisitChange {
    Cover,
    Pop,
    Uncover,
}

#[test]
fn visit_gates_cancel_work_and_reopen_with_fresh_authority() {
    let plan = routed_plan(WorkLifetime::Visit);
    for change in [VisitChange::Cover, VisitChange::Pop, VisitChange::Uncover] {
        check_visit_gate(&plan, change).unwrap();
    }
}

#[test]
fn a_read_held_until_uncover_is_refused_by_the_check() {
    let plan = routed_plan(WorkLifetime::VisitHoldingRead);
    let held = check_visit_gate(&plan, VisitChange::Uncover).unwrap_err();
    assert_eq!(
        held,
        "Uncover: original read reply: expected Cancelled, got Accepted"
    );
    println!("held-reply seed refused: {held}");
}

fn check_visit_gate(plan: &Plan, change: VisitChange) -> Result<(), String> {
    let mut probe = Probe::new(timed(plan));
    probe.show();
    probe.raw("Entry");
    probe.run_inputs();
    let visit = *visits(&probe).last().unwrap();
    probe.raw("Start");
    probe.run_inputs();
    let arm = probe.engine.armed_deadline().expect("start armed a timer");
    let mut work = probe.engine.take_work();
    work.sort_by(|left, right| left.url.cmp(&right.url));
    let [read, save] = work.as_slice() else {
        panic!("start must issue one read and one save");
    };
    assert_eq!(read.url, "https://fixture.example/read");
    assert_eq!(save.url, "https://fixture.example/save");

    match change {
        VisitChange::Pop => {
            probe.raw("Pop");
            probe.run_inputs();
            assert_eq!(probe.engine.url(), "/");
        }
        VisitChange::Cover | VisitChange::Uncover => {
            probe.raw("Cover");
            probe.run_inputs();
            assert_eq!(probe.engine.url(), "/cover");
        }
    }
    assert_eq!(
        visits(&probe).contains(&visit),
        !matches!(change, VisitChange::Pop)
    );
    let closed_deadline = probe.engine.armed_deadline();
    let mut cancelled = probe.engine.take_cancelled();
    cancelled.sort_unstable();
    let mut original = [read, save].map(|request| Timed::info(&request.capability).ticket);
    original.sort_unstable();
    assert!(probe.engine.take_work().is_empty());
    let uncover = matches!(change, VisitChange::Uncover);
    if !uncover && closed_deadline.is_some() {
        return Err(format!("{change:?}: the timer is still armed"));
    }
    let old_arm = probe.engine.post_deadline(arm, arm.time.at_ms);
    assert_eq!(old_arm, Verdict::OwnerGone);
    assert!(!probe.engine.completions_held());
    assert_eq!(
        stamp(
            &probe,
            if matches!(change, VisitChange::Pop) {
                "home"
            } else {
                "cover"
            }
        ),
        "0/false/0"
    );
    if uncover {
        assert_eq!(probe.engine.post(Event::Back), Verdict::Queued);
        probe.run_inputs();
        assert_eq!(probe.engine.url(), "/entry");
        assert_eq!(*visits(&probe).last().unwrap(), visit);
    }
    let before = probe.next;
    let mut replies = Vec::new();
    for request in [read, save] {
        let verdict = probe
            .engine
            .deliver(&request.capability, super::fixture_reply());
        if verdict != Verdict::Cancelled {
            let kind = if request.url == read.url {
                "read"
            } else {
                "save"
            };
            return Err(format!(
                "{change:?}: original {kind} reply: expected Cancelled, got {verdict:?}"
            ));
        }
        replies.push(verdict);
    }
    assert!(
        closed_deadline.is_none(),
        "{change:?}: the timer is still armed"
    );
    assert_eq!(cancelled, original);
    let refusals = probe.engine.turns(before);
    assert_eq!(refusals.len(), original.len());
    for turn in refusals {
        assert_eq!(turn.verdict, Verdict::Cancelled);
        assert!(turn.writes.is_empty());
        assert!(turn.released.is_empty());
        assert!(turn.cancelled.is_empty());
    }
    probe.collect();
    assert!(probe.engine.take_revision().unwrap().is_none());
    assert!(probe.engine.take_cancelled().is_empty());
    println!(
        "{change:?}: no deadline while closed, old arm {old_arm:?}, original replies {replies:?}"
    );
    if uncover {
        let fresh = probe.engine.take_work();
        assert_eq!(fresh.len(), 1, "one fresh read on uncover");
        let fresh = &fresh[0];
        assert_eq!(fresh.url, read.url);
        assert!(!original.contains(&Timed::info(&fresh.capability).ticket));
        let rearmed = probe
            .engine
            .armed_deadline()
            .expect("uncover re-armed the task");
        assert_ne!(rearmed.owner, arm.owner);
        assert_eq!(
            probe.engine.post_deadline(rearmed, rearmed.time.at_ms),
            Verdict::Queued
        );
        assert_eq!(probe.engine.run(), Verdict::Accepted);
        probe.collect();
        probe.show();
        assert_eq!(stamp(&probe, "entry"), "1/false/0");
        assert_eq!(
            probe
                .engine
                .deliver(&fresh.capability, super::fixture_reply()),
            Verdict::Accepted
        );
        probe.collect();
        probe.show();
        assert_eq!(stamp(&probe, "entry"), "1/true/0");
        assert!(probe.engine.take_work().is_empty());
        println!("Uncover: one fresh read accepted, no new send, task re-armed and fired");
    }
    Ok(())
}

/// Two tabs. The read and the timer are gated on the first tab; the kept read
/// only on `started`. The first tab's pane, with its pushed entry, is kept
/// while the second tab is selected.
fn tabbed_plan(tab_gated: bool) -> Plan {
    let gate = if tab_gated {
        r#"started and nav.tab == "first""#
    } else {
        "started"
    };
    compile(&format!(
        r#"shape Answer
  enabled: bool
source read() as shape Answer
  url "https://fixture.example/read"
source keep() as shape Answer
  url "https://fixture.example/keep"
routes nav
  tab first "/"
    entry "/entry"
  tab second "/second"
component App
  state started = false
  state ticks = 0
  resource answer = read() when {gate} as shape Answer else empty()
  resource kept = keep() when started as shape Answer else empty()
  action start
    started = true
  action toEntry
    nav = push(nav, path("entry"))
  action toFirst
    nav = select(nav, "first")
  action toSecond
    nav = select(nav, "second")
  action tick
    ticks = ticks + 1
  task alarm when {gate} key=1
    after(5, tick)
  view
    column navigationBack="back"
      button "Start" press=start
      button "Entry" press=toEntry
      button "First" press=toFirst
      button "Second" press=toSecond
      for visit in stack(nav) key=visit.id
        column navigationKey=`${{visit.id}}`
          text `${{visit.name}}:${{ticks}}/${{answer.enabled}}/${{kept.enabled}}`
"#
    ))
}

#[test]
fn a_tab_gate_cancels_its_work_and_a_kept_pane_keeps_root_work() {
    check_tab_gate(&tabbed_plan(true)).unwrap();
    // Seed: the read and the timer gated on `started` only stay live in the second tab.
    let held = check_tab_gate(&tabbed_plan(false)).unwrap_err();
    assert_eq!(held, "second tab: the tab's read was not released");
    println!("ungated-tab seed refused: {held}");
}

fn check_tab_gate(plan: &Plan) -> Result<(), String> {
    let mut probe = Probe::new(timed(plan));
    probe.show();
    for press in ["Entry", "Start"] {
        probe.raw(press);
        probe.run_inputs();
    }
    assert_eq!(probe.engine.url(), "/entry");
    let entry = *visits(&probe).last().unwrap();
    assert!(
        probe.engine.armed_deadline().is_some(),
        "start armed a timer"
    );
    let mut work = probe.engine.take_work();
    work.sort_by(|left, right| left.url.cmp(&right.url));
    let [keep, read] = work.as_slice() else {
        panic!("start must issue the kept read and the tab's read");
    };
    assert_eq!(read.url, "https://fixture.example/read");
    assert_eq!(keep.url, "https://fixture.example/keep");

    probe.raw("Second");
    probe.run_inputs();
    assert_eq!(probe.engine.url(), "/second");
    let cancelled = probe.engine.take_cancelled();
    if cancelled != [Timed::info(&read.capability).ticket] {
        return Err("second tab: the tab's read was not released".into());
    }
    assert!(
        probe.engine.armed_deadline().is_none(),
        "the tab's timer is disarmed"
    );
    let replies = [read, keep].map(|request| {
        let verdict = probe
            .engine
            .deliver(&request.capability, super::fixture_reply());
        probe.collect();
        verdict
    });
    assert_eq!(replies, [Verdict::Cancelled, Verdict::Accepted]);
    probe.show();
    assert_eq!(stamp(&probe, "second"), "0/false/true");

    probe.raw("First");
    probe.run_inputs();
    assert_eq!(probe.engine.url(), "/entry");
    assert_eq!(*visits(&probe).last().unwrap(), entry);
    let fresh = probe.engine.take_work();
    assert_eq!(fresh.len(), 1, "one fresh read when the tab's gate reopens");
    assert_eq!(fresh[0].url, read.url);
    assert!(
        probe.engine.armed_deadline().is_some(),
        "the tab re-arms its timer"
    );
    println!("tab: read {replies:?}, kept pane reopened at the same entry, fresh read and timer");
    Ok(())
}
