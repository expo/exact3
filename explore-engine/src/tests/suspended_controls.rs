use super::*;
use crate::host::Work;

type NativeWork = Work<<Shipping as Engine>::Capability>;

const RETIRE: Command = Command::Retire(3);
const INACTIVE: Command = life(Life::Inactive);
const ACTIVE: Command = life(Life::Active);
const KEPT: Command = life(Life::HiddenKept);
const REPLY_ONE: Command = Command::Deliver {
    ticket: 1,
    completion: REPLY,
};
const POST: Command = Command::Call {
    call: exact_model::Call::Posted,
    owner: 3,
    action: 0,
};

const fn life(life: Life) -> Command {
    Command::Life { owner: 3, life }
}

#[derive(Debug, PartialEq)]
struct ModelOutcome {
    slots: State,
    shown: bool,
    life: Life,
    releases: Vec<exact_model::Work>,
    work: Vec<CapabilityView>,
    held: Vec<HeldWork>,
    queue: Vec<(OwnerId, u16)>,
}

#[derive(Debug, PartialEq)]
enum NativeRelease {
    Call {
        target: String,
        source: String,
        args: Vec<u8>,
    },
    Clock(Deadline),
}

#[derive(Debug, PartialEq)]
struct NativeOutcome {
    slots: State,
    shown: bool,
    releases: Vec<(Ticket, NativeRelease, Status)>,
    cancellations: Vec<Ticket>,
    queue: Vec<(OwnerId, u16)>,
}

struct Run<'a> {
    app: Fixture,
    model: Model<Fixture>,
    engine: Subject<'a>,
    releases: Vec<NativeWork>,
    cancellations: Vec<Ticket>,
    consumed: BTreeSet<Ticket>,
    history: Vec<(String, (Verdict, Verdict))>,
}

fn native_ticket(work: &NativeWork) -> Ticket {
    match work {
        Work::Source(call) => Shipping::info(&call.capability).ticket,
        Work::Clock { serial, .. } => *serial,
    }
}

impl<'a> Run<'a> {
    fn new(harness: &'a Harness, first: &[Command]) -> Self {
        let app = harness.app;
        let mut run = Self {
            app,
            model: app.model(),
            engine: harness.subject(PressMode::Posted),
            releases: Vec::new(),
            cancellations: Vec::new(),
            consumed: BTreeSet::new(),
            history: Vec::new(),
        };
        for command in app.setup().into_iter().chain(first.iter().cloned()) {
            run.step(command);
        }
        run
    }

    fn step(&mut self, command: Command) -> (Verdict, Verdict) {
        if let Err(refused) = self.engine.can_step(&command) {
            let allowed = match command {
                Command::Retire(_) | Command::Life { .. } => {
                    [VISIBILITY_REFUSAL, ROOT_WORK].contains(&refused.lacks.as_str())
                }
                Command::Drop(_) => refused.lacks == DROP_REFUSAL,
                _ => false,
            };
            assert!(allowed, "{:?} {refused}", self.app);
        }
        let model = self.model.step(command.clone()).verdict;
        let before = self.engine.observe();
        let mut witness = self.engine.model.step(command.clone());
        self.engine.dropped = false;
        self.engine.problems.clear();
        self.engine.host.as_mut().unwrap().effects = Effects::default();
        let driven = self
            .engine
            .drive(&command, &before, &witness)
            .map(|driven| driven.verdict());
        if let Ok(verdict) = driven {
            witness.verdict = verdict;
        }
        if let Command::Deliver { ticket, .. } | Command::Drop(ticket) = command
            && let Some((_, work)) = self.engine.bindings.get(&ticket)
        {
            let id = native_ticket(work);
            if matches!(command, Command::Deliver { .. }) && driven == Ok(Verdict::Accepted) {
                self.consumed.insert(id);
            }
            // The running adapter's Drop already collected this cancellation.
            if self.engine.dropped && matches!(work, Work::Source(_)) {
                self.cancellations.push(id);
            }
        }
        self.collect();
        self.engine.project_collected(&mut witness, &before, None);
        let record = witness.records.last_mut().expect("witness record");
        record.verdict = witness.verdict;
        self.engine.records.push(record.clone());
        let verdicts = (model, witness.verdict);
        self.history.push((command.to_text(), verdicts));
        verdicts
    }

    fn collect(&mut self) {
        let host = self.engine.host.as_mut().unwrap();
        let cancellations = host.cancelled();
        self.engine.settled.extend(cancellations.iter().copied());
        self.cancellations.extend(cancellations);
        // Read the real boundary's releases before the adapter binds them to
        // model tickets. The adapter still gets the same work for later offers.
        let released = host.deliveries();
        self.releases.extend(released.iter().cloned());
        self.engine.waiting.extend(released);
    }

    fn drain(&mut self) -> Vec<(Verdict, Verdict)> {
        let mut steps = Vec::new();
        for _ in 0..32 {
            let pair = self.step(Command::Drain);
            steps.push(pair);
            if pair == (Verdict::Idle, Verdict::Idle) {
                return steps;
            }
        }
        panic!("{:?} did not drain to Idle: {:?}", self.app, self.history);
    }

    fn outcomes(&mut self) -> (ModelOutcome, NativeOutcome) {
        let model = self.model.observe();
        let shown = owner_live(&model, 3, None);
        let life = model
            .owners
            .iter()
            .find(|owner| owner.id == 3)
            .unwrap()
            .life;
        let host = self.engine.host.as_mut().unwrap();
        let releases = self
            .releases
            .iter()
            .map(|work| {
                let id = native_ticket(work);
                let release = match work {
                    Work::Source(call) => NativeRelease::Call {
                        target: call.target.clone(),
                        source: call.source.clone(),
                        args: call.args.clone(),
                    },
                    Work::Clock { arm, .. } => NativeRelease::Clock(arm.time),
                };
                let status = if self.consumed.contains(&id) {
                    Status::Consumed
                } else if self.cancellations.contains(&id)
                    || (matches!(work, Work::Clock { .. }) && !host.holds_timer(work))
                {
                    Status::Cancelled
                } else {
                    Status::Pending { next: 0 }
                };
                (id, release, status)
            })
            .collect();
        (
            ModelOutcome {
                slots: model.state,
                shown,
                life,
                releases: model.outbox,
                work: model.capabilities,
                held: model.held,
                queue: model.queued,
            },
            NativeOutcome {
                slots: host.state(),
                shown: host.controls.contains_key("Ask"),
                releases,
                cancellations: self.cancellations.clone(),
                queue: self.engine.observe().queued,
            },
        )
    }
}

const VISIBILITY_REFUSAL: &str =
    "a fixture control is a press, which a suspended session queues until resume";
const ROOT_WORK: &str = "hiding the sender cannot retire or inactivate its root-owned work";
const DROP_REFUSAL: &str = "no host cancellation door";
const STREAM_REFUSAL: &str = "the completion door has no numbered stream receiver";

fn assert_refused(engine: &mut Subject<'_>, command: &Command, reason: &str) {
    let before = (engine.observe(), engine.records());
    let refusal = engine
        .try_step(command.clone())
        .expect_err("adapter refusal");
    assert_eq!(refusal.lacks, reason, "{command:?}");
    assert_eq!((engine.observe(), engine.records()), before);
}

fn compare(
    running: &mut Run<'_>,
    suspended: &mut Run<'_>,
    wrong_engine: Option<NativeOutcome>,
    errors: &mut Vec<String>,
) {
    let (running_model, running_engine) = running.outcomes();
    let running_engine = wrong_engine.unwrap_or(running_engine);
    let (suspended_model, suspended_engine) = suspended.outcomes();
    for (side, difference) in [
        (
            "model",
            (running_model != suspended_model)
                .then(|| format!("running {running_model:?}\nsuspended {suspended_model:?}")),
        ),
        (
            "engine",
            (running_engine != suspended_engine)
                .then(|| format!("running {running_engine:?}\nsuspended {suspended_engine:?}")),
        ),
    ] {
        if let Some(difference) = difference {
            errors.push(format!(
                "{:?} {side} outcome differs\nrunning {:?}\nsuspended {:?}\n{difference}",
                running.app, running.history, suspended.history
            ));
        }
    }
}

enum VisibilitySeed {
    WrongRunning(Command),
    LeavesInactive,
    PostsKept,
}

fn activation(run: &mut Run<'_>) -> ((Verdict, Verdict), bool) {
    let before = run.outcomes().1;
    let model = run.model.step(ACTIVE).verdict;
    let engine = run.engine.try_step(ACTIVE).unwrap().verdict;
    let not_driven = run.engine.not_driven();
    assert_eq!(run.drain(), [(Verdict::Idle, Verdict::Idle)]);
    let after = run.outcomes().1;
    if engine == Verdict::OwnerGone {
        assert_eq!(
            not_driven,
            Some("no change to a fixture sender's visibility")
        );
        assert_eq!(after, before);
        // A direct press exercises the authored control past the owner check.
        let host = run.engine.host.as_mut().unwrap();
        assert_eq!(host.control("activate"), Verdict::Accepted);
        assert!(host.controls.contains_key("Ask"));
        assert!(host.deliveries().is_empty());
        assert!(host.cancelled().is_empty());
    }
    ((model, engine), after.shown)
}

fn visibility(
    harness: &Harness,
    first: &[Command],
    controls: &[Command],
    completion: bool,
    seed: Option<VisibilitySeed>,
    errors: &mut Vec<String>,
) {
    use Verdict::{Accepted, Idle, Suspended};

    let mut running = Run::new(harness, first);
    let mut suspended = Run::new(harness, first);
    assert_eq!(suspended.step(Command::Suspend), (Accepted, Accepted));
    let mut queued = 0;
    for (index, command) in controls.iter().enumerate() {
        assert_refused(&mut suspended.engine, command, VISIBILITY_REFUSAL);
        let native_before = suspended.outcomes().1;
        let model_before = suspended.outcomes().0;
        assert_eq!(running.step(command.clone()), (Accepted, Accepted));
        let taken = if matches!(seed, Some(VisibilitySeed::LeavesInactive)) && *command == RETIRE {
            INACTIVE
        } else {
            command.clone()
        };
        let pair = suspended.step(taken);
        let kept_active = *command == KEPT && first.is_empty();
        let is_second_hiding = index == 1 && *command == RETIRE;
        if is_second_hiding || kept_active {
            assert_eq!(pair, (Accepted, Accepted), "{:?}", suspended.history);
            assert_eq!(suspended.outcomes().0.shown, kept_active);
            if kept_active {
                assert_eq!(model_before.life, Life::Active);
                assert!(native_before.shown);
                assert_eq!(suspended.outcomes().0.life, Life::HiddenKept);
                if matches!(seed, Some(VisibilitySeed::PostsKept)) {
                    let host = suspended.engine.host.as_mut().unwrap();
                    assert_eq!(host.post("activate", None), Some(Verdict::Queued));
                }
            }
        } else {
            assert_eq!(pair, (Accepted, Suspended), "{:?}", suspended.history);
            assert_ne!(suspended.outcomes().0.shown, model_before.shown);
            queued += 1;
        }
        assert_eq!(
            suspended.outcomes().1,
            native_before,
            "{:?}",
            suspended.history
        );
    }
    if completion {
        let before = suspended.outcomes();
        assert_eq!(
            suspended.step(REPLY_ONE),
            (Suspended, Suspended),
            "{:?}",
            suspended.history
        );
        assert_eq!(suspended.outcomes(), before, "{:?}", suspended.history);
    }
    assert_eq!(suspended.step(Command::Resume), (Accepted, Accepted));
    assert_eq!(running.drain(), [(Idle, Idle)], "{:?}", running.history);
    let drains = suspended.drain();
    let expected: Vec<_> = std::iter::repeat_n((Idle, Accepted), queued)
        .chain([(Idle, Idle)])
        .collect();
    if drains != expected {
        errors.push(format!(
            "{:?} {controls:?}: expected drains {expected:?}, got {drains:?}",
            harness.app
        ));
    }
    let wrong_engine = if let Some(VisibilitySeed::WrongRunning(command)) = seed {
        let mut wrong = Run::new(harness, first);
        wrong.step(command);
        wrong.drain();
        Some(wrong.outcomes().1)
    } else {
        None
    };
    compare(&mut running, &mut suspended, wrong_engine, errors);
    if completion {
        assert_eq!(
            suspended.step(REPLY_ONE),
            running.step(REPLY_ONE),
            "{:?}",
            suspended.history
        );
        running.drain();
        suspended.drain();
        compare(&mut running, &mut suspended, None, errors);
    }
    let expected = if controls.last() == Some(&RETIRE) {
        ((Verdict::OwnerGone, Verdict::OwnerGone), false)
    } else {
        ((Accepted, Accepted), true)
    };
    let running_active = activation(&mut running);
    let suspended_active = activation(&mut suspended);
    if running_active != expected || suspended_active != running_active {
        errors.push(format!(
            "{:?} {controls:?}: Life Active after drain, running {running_active:?}, suspended {suspended_active:?}, expected {expected:?}",
            harness.app
        ));
    }
}

fn record(name: &str) -> toml::Value {
    let records: toml::Value = toml::from_str(include_str!("../../findings.toml")).unwrap();
    records["contract"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("missing contract {name}"))
        .clone()
}

fn fixtures(record: &toml::Value) -> Vec<Fixture> {
    record["fixtures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| Fixture::from_id(u16::try_from(id.as_integer().unwrap()).unwrap()).unwrap())
        .collect()
}

fn compare_responses(model: &Response, engine: &Response) -> Result<(), String> {
    let model = (model.verdict, &model.observation.queued);
    let engine = (engine.verdict, &engine.observation.queued);
    if model != engine {
        return Err(format!("model {model:?}, engine {engine:?}"));
    }
    Ok(())
}

enum RefusedVisibility {
    HidingRefused,
    Compared { offered: bool },
}

fn refused_visibility_history(
    harness: &Harness,
    hide_first: bool,
    command: &Command,
    seed_post: bool,
) -> Result<RefusedVisibility, String> {
    let app = harness.app;
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    for step in app.setup() {
        model.step(step.clone());
        engine.try_step(step).unwrap();
    }
    if hide_first {
        let before = (engine.observe(), engine.records());
        match engine.try_step(INACTIVE) {
            Ok(actual) => compare_responses(&model.step(INACTIVE), &actual)?,
            Err(refusal) => {
                assert_eq!(refusal.lacks, ROOT_WORK);
                assert_eq!((engine.observe(), engine.records()), before);
                return Ok(RefusedVisibility::HidingRefused);
            }
        }
    }
    compare_responses(
        &model.step(Command::Suspend),
        &engine.try_step(Command::Suspend).unwrap(),
    )?;
    assert_refused(&mut engine, command, VISIBILITY_REFUSAL);
    if seed_post {
        assert_eq!(*command, RETIRE);
        let host = engine.host.as_mut().unwrap();
        assert_eq!(host.post("retire", None), Some(Verdict::Queued));
    }
    let mut steps = vec![Command::Resume, Command::Drain, Command::Drain];
    let has_ticket = model
        .observe()
        .capabilities
        .iter()
        .any(|view| view.work.identity.ticket == 1);
    assert_eq!(has_ticket, engine.bindings.contains_key(&1), "{app:?}");
    let offered = has_ticket && app != Fixture::Subscription;
    if offered {
        steps.push(REPLY_ONE);
    }
    for step in steps {
        let actual = engine.try_step(step.clone()).unwrap();
        let mut expected = model.step(step.clone());
        if app == Fixture::Timer && hide_first && step == REPLY_ONE {
            // The captured wake for the inactive sender's retired arm uses
            // the clock door's OwnerGone verdict.
            assert_eq!(expected.verdict, Verdict::OwnerInactive);
            expected.verdict = Verdict::OwnerGone;
        }
        compare_responses(&expected, &actual).map_err(|difference| {
            format!(
                "{app:?} refused {} then {}: {difference}",
                command.to_text(),
                step.to_text()
            )
        })?;
        if step == REPLY_ONE {
            assert_eq!(engine.not_driven(), None, "{app:?} {command:?}");
        }
    }
    if has_ticket && !offered {
        assert_refused(&mut engine, &REPLY_ONE, STREAM_REFUSAL);
    }
    Ok(RefusedVisibility::Compared { offered })
}

fn check_hiding_refusal_count(refusals: &[(Fixture, Command)]) -> Result<(), String> {
    if refusals.len() != 8 {
        return Err(format!(
            "expected 8 hiding refusals before Suspend, got {}",
            refusals.len()
        ));
    }
    Ok(())
}

#[test]
fn suspended_visibility_refusal_stands() {
    let mut hiding_refusals = Vec::new();
    let mut compared = 0;
    let mut offers = 0;
    for app in Fixture::ALL {
        let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
        for (hide_first, command) in [
            (false, RETIRE),
            (false, INACTIVE),
            (false, KEPT),
            (true, ACTIVE),
            (true, KEPT),
        ] {
            match refused_visibility_history(&harness, hide_first, &command, false)
                .unwrap_or_else(|failure| panic!("{failure}"))
            {
                RefusedVisibility::HidingRefused => hiding_refusals.push((app, command)),
                RefusedVisibility::Compared { offered } => {
                    compared += 1;
                    offers += usize::from(offered);
                }
            }
        }
    }
    check_hiding_refusal_count(&hiding_refusals).unwrap();
    assert_eq!((compared, offers), (42, 29));
    println!(
        "hiding refusals before Suspend: {}; histories compared: {compared}; numbered offers: {offers}",
        hiding_refusals.len()
    );

    hiding_refusals.pop().unwrap();
    let failure = check_hiding_refusal_count(&hiding_refusals).unwrap_err();
    assert_eq!(failure, "expected 8 hiding refusals before Suspend, got 7");
    println!("missing hiding refusal seed refused: {failure}");

    let harness = Harness::new(&Prepared::compile(Fixture::Overlap).unwrap()).unwrap();
    let Err(failure) = refused_visibility_history(&harness, false, &RETIRE, true) else {
        panic!("posting the refused control must change the resumed history");
    };
    assert_eq!(
        failure,
        "Overlap refused retire 3 then drain: model (Idle, []), engine (Accepted, [])"
    );
    println!("posted refused visibility seed refused: {failure}");
}

#[test]
fn visibility_waits_for_resume() {
    let mut errors = Vec::new();
    let record = record("visibility-waits-for-resume");
    assert_eq!(fixtures(&record), Fixture::ALL);
    let families = [
        ("Retire", RETIRE, None, "Accepted/Suspended"),
        ("Life Active", ACTIVE, None, "Accepted/Suspended"),
        (
            "Life HiddenKept",
            KEPT,
            Some("Inactive"),
            "Accepted/Suspended",
        ),
        ("Life HiddenKept", KEPT, Some("Active"), "Accepted/Accepted"),
        ("Life Inactive", INACTIVE, None, "Accepted/Suspended"),
    ];
    let cells = record["cells"].as_array().unwrap();
    assert_eq!(cells.len(), families.len());
    for (cell, (family, command, from, verdicts)) in cells.iter().zip(families) {
        assert_eq!(cell["family"].as_str(), Some(family));
        assert_eq!(cell["command"].as_str(), Some(command.to_text().as_str()));
        assert_eq!(cell.get("from").and_then(toml::Value::as_str), from);
        assert_eq!(cell["verdicts"].as_str(), Some(verdicts));
    }
    println!(
        "| Fixture | Retire | Life Active | HiddenKept from Inactive | HiddenKept from Active | Life Inactive | Two commands | Completion and retry |"
    );
    println!("| --- | --- | --- | --- | --- | --- | --- | --- |");
    for app in fixtures(&record) {
        let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
        let mut inactive = Vec::new();
        let setup = Run::new(&harness, &[]);
        if let Err(refusal) = setup.engine.can_step(&INACTIVE) {
            assert_eq!(refusal.lacks, ROOT_WORK);

            inactive.extend(
                setup
                    .model
                    .observe()
                    .capabilities
                    .into_iter()
                    .map(|view| Command::Drop(view.work.identity.ticket)),
            );
        }
        inactive.push(INACTIVE);
        let mut cell = |first: &[Command], controls: &[Command], completion| {
            let before = errors.len();
            visibility(&harness, first, controls, completion, None, &mut errors);
            if errors.len() == before {
                "Both hold"
            } else {
                "Differs"
            }
        };
        let retire = cell(&[], &[RETIRE], false);
        let active = cell(&inactive, &[ACTIVE], false);
        let kept = cell(&inactive, &[KEPT], false);
        let kept_active = cell(&[], &[KEPT], false);
        let hide = cell(&[], &[INACTIVE], false);
        let two = [
            cell(&[], &[INACTIVE, RETIRE], false),
            cell(&[], &[INACTIVE, ACTIVE], false),
        ];
        let completion = if matches!(app, Fixture::Counter | Fixture::Subscription) {
            ["No numbered offer"; 2]
        } else {
            let first: &[Command] = if app == Fixture::RefusedCommit {
                &[POST, Command::Drain]
            } else {
                &[]
            };
            [cell(first, &[RETIRE], true), cell(first, &[INACTIVE], true)]
        };
        println!(
            "| {app:?} | {retire} | {active} | {kept} | {kept_active} | {hide} | {} / {} | {} / {} |",
            two[0], two[1], completion[0], completion[1]
        );
    }
    assert!(errors.is_empty(), "{}", errors.join("\n\n"));
    let harness = Harness::new(&Prepared::compile(Fixture::Counter).unwrap()).unwrap();
    visibility(
        &harness,
        &[],
        &[RETIRE],
        false,
        Some(VisibilitySeed::WrongRunning(ACTIVE)),
        &mut errors,
    );
    assert_eq!(errors.len(), 1);
    let refusal = &errors[0];
    assert!(
        refusal.starts_with("Counter engine outcome differs"),
        "{refusal}"
    );
    assert!(
        refusal.contains("shown: true") && refusal.contains("shown: false"),
        "{refusal}"
    );
    println!("wrong running visibility seed refused: {refusal}");
    errors.clear();
    visibility(
        &harness,
        &[],
        &[KEPT],
        false,
        Some(VisibilitySeed::PostsKept),
        &mut errors,
    );
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].contains("expected drains [(Idle, Idle)], got [(Idle, Accepted), (Idle, Idle)]")
    );
    println!("active HiddenKept seed refused: {}", errors[0]);
    errors.clear();
    visibility(
        &harness,
        &[],
        &[RETIRE],
        false,
        Some(VisibilitySeed::LeavesInactive),
        &mut errors,
    );
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].contains("life: Retired") && errors[0].contains("life: Inactive"));
    assert!(errors[1].contains("Life Active after drain, running ((OwnerGone, OwnerGone), false), suspended ((Accepted, Accepted), true)"));
    println!(
        "Retire seed refused: model life Retired versus Inactive\n{}",
        errors[1]
    );
}

fn with_issued_tickets(mut check: impl FnMut(&Harness, &[Command], Ticket)) {
    let record = record("drop-while-suspended");
    assert_eq!(record["family"].as_str(), Some("Drop"));
    assert_eq!(fixtures(&record), Fixture::ALL);
    let cells = record["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 2);
    assert_eq!(cells[0]["verdicts"].as_str(), Some("Suspended/Suspended"));
    assert_eq!(
        cells[1]["verdicts"].as_str(),
        Some("UnknownCapability/UnknownCapability")
    );
    assert_eq!(fixtures(&cells[1]), [Fixture::Counter]);
    assert_eq!(
        record["press_test"].as_str(),
        Some("authored_cancel_pressed_while_suspended_waits_for_resume")
    );
    let mut checked_fixtures = Vec::new();
    let mut ticket_count = 0;
    for app in Fixture::ALL {
        let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
        let first: &[Command] = if app == Fixture::RefusedCommit {
            &[POST, Command::Drain]
        } else {
            &[]
        };
        let mut run = Run::new(&harness, first);
        let (model, native) = run.outcomes();
        let tickets: Vec<_> = model
            .releases
            .iter()
            .map(|work| work.identity.ticket)
            .collect();
        assert_eq!(
            tickets,
            native
                .releases
                .iter()
                .map(|(id, _, _)| *id)
                .collect::<Vec<_>>(),
            "{app:?}"
        );
        if !tickets.is_empty() {
            checked_fixtures.push(app);
        }
        ticket_count += tickets.len();
        for ticket in tickets {
            check(&harness, first, ticket);
        }
    }
    assert_eq!(checked_fixtures, fixtures(&cells[0]));
    assert_eq!((checked_fixtures.len(), ticket_count), (9, 10));
}

impl Run<'_> {
    fn post_cancel(&mut self, ticket: Ticket) {
        let work = self
            .releases
            .iter()
            .find(|work| native_ticket(work) == ticket)
            .expect("issued cancellation target");
        let control = match work {
            Work::Source(call) => match call.target.as_str() {
                "primary" => "cancelPrimary",
                "secondary" => "cancelSecondary",
                "again" => "cancelAgain",
                target => panic!("no cancellation control for {target}"),
            },
            Work::Clock { .. } => "disarm",
        };
        let host = self.engine.host.as_mut().unwrap();
        assert_eq!(host.post(control, None), Some(Verdict::Queued), "{control}");
        self.history
            .push((format!("press {control}"), (Verdict::Idle, Verdict::Queued)));
    }
}

enum DropSeed {
    PostsCancel,
    SilentCancel,
    ExtraQueuedPress,
}

fn unposted_drop(
    harness: &Harness,
    first: &[Command],
    ticket: Ticket,
    seed: Option<DropSeed>,
) -> Result<bool, String> {
    let mut run = Run::new(harness, first);
    let before = run.outcomes();
    assert!(
        before
            .0
            .work
            .iter()
            .any(|work| work.work.identity.ticket == ticket
                && work.transport_pending
                && matches!(work.status, Status::Pending { .. }))
    );
    assert!(
        before
            .1
            .releases
            .iter()
            .any(|(id, _, status)| *id == ticket && matches!(status, Status::Pending { .. }))
    );
    assert_eq!(
        run.step(Command::Suspend),
        (Verdict::Accepted, Verdict::Accepted)
    );
    let command = Command::Drop(ticket);
    assert_refused(&mut run.engine, &command, DROP_REFUSAL);
    assert_eq!(run.step(command), (Verdict::Suspended, Verdict::Suspended));
    if matches!(seed, Some(DropSeed::PostsCancel)) {
        run.post_cancel(ticket);
    }
    assert_eq!(
        run.step(Command::Resume),
        (Verdict::Accepted, Verdict::Accepted)
    );
    if matches!(seed, Some(DropSeed::SilentCancel)) {
        let host = run.engine.host.as_mut().unwrap();
        assert_eq!(host.control("cancelPrimary"), Verdict::Accepted);
        assert_eq!(host.cancelled(), [ticket]);
    }
    let drains = run.drain();
    let after = run.outcomes();
    assert_eq!(after.0, before.0, "{:?}", run.history);
    if after.1 != before.1 {
        return Err(format!(
            "{:?} drop {ticket}: engine changed across refused Drop, drains {drains:?}, before {:?}, after {:?}",
            run.app, before.1, after.1
        ));
    }
    assert_eq!(
        drains,
        [(Verdict::Idle, Verdict::Idle)],
        "{:?}",
        run.history
    );
    let deliver = Command::Deliver {
        ticket,
        completion: REPLY,
    };
    if harness.app == Fixture::Subscription {
        assert_refused(&mut run.engine, &deliver, STREAM_REFUSAL);
        return Ok(false);
    }
    if matches!(seed, Some(DropSeed::ExtraQueuedPress)) {
        assert_eq!(run.engine.try_step(POST).unwrap().verdict, Verdict::Queued);
    }
    let model = run.model.step(deliver.clone());
    let engine = run.engine.try_step(deliver).unwrap();
    assert_eq!(
        run.engine.not_driven(),
        None,
        "{:?} delivery {ticket}",
        run.app
    );
    compare_responses(&model, &engine).map_err(|difference| {
        format!(
            "{:?} Deliver({ticket}) after resumed Drop: {difference}",
            run.app
        )
    })?;
    assert_eq!(
        model.verdict,
        Verdict::Accepted,
        "{:?} delivery {ticket}",
        run.app
    );
    Ok(true)
}

#[test]
fn drop_while_suspended_keeps_the_ticket() {
    let mut delivered = 0;
    with_issued_tickets(|harness, first, ticket| {
        delivered += usize::from(unposted_drop(harness, first, ticket, None).unwrap());
    });
    assert_eq!(delivered, 9);
    println!("numbered deliveries after suspended Drop: {delivered}");
    let harness = Harness::new(&Prepared::compile(Fixture::Counter).unwrap()).unwrap();
    let mut no_ticket = Run::new(&harness, &[]);
    let before = no_ticket.outcomes();
    assert!(before.1.releases.is_empty());
    assert!(no_ticket.engine.bindings.is_empty());
    no_ticket.step(Command::Suspend);
    let drop = Command::Drop(1);
    assert_refused(&mut no_ticket.engine, &drop, DROP_REFUSAL);
    assert_eq!(
        no_ticket.step(drop),
        (Verdict::UnknownCapability, Verdict::UnknownCapability)
    );
    no_ticket.step(Command::Resume);
    assert_eq!(no_ticket.drain(), [(Verdict::Idle, Verdict::Idle)]);
    assert_eq!(no_ticket.outcomes(), before);

    let harness = Harness::new(&Prepared::compile(Fixture::Overlap).unwrap()).unwrap();
    let refusal = unposted_drop(&harness, &[], 1, Some(DropSeed::PostsCancel)).unwrap_err();
    assert!(
        refusal.starts_with("Overlap drop 1: engine changed across refused Drop"),
        "{refusal}"
    );
    assert!(refusal.contains("cancellations: [1]"), "{refusal}");
    println!("unposted Drop seed refused: {refusal}");
    let refusal = unposted_drop(&harness, &[], 1, Some(DropSeed::SilentCancel)).unwrap_err();
    assert_eq!(
        refusal,
        "Overlap Deliver(1) after resumed Drop: model (Accepted, []), engine (Cancelled, [])"
    );
    println!("silent cancellation seed refused: {refusal}");
    let refusal = unposted_drop(&harness, &[], 1, Some(DropSeed::ExtraQueuedPress)).unwrap_err();
    assert_eq!(
        refusal,
        "Overlap Deliver(1) after resumed Drop: model (Accepted, []), engine (Accepted, [(3, 0)])"
    );
    println!("delivery queue seed refused: {refusal}");
}

fn authored_cancel_waits(
    harness: &Harness,
    first: &[Command],
    ticket: Ticket,
    seed_early: bool,
) -> Result<(), String> {
    let mut queued = Run::new(harness, first);
    if seed_early {
        queued.post_cancel(ticket);
        queued.drain();
    }
    assert_eq!(
        queued.step(Command::Suspend),
        (Verdict::Accepted, Verdict::Accepted)
    );
    if harness.app == Fixture::Timer {
        let arm = queued.releases.first().expect("captured timer arm");
        assert!(!queued.engine.host.as_mut().unwrap().holds_timer(arm));
    }
    let before_press = queued.outcomes();
    if !seed_early {
        queued.post_cancel(ticket);
    }
    assert_eq!(
        queued.step(Command::Drain),
        (Verdict::Suspended, Verdict::Suspended)
    );
    assert_eq!(queued.outcomes(), before_press, "{:?}", queued.history);
    assert_eq!(
        queued.step(Command::Resume),
        (Verdict::Accepted, Verdict::Accepted)
    );
    let first_drain = queued.step(Command::Drain);
    let first_queues = (
        queued.model.observe().queued,
        queued.engine.observe().queued,
    );
    let mut drains = vec![first_drain];
    if first_drain != (Verdict::Idle, Verdict::Idle) {
        drains.extend(queued.drain());
    }
    if drains
        != [
            (Verdict::Idle, Verdict::Accepted),
            (Verdict::Idle, Verdict::Idle),
        ]
    {
        return Err(format!(
            "{:?} cancel press for ticket {ticket}: expected one accepted engine drain after Resume, got {drains:?}",
            queued.app
        ));
    }
    assert_eq!(first_queues, (vec![], vec![]), "{:?}", queued.history);
    let queued = queued.outcomes().1;

    let mut control = Run::new(harness, first);
    assert_eq!(
        control.step(Command::Suspend),
        (Verdict::Accepted, Verdict::Accepted)
    );
    assert_eq!(
        control.step(Command::Resume),
        (Verdict::Accepted, Verdict::Accepted)
    );
    assert_eq!(
        control.step(Command::Drop(ticket)),
        (Verdict::Dropped, Verdict::Accepted)
    );
    control.drain();
    let (model, native) = control.outcomes();
    assert_eq!(queued, native, "{:?} ticket {ticket}", harness.app);
    assert_eq!(
        (&model.slots, model.shown, &model.queue),
        (&queued.slots, queued.shown, &queued.queue)
    );
    let model_work: Vec<_> = model
        .work
        .iter()
        .map(|view| (view.work.identity.ticket, &view.status))
        .collect();
    let native_work: Vec<_> = queued
        .releases
        .iter()
        .map(|(id, _, status)| (*id, status))
        .collect();
    assert_eq!(model_work, native_work, "{:?} ticket {ticket}", harness.app);
    assert!(native_work.contains(&(ticket, &Status::Cancelled)));
    assert!(
        model
            .work
            .iter()
            .any(|view| view.work.identity.ticket == ticket && !view.transport_pending)
    );
    Ok(())
}

#[test]
fn authored_cancel_pressed_while_suspended_waits_for_resume() {
    with_issued_tickets(|harness, first, ticket| {
        authored_cancel_waits(harness, first, ticket, false).unwrap()
    });
    let harness = Harness::new(&Prepared::compile(Fixture::Timer).unwrap()).unwrap();
    let refusal = authored_cancel_waits(&harness, &[], 1, true).unwrap_err();
    assert_eq!(
        refusal,
        "Timer cancel press for ticket 1: expected one accepted engine drain after Resume, got [(Idle, Idle)]"
    );
    println!("authored cancel seed refused: {refusal}");
}
