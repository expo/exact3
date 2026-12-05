use super::*;
use crate::{Prepared, differential::schedules};
use exact_engine_api::*;

mod suspended_controls;

fn schedule(app: Fixture, tail: &[Command]) -> Schedule {
    Schedule {
        scenario: app as u16,
        seed: 0,
        commands: [app.setup(), tail.to_vec()].concat(),
    }
}

const REPLY: Completion = Completion {
    sequence: 0,
    answer: Answer::Value(1),
};

#[test]
fn rejects_reply_without_issued_capability() {
    let app = Fixture::RetiredReply;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let case = schedule(
        app,
        &[
            Command::ForeignDelivery {
                session: 101,
                ticket: 1,
                completion: REPLY,
            },
            Command::Deliver {
                ticket: 1,
                completion: REPLY,
            },
        ],
    );
    let mut engine = harness.subject(PressMode::Posted);
    for command in app.setup() {
        engine.try_step(command).unwrap();
    }
    let offset = app.setup().len();
    let response = engine.try_step(case.commands[offset].clone()).unwrap();
    assert_eq!(engine.not_driven(), None);
    assert_eq!(response.verdict, Verdict::WrongSession);
    assert_eq!(response.observation.state[&0], 0);
    let response = engine.try_step(case.commands[offset + 1].clone()).unwrap();
    assert_eq!(response.verdict, Verdict::Accepted);
    assert_eq!(response.observation.state[&0], 1);
    let observed = harness.compare(&prepared, &case);
    assert!(observed.differences.is_empty(), "{observed:?}");
    let seeded = Subject::open(
        &harness,
        PressMode::Posted,
        Seed::<FOREIGN_ACCEPTED>::open,
        None,
    );
    let report = harness.compare_on(&prepared, &case, seeded);
    assert_eq!(report.differences.len(), 1, "{report:?}");
    assert_eq!(report.differences[0].kind, "verdict/WrongSession/Accepted");
    assert_eq!(report.differences[0].step, app.setup().len());
}

#[test]
fn synchronous_find_drains_the_shown_input_queue() {
    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let mut host = Host::new(fixture::open(&harness.plan, 100), false);
    assert_eq!(host.action(0, false, false), Some(Verdict::Queued));
    assert_eq!(host.action(4, false, false), Some(Verdict::Queued));
    assert_eq!(host.state()[&0], 0);
    assert_eq!(
        host.barrier_verdicts(),
        Ok(vec![Verdict::Accepted, Verdict::Accepted])
    );
    assert_eq!(host.state()[&0], 12);
    assert_eq!(host.run(), Verdict::Idle);

    let mut explicit = Host::new(fixture::open(&harness.plan, 100), false);
    for action in [0, 4] {
        assert_eq!(explicit.action(action, false, false), Some(Verdict::Queued));
        assert_eq!(explicit.run(), Verdict::Accepted);
    }
    assert_eq!(host.content, explicit.content);
}

#[test]
fn detects_wrong_call_arguments_with_unchanged_call_count() {
    let app = Fixture::Overlap;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let case = schedule(app, &[]);
    let control = harness.compare(&prepared, &case);
    assert_eq!(control.compared, 2);
    assert!(control.differences.is_empty(), "{control:?}");
    let seeded = Subject::open(&harness, PressMode::Posted, Seed::<WRONG_ARGS>::open, None);
    let report = harness.compare_on(&prepared, &case, seeded);
    assert_eq!(report.differences.len(), 1, "{report:?}");
    assert_eq!(report.differences[0].kind, "calls");
    assert_eq!(report.differences[0].step, case.commands.len() - 1);
}

#[test]
fn replay_checks_deadlines_writes_and_publication_independently() {
    fn check<const KIND: u8>(app: Fixture, tail: &[Command], expected: &str) {
        let prepared = Prepared::compile(app).unwrap();
        let harness = Harness::new(&prepared).unwrap();
        let case = schedule(app, tail);
        let control = harness.compare(&prepared, &case);
        assert!(
            control.differences.is_empty() && control.compared > 0,
            "{control:?}"
        );
        let seeded = Subject::open(&harness, PressMode::Posted, Seed::<KIND>::open, None);
        let report = harness.compare_on(&prepared, &case, seeded);
        assert_eq!(report.differences.len(), 1, "{report:?}");
        assert_eq!(report.differences[0].kind, expected);
        assert_eq!(report.differences[0].step + 1, case.commands.len());
    }
    let tail = [
        Command::Call {
            call: exact_model::Call::Posted,
            owner: 3,
            action: 0,
        },
        Command::Drain,
    ];
    check::<WRONG_DEADLINE>(Fixture::Timer, &[], "deadlines");
    check::<WRONG_WRITES>(Fixture::Counter, &tail, "writes");
    check::<MISSING_PUBLICATION>(Fixture::Counter, &tail, "content");
}

fn check_child_lifetime(
    harness: &Harness,
    app: Fixture,
    tail: &str,
    model_verdict: Verdict,
    drive_visibility: bool,
    cancel: bool,
) -> Result<(), String> {
    let tail = Schedule::from_text(&format!("exact-schedule 2 {} 0\n{tail}", app as u16)).unwrap();
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    let mut visible = true;
    for command in schedule(app, &tail.commands).commands {
        let expected = model.step(command.clone());
        match command {
            Command::Retire(_) | Command::Life { .. } => {
                assert_eq!(expected.verdict, Verdict::Accepted);
                let host = engine.host.as_mut().unwrap();
                let show = matches!(
                    command,
                    Command::Life {
                        life: Life::Active,
                        ..
                    }
                );
                assert_eq!(host.controls.contains_key("Ask"), visible);
                if show != visible && drive_visibility {
                    assert_eq!(
                        host.control(if show { "activate" } else { "retire" }),
                        Verdict::Accepted
                    );
                }
                if host.controls.contains_key("Ask") != show {
                    return Err(format!(
                        "{command:?}: published Ask visibility must be {show}"
                    ));
                }
                if cancel && !show {
                    assert_eq!(host.control("cancelPrimary"), Verdict::Accepted);
                }
                visible = show;
            }
            Command::Deliver { ticket, completion } => {
                assert_eq!(expected.verdict, model_verdict);
                let before = engine.observe().state[&0];
                let actual = engine.try_step(command.clone()).unwrap();
                assert_eq!(engine.not_driven(), None);
                if actual.verdict != Verdict::Accepted {
                    return Err(format!(
                        "{command:?}: root reply returned {:?}",
                        actual.verdict
                    ));
                }
                let Answer::Value(value) = completion.answer else {
                    panic!("child-lifetime schedule returns a value");
                };
                let host = engine.host.as_ref().unwrap();
                let applied = model_verdict == Verdict::Accepted;
                let kept = expected.observation.state[&0];
                assert_eq!(kept, before + if applied { value } else { 0 });
                assert_eq!(actual.observation.state[&0], before + value);
                let slot = match (app, ticket) {
                    (Fixture::RetiredReply, 2) => "again",
                    (Fixture::Overlap, 2) => "secondary",
                    (_, 1) => "primary",
                    _ => panic!("unexpected child-lifetime reply"),
                };
                assert_eq!(
                    host.effects.writes,
                    BTreeMap::from([
                        ("p0".into(), vec![(before + value).to_string()]),
                        (slot.into(), vec![format!("[{value},0,false,false]")]),
                    ])
                );
                // The applied primary reply's handler issues the root's refetch;
                // a refused reply on the model's side issues none.
                let refetch = usize::from(app == Fixture::MutationRefetch);
                let issued = |response: &Response| response.records.last().unwrap().released.len();
                assert_eq!(issued(&actual), refetch);
                assert_eq!(issued(&expected), if applied { refetch } else { 0 });
                assert_eq!(host.controls.contains_key("Ask"), visible);
                println!(
                    "{app:?} {command:?}: model {model_verdict:?}, root wrote {}, child shown {visible}",
                    before + value
                );
            }
            _ => {
                let actual = engine.try_step(command.clone()).unwrap();
                assert_eq!(expected.verdict, actual.verdict, "{command:?}");
                assert_eq!(
                    expected.observation.state, actual.observation.state,
                    "{command:?}"
                );
            }
        }
        assert!(
            engine.problems().is_empty(),
            "{command:?}: {:?}",
            engine.problems()
        );
    }
    Ok(())
}

#[test]
fn removing_a_sender_leaves_root_replies_live() {
    let findings: toml::Value = include_str!("../findings.toml").parse().unwrap();
    let mut pinned = vec![];
    for row in findings["contract"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let model_refusal = match name {
            "reactivated-sender-keeps-old-root-call" => Verdict::Cancelled,
            name if name.starts_with("inactive-sender-") => Verdict::OwnerInactive,
            name if name.starts_with("retired-sender-") => Verdict::OwnerGone,
            _ => continue,
        };
        for app in row["fixtures"].as_array().unwrap() {
            let app = Fixture::from_id(app.as_integer().unwrap() as u16).unwrap();
            let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
            let tail = row["schedule"].as_str().unwrap();
            check_child_lifetime(&harness, app, tail, model_refusal, true, false)
                .unwrap_or_else(|reason| panic!("{name} {app:?}: {reason}"));
            let control = row["control"].as_str().unwrap();
            check_child_lifetime(&harness, app, control, Verdict::Accepted, true, false)
                .unwrap_or_else(|reason| panic!("{name} {app:?} control: {reason}"));
            // Seeds on each fixture whose hidden reply is the primary call: a
            // hiding the engine never receives, and a hiding that cancels it.
            if name.ends_with("sender-leaves-root-call") || name.ends_with("pressed-root-call") {
                let skipped =
                    check_child_lifetime(&harness, app, tail, model_refusal, false, false);
                assert!(
                    skipped
                        .unwrap_err()
                        .ends_with("published Ask visibility must be false")
                );
                let cancelled =
                    check_child_lifetime(&harness, app, tail, model_refusal, true, true);
                assert!(
                    cancelled
                        .unwrap_err()
                        .ends_with("root reply returned Cancelled")
                );
            }
            pinned.push((name, app));
        }
    }
    println!("pinned {pinned:?}");
    assert_eq!(pinned.len(), 11);
}

fn one_mutation_slot(prepared: &Prepared, app: Fixture) -> Harness {
    use contract_syntax::{Stmt, parse};

    let (action_name, slot) = match app {
        Fixture::RetiredReply => ("a0", "primary"),
        Fixture::MutationRefetch => ("requestRead", "secondary"),
        _ => unreachable!("one-slot schedules use the mutation fixtures"),
    };
    let mut file = parse(Prepared::source(app)).unwrap();
    let action = file.components[0]
        .actions
        .iter_mut()
        .find(|action| action.name == action_name)
        .unwrap();
    let Some(Stmt::If {
        then, otherwise, ..
    }) = action.body.first_mut()
    else {
        panic!("the comparison fixture chooses a slot at {action_name}");
    };
    for (branch, expected) in [(&*then, "again"), (&*otherwise, slot)] {
        let [Stmt::Send { target, .. }] = branch.as_slice() else {
            panic!("one send per branch of {action_name}");
        };
        assert_eq!(target, expected);
    }
    let send = std::mem::take(otherwise);
    action.body.splice(..1, send);
    Harness::from_file(prepared, app, file).unwrap()
}

type ReplyState = (Verdict, [i64; 3]);

fn same_slot_trace(
    harness: &Harness,
    app: Fixture,
    tail: &str,
) -> (Vec<ReplyState>, Vec<ReplyState>) {
    let tail = Schedule::from_text(&format!("exact-schedule 2 {} 0\n{tail}", app as u16)).unwrap();
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    let mut model_replies = vec![];
    let mut engine_replies = vec![];
    for command in schedule(app, &tail.commands).commands {
        let expected = model.step(command.clone());
        let actual = engine.try_step(command.clone()).unwrap();
        assert!(
            engine.problems().is_empty(),
            "{command:?}: {:?}",
            engine.problems()
        );
        if matches!(command, Command::Deliver { .. }) {
            assert_eq!(engine.not_driven(), None, "{command:?}");
            let read = |response: Response| {
                (
                    response.verdict,
                    [0, 1, 2].map(|slot| response.observation.state[&slot]),
                )
            };
            model_replies.push(read(expected));
            engine_replies.push(read(actual));
        } else if command == Command::Drop(1) {
            assert_eq!(expected.verdict, Verdict::Dropped);
            assert_eq!(engine.not_driven(), Some("issued call has already settled"));
        } else {
            assert_eq!(expected.verdict, actual.verdict, "{command:?}");
            assert_eq!(
                expected.observation.state, actual.observation.state,
                "{command:?}"
            );
            if matches!(command, Command::Call { .. } | Command::Drain) {
                assert_eq!(engine.not_driven(), None, "{command:?}");
                assert_eq!(
                    expected.records.last().unwrap().released,
                    actual.records.last().unwrap().released
                );
            }
        }
    }
    (model_replies, engine_replies)
}

#[test]
fn original_same_slot_mutation_schedules() {
    use Verdict::{Accepted, Cancelled};

    let findings: toml::Value = include_str!("../findings.toml").parse().unwrap();
    for (name, app, pins) in [
        (
            "replacement-mutation-releases-one-live-call",
            Fixture::RetiredReply,
            [
                (
                    vec![(Accepted, [1, 0, 0]), (Accepted, [2, 0, 0])],
                    vec![(Cancelled, [0, 0, 0]), (Accepted, [1, 0, 0])],
                ),
                (
                    vec![(Cancelled, [0, 0, 0]), (Accepted, [1, 0, 0])],
                    vec![(Cancelled, [0, 0, 0]), (Accepted, [1, 0, 0])],
                ),
            ],
        ),
        (
            "refetch-replaces-occupied-secondary",
            Fixture::MutationRefetch,
            [
                (
                    vec![
                        (Accepted, [0, 1, 1]),
                        (Accepted, [-1, 1, 1]),
                        (Accepted, [0, 1, 1]),
                    ],
                    vec![
                        (Accepted, [0, 1, 1]),
                        (Cancelled, [0, 1, 1]),
                        (Accepted, [1, 1, 1]),
                    ],
                ),
                (
                    vec![
                        (Accepted, [0, 1, 1]),
                        (Accepted, [0, 1, 2]),
                        (Accepted, [1, 1, 2]),
                    ],
                    vec![
                        (Accepted, [0, 1, 1]),
                        (Cancelled, [0, 1, 1]),
                        (Accepted, [1, 1, 1]),
                    ],
                ),
            ],
        ),
    ] {
        let row = findings["contract"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"].as_str() == Some(name))
            .expect(name);
        let [alternate] = row["alternatives"].as_array().unwrap().as_slice() else {
            panic!("{name} must declare both schedules");
        };
        let primary = row["schedule"].as_str().unwrap();
        let prepared = Prepared::compile(app).unwrap();
        let one_slot = one_mutation_slot(&prepared, app);
        for (tail, pin) in [primary, alternate.as_str().unwrap()]
            .into_iter()
            .zip(&pins)
        {
            let actual = same_slot_trace(&one_slot, app, tail);
            assert_eq!(&actual, pin, "{name}");
            println!("{name}: model {:?}, engine {:?}", actual.0, actual.1);
        }

        // Replacing the intended same-slot program with the separate-slot control
        // changes the actual first reply and is refused by the same trace pin.
        let independent = Harness::new(&prepared).unwrap();
        let seed = same_slot_trace(&independent, app, primary);
        assert_eq!(seed.0, pins[0].0, "{name}: unchanged model schedule");
        assert_eq!(seed.1, seed.0, "{name}: both independent replies ran");
        assert_ne!(seed, pins[0], "{name}: slot-splitting seed escaped");
    }
}

#[test]
fn replay_rejects_inert_and_always_accepting_engines() {
    let app = Fixture::Counter;
    let prepared = Prepared::compile(app).unwrap();
    let harness = Harness::new(&prepared).unwrap();
    let mut refused = [0usize; 2];
    for case in schedules(&prepared, 2) {
        let real = harness.compare(&prepared, &case);
        if real.compared == 0 || !real.differences.is_empty() {
            continue;
        }
        let inert = Subject::open(&harness, PressMode::Posted, Seed::<INERT>::open, None);
        let accepts = Subject::open(&harness, PressMode::Posted, Seed::<ACCEPTS>::open, None);
        for (count, report) in refused.iter_mut().zip([
            harness.compare_on(&prepared, &case, inert),
            harness.compare_on(&prepared, &case, accepts),
        ]) {
            *count += usize::from(!report.differences.is_empty());
        }
    }
    println!("Inert and always-accepted engine refused on {refused:?} schedules");
    assert!(refused.into_iter().all(|count| count >= 100));
}

/// The shared laws replay a synchronous press against a synchronous-press
/// witness, and a press posted under a posted-press one. Each schedule is the
/// shortest that failed its law while the barrier ran under a posted witness.
#[test]
fn synchronous_presses_keep_the_shared_laws() {
    use exact_explore::{Law, replay};
    let app = Fixture::Counter;
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let case = |tail: &str| {
        let text = format!("exact-schedule 2 {} 0\n{tail}", app as u16);
        schedule(app, &Schedule::from_text(&text).unwrap().commands)
    };
    let barrier = |mode| {
        let mut subject = harness.subject(mode);
        subject.press = PressMode::Synchronous;
        subject
    };
    for (tail, law) in [
        ("call Press 3 0", Law::FreshEvaluation),
        ("call post 3 0\ncall Press 3 0", Law::SynchronousOrder),
        ("refuse\ncall Press 3 0", Law::PressEquivalence),
    ] {
        let case = case(tail);
        assert_eq!(replay(&|mode| harness.subject(mode), &case), None, "{tail}");
        let seeded = replay(&barrier, &case).map(|failure| failure.law);
        assert_eq!(
            seeded,
            Some(law),
            "{tail}: the barrier under a posted witness"
        );
    }
    // A barrier that settles two turns advances two revisions, as posting both does.
    let merged = |mode| {
        let activity =
            |seed: &mut Seed<MERGED_TURNS>, activity| seed.0.post_session_activity(activity);
        Subject::open(&harness, mode, Seed::<MERGED_TURNS>::open, Some(activity))
    };
    let seeded = replay(&merged, &case("call post 3 0\ncall Press 3 0"));
    assert_eq!(
        seeded.map(|failure| failure.law),
        Some(Law::PressEquivalence)
    );
}

const INERT: u8 = 0;
const ACCEPTS: u8 = 1;
const WRONG_ARGS: u8 = 2;
const FOREIGN_ACCEPTED: u8 = 3;
const WRONG_DEADLINE: u8 = 4;
const WRONG_WRITES: u8 = 5;
const MISSING_PUBLICATION: u8 = 6;
const MERGED_TURNS: u8 = 7;

struct Seed<const KIND: u8>(Shipping, bool);

impl<const KIND: u8> Seed<KIND> {
    fn open(plan: &[u8], session: u64) -> Self {
        Self(fixture::open(plan, session), false)
    }

    fn result<T>(&mut self, real: impl FnOnce(&mut Shipping) -> T, fake: T) -> T {
        if KIND >= WRONG_ARGS {
            real(&mut self.0)
        } else {
            fake
        }
    }

    fn verdict() -> Verdict {
        if KIND == ACCEPTS {
            Verdict::Accepted
        } else {
            Verdict::Idle
        }
    }
}

impl<const KIND: u8> Engine for Seed<KIND> {
    type Capability = <Shipping as Engine>::Capability;
    fn info(capability: &Self::Capability) -> CapabilityInfo {
        <Shipping as Engine>::info(capability)
    }

    fn post(&mut self, event: Event) -> Verdict {
        self.result(|e| e.post(event), Self::verdict())
    }
    fn run(&mut self) -> Verdict {
        self.1 = true;
        self.result(Engine::run, Self::verdict())
    }
    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.result(|e| e.sync(question), Ok(Answered::Node(None)))
    }
    fn deliver(&mut self, capability: &Self::Capability, reply: Reply) -> Verdict {
        let verdict = self.result(|e| e.deliver(capability, reply), Self::verdict());
        if KIND == FOREIGN_ACCEPTED && verdict == Verdict::WrongSession {
            Verdict::Accepted
        } else {
            verdict
        }
    }
    fn take_work(&mut self) -> Vec<exact_engine_api::Work<Self::Capability>> {
        self.result(Engine::take_work, vec![])
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.result(Engine::take_cancelled, vec![])
    }
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        self.result(|e| e.resize(viewport), Self::verdict())
    }
    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.0.acknowledge(shown)
    }
    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.result(|e| e.refuse(shown), Self::verdict())
    }
    fn take_revision(&mut self) -> Result<Option<exact_scene::Revision>, String> {
        if KIND == MISSING_PUBLICATION && self.1 {
            return Ok(None);
        }
        self.0.take_revision()
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        self.0.open(url)
    }
    fn url(&self) -> String {
        self.0.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        if KIND < WRONG_ARGS {
            return vec![];
        }
        let mut turns = self.0.turns(from);
        if KIND == MERGED_TURNS
            && let Some((_, earlier)) = turns.split_last_mut()
        {
            earlier.iter_mut().for_each(|turn| turn.writes.clear());
        }
        if KIND == WRONG_WRITES {
            for write in turns.iter_mut().flat_map(|turn| &mut turn.writes) {
                if write.slot == "p0" {
                    write.value = "999".into();
                }
            }
        }
        turns
    }
}

impl<const KIND: u8> ShownInputs for Seed<KIND> {
    fn shown_identity(&mut self) -> ShownIdentity {
        self.0.shown_identity()
    }
    fn post_shown(
        &mut self,
        id: ShownIdentity,
        revision: u64,
        generation: u32,
        input: impl Into<exact_engine_api::ShownInput>,
    ) -> Verdict {
        self.result(
            |e| e.post_shown(id, revision, generation, input),
            Self::verdict(),
        )
    }
}

impl<const KIND: u8> Calls for Seed<KIND> {
    fn take_calls(&mut self) -> Vec<exact_engine_api::Call<Self::Capability>> {
        let mut calls = self.result(Calls::take_calls, vec![]);
        if KIND == WRONG_ARGS
            && let Some(call) = calls.first_mut()
        {
            call.args = exact_plan::Value::list(vec![exact_plan::Value::Number(17.0)]).to_bytes();
        }
        calls
    }
}

impl<const KIND: u8> Deadlines for Seed<KIND> {
    fn live_clock(&mut self, now: Box<dyn FnMut() -> f64>) -> Verdict {
        self.result(|e| e.live_clock(now), Self::verdict())
    }
    fn deadline(&self) -> Option<Deadline> {
        if KIND >= WRONG_ARGS {
            self.0.deadline()
        } else {
            None
        }
    }
    fn armed_deadline(&mut self) -> Option<ArmedDeadline> {
        let mut arm = self.result(Deadlines::armed_deadline, None)?;
        if KIND == WRONG_DEADLINE {
            arm.time.at_ms += 1.0;
        }
        Some(arm)
    }
    fn post_deadline(&mut self, arm: ArmedDeadline, now: f64) -> Verdict {
        self.result(|e| e.post_deadline(arm, now), Self::verdict())
    }
}

#[test]
fn child_device_facts_share_root_resources() {
    use contract_syntax::parse;

    let source = |viewport: &str, extra: &str| {
        format!(
            r#"shape Viewport
  width: number
shape Page
  onLine: bool

component App
  view
    column
      Child(id="first")
      Child(id="second")

component Child
  props
    id: string
  resource viewport = {viewport}() as shape Viewport
  resource page = exactPage() as shape Page
{extra}  view
    text `${{viewport.width}}/${{page.onLine}}` testId=id
"#
        )
    };
    let file = parse(&source("exactViewport", "")).unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let hoisted: Vec<_> = checked
        .expanded
        .root
        .resources
        .iter()
        .map(|resource| (resource.name.as_str(), resource.source.as_str()))
        .collect();
    assert_eq!(
        hoisted,
        [
            ("viewport@Child", "exactViewport"),
            ("page@Child", "exactPage"),
        ]
    );

    let analysis = contract_analyze::check(&checked).unwrap();
    let plan = contract_lower::lower(&checked, &analysis, None).unwrap();
    assert_eq!(plan.resources.len(), 2, "two children share the two facts");

    // Exercise live CoreEngine viewport updates through hoisted child exactViewport resources.
    let viewport_only = r#"shape Viewport
  width: number
  height: number

component App
  view
    column
      Child(id="first")
      Child(id="second")

component Child
  props
    id: string
  resource viewport = exactViewport() as shape Viewport
  view
    text `${viewport.width}` testId=id
"#;
    let vf = parse(viewport_only).unwrap();
    let vc = contract_types::check(&vf, contract_lower::tags::style).unwrap();
    let va = contract_analyze::check(&vc).unwrap();
    let vplan = contract_lower::lower(&vc, &va, None).unwrap();
    let mut engine = fixture::open(&vplan.encode(), 100);
    engine.open("/").unwrap();
    let body = |engine: &mut Shipping, id: &str| {
        let Answered::Node(Some(node)) =
            engine.sync(Question::Find { test_id: id.into() }).unwrap()
        else {
            panic!("missing child {id}");
        };
        let Answered::Texts(text) = engine.sync(Question::Text { node }).unwrap() else {
            panic!("no text for child {id}");
        };
        text
    };
    for id in ["first", "second"] {
        assert_eq!(body(&mut engine, id), ["390"]);
    }
    assert_eq!(
        engine.resize(Viewport {
            width: 620.0,
            ..exact_core_engine::DEFAULT_VIEWPORT
        }),
        Verdict::Accepted
    );
    for id in ["first", "second"] {
        assert_eq!(body(&mut engine, id), ["620"]);
    }
    assert!(
        engine.take_calls().is_empty(),
        "device facts open no app-source call"
    );

    for (viewport, declaration) in [
        ("load", ""),
        ("exactViewport", "  mutation sent as shape string\n"),
        (
            "exactViewport",
            "  task wake mount\n    after(1, step)\n  action step\n    focus(id)\n",
        ),
    ] {
        let file = parse(&source(viewport, declaration)).unwrap();
        let error = contract_types::check(&file, contract_lower::tags::style)
            .err()
            .expect("child work must be refused");
        assert_eq!(error.id, "type-child-resource", "{error:?}");
    }
}

/// The Subscription fixture's stream is the root's `primary` request. The
/// adapter refuses a pause and a hiding of its sender, and every delivery to
/// it; the model holds the stream with its owner.
#[test]
fn a_stream_under_a_paused_or_hidden_sender() {
    let findings: toml::Value = include_str!("../findings.toml").parse().unwrap();
    for name in [
        "stream-under-paused-sender",
        "hidden-sender-cancels-root-stream",
    ] {
        let mut rows = findings["contract"].as_array().unwrap().iter();
        let row = rows.find(|row| row["name"].as_str() == Some(name));
        assert_eq!(row.unwrap()["fixtures"].as_array().unwrap()[..], [4.into()]);
    }
    for (life, verdict) in [
        (Life::HiddenPaused, Verdict::OwnerPaused),
        (Life::Retired, Verdict::OwnerGone),
        (Life::Inactive, Verdict::OwnerInactive),
    ] {
        assert_eq!(check_stream_sender(life, true), Ok(verdict));
        println!("Subscription {life:?}: model {verdict:?}; the adapter refuses");
    }
    // Seeds: the model's stream reply is not held by the pause, and the
    // engine never receives the authored hiding.
    let seeded = check_stream_sender(Life::HiddenPaused, false).unwrap_err();
    assert_eq!(seeded, "the model delivered to its paused owner");
    let seeded = check_stream_sender(Life::Retired, false).unwrap_err();
    assert_eq!(seeded, "the root's stream request was not cancelled");
    println!("stream seeds refused");
}

fn check_stream_sender(life: Life, apply: bool) -> Result<Verdict, String> {
    let app = Fixture::Subscription;
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    for command in app.setup() {
        model.step(command.clone());
        engine.try_step(command).unwrap();
    }
    let step = match life {
        Life::Retired => Command::Retire(3),
        life => Command::Life { owner: 3, life },
    };
    let reply = Command::Deliver {
        ticket: 1,
        completion: REPLY,
    };
    let (before, records) = (engine.observe(), engine.records());
    for (command, lacks) in [
        (
            &step,
            if life == Life::HiddenPaused {
                "pause one owner"
            } else {
                "root-owned work"
            },
        ),
        (&reply, "no numbered stream receiver"),
    ] {
        let refused = engine.try_step(command.clone()).unwrap_err();
        assert!(refused.lacks.contains(lacks), "{refused}");
        assert_eq!(
            (engine.observe(), engine.records()),
            (before.clone(), records.clone())
        );
    }
    if apply {
        assert_eq!(model.step(step).verdict, Verdict::Accepted);
    }
    let verdict = model.step(reply.clone()).verdict;
    if life == Life::HiddenPaused {
        if verdict != Verdict::OwnerPaused {
            return Err("the model delivered to its paused owner".into());
        }
        let active = Command::Life {
            owner: 3,
            life: Life::Active,
        };
        assert_eq!(model.step(active).verdict, Verdict::Accepted);
        assert_eq!(model.step(reply).verdict, Verdict::Accepted);
        drain_alike(&mut model, &mut engine);
        return Ok(verdict);
    }
    // The authored hiding, posted from the visible sender, clears the root's
    // `primary` request.
    let host = engine.host.as_mut().unwrap();
    assert!(host.controls.contains_key("Ask"), "the sender is visible");
    if apply {
        assert_eq!(host.control("retire"), Verdict::Accepted);
    }
    if host.cancelled() != [1] {
        return Err("the root's stream request was not cancelled".into());
    }
    assert!(!host.controls.contains_key("Ask"));
    assert_eq!(host.run(), Verdict::Idle);
    assert_eq!(model.step(Command::Drain).verdict, Verdict::Idle);
    Ok(verdict)
}

/// Both sides drain, and each answers Idle.
fn drain_alike(model: &mut Model<Fixture>, engine: &mut Subject<'_>) {
    let expected = model.step(Command::Drain).verdict;
    let actual = engine.try_step(Command::Drain).unwrap().verdict;
    assert_eq!((expected, actual), (Verdict::Idle, Verdict::Idle));
}

/// What `try_step` does with `can_step`'s refusal removed: the seed of a
/// fixture control posted while suspended.
fn step_past_the_gate<E: Boundary>(engine: &mut Subject<'_, E>, command: Command) -> Response {
    let before = engine.observed.clone();
    let mut response = engine.model.step(command.clone());
    if let Ok(driven) = engine.drive(&command, &before, &response) {
        response.verdict = driven.verdict();
    }
    engine.project(&mut response, &before, None);
    response
}

#[derive(Clone, Copy, PartialEq)]
enum SuspendedSeed {
    None,
    /// The adapter forgets the subject's press it posted.
    ForgetPress,
    /// The adapter takes the step its gate refuses.
    PastGate,
    /// Timer: the delivery posts its payload configuration while suspended.
    Payload,
}

/// Every command the adapter realises by posting a fixture press, taken after
/// setup with the session suspended: the subject's own press (`Call`, whose
/// control also carries the refusal choice), the authored cancellation
/// (`Drop`), a visibility change (`Retire`, `Life`) and, on Timer, a
/// delivery, whose payload configuration is posted only while running. Each
/// is refused by name, or taken with the observation's queue equal to the
/// model's; then Resume and a drain answer alike on both sides.
fn check_suspended_press(
    app: Fixture,
    command: &Command,
    seed: SuspendedSeed,
) -> Result<&'static str, String> {
    suspended_after(app, &[], command, seed)
}

fn suspended_after(
    app: Fixture,
    first: &[Command],
    command: &Command,
    seed: SuspendedSeed,
) -> Result<&'static str, String> {
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    let prelude = app.setup().into_iter().chain(first.iter().cloned());
    for step in prelude.chain([Command::Suspend]) {
        model.step(step.clone());
        engine
            .try_step(step)
            .map_err(|refused| refused.to_string())?;
    }
    let (before, records) = (engine.observe(), engine.records());
    if seed == SuspendedSeed::Payload {
        let host = engine.host.as_mut().unwrap();
        let posted = host.post("timer-false-false", Some("1".into()));
        assert_eq!(posted, Some(Verdict::Queued));
    }
    let taken = match seed {
        SuspendedSeed::PastGate => Ok(step_past_the_gate(&mut engine, command.clone())),
        _ => engine.try_step(command.clone()),
    };
    let outcome = match taken {
        Err(refused) => {
            let reason = if matches!(command, Command::Drop(_)) {
                "no host cancellation door"
            } else {
                "suspended session queues"
            };
            assert!(refused.lacks.contains(reason), "{refused}");
            assert_eq!((engine.observe(), engine.records()), (before, records));
            "refused"
        }
        Ok(response) => {
            let expected = model.step(command.clone());
            if seed == SuspendedSeed::ForgetPress {
                engine.queue.clear();
            }
            if response.verdict != expected.verdict {
                return Err(format!(
                    "{}: engine {:?}, model {:?}",
                    command.to_text(),
                    response.verdict,
                    expected.verdict
                ));
            }
            "taken"
        }
    };
    // A control run at Resume shows in what the ticket's delivery then
    // answers. After a second press it answers by the press's own records.
    let mut steps = vec![Command::Resume, Command::Drain, Command::Drain];
    if !matches!(command, Command::Call { .. }) {
        steps.push(Command::Deliver {
            ticket: 1,
            completion: REPLY,
        });
    }
    for step in steps {
        // Subscription's stream has no delivery to compare.
        let Ok(actual) = engine.try_step(step.clone()) else {
            continue;
        };
        let expected = model.step(step.clone());
        if (actual.verdict, &actual.observation.queued)
            != (expected.verdict, &expected.observation.queued)
        {
            return Err(format!(
                "{} then {}: engine {:?} {:?}, model {:?} {:?}",
                command.to_text(),
                step.to_text(),
                actual.verdict,
                actual.observation.queued,
                expected.verdict,
                expected.observation.queued
            ));
        }
    }
    Ok(outcome)
}

#[test]
fn every_fixture_press_under_suspension_is_queued_or_refused() {
    let press = Command::Call {
        call: exact_model::Call::Posted,
        owner: 3,
        action: 0,
    };
    let hidings = [
        Command::Retire(3),
        Command::Life {
            owner: 3,
            life: Life::Inactive,
        },
        Command::Life {
            owner: 3,
            life: Life::HiddenKept,
        },
    ];
    let reply = Command::Deliver {
        ticket: 1,
        completion: REPLY,
    };
    let mut outcomes = BTreeMap::<_, Vec<_>>::new();
    for app in Fixture::ALL {
        let mut commands = vec![press.clone(), Command::Drop(1)];
        commands.extend(hidings.iter().cloned());
        if app == Fixture::Timer {
            commands.push(reply.clone());
        }
        for command in commands {
            let outcome = check_suspended_press(app, &command, SuspendedSeed::None);
            let outcome = outcome.unwrap_or_else(|failure| panic!("{app:?}: {failure}"));
            let family = command.to_text();
            let family = family.split(' ').next().unwrap().to_string();
            outcomes.entry((family, outcome)).or_default().push(app);
        }
        // The refusal choice is the press's own control, chosen before Suspend.
        let refusing = suspended_after(app, &[Command::RefuseNext], &press, SuspendedSeed::None);
        let refusing = refusing.unwrap_or_else(|failure| panic!("{app:?}: {failure}"));
        outcomes
            .entry(("refusing call".into(), refusing))
            .or_default()
            .push(app);
    }
    for ((family, outcome), apps) in &outcomes {
        println!("{family} under suspension: {outcome} on {}", apps.len());
    }
    let count = |family: &str, outcome| outcomes.get(&(family.into(), outcome)).map_or(0, Vec::len);
    assert_eq!(count("call", "taken"), 10);
    assert_eq!(count("refusing call", "taken"), 10);
    assert_eq!(count("drop", "refused"), 10);
    assert_eq!(count("retire", "refused") + count("life", "refused"), 30);
    assert_eq!(count("deliver", "taken"), 1);
    // Bypassing the Drop refusal still posts no authored control.
    assert_eq!(
        check_suspended_press(Fixture::Overlap, &Command::Drop(1), SuspendedSeed::PastGate),
        Ok("taken")
    );
    // Seeds: the subject's queued press left out of the observation, and each
    // fixture control taken past the gate.
    let seeds = [
        (
            Fixture::Overlap,
            press.clone(),
            SuspendedSeed::ForgetPress,
            "call post 3 0 then resume: \
          engine Accepted [], model Accepted [(3, 0)]",
        ),
        (
            Fixture::Counter,
            hidings[0].clone(),
            SuspendedSeed::PastGate,
            "retire 3: \
          engine Suspended, model Accepted",
        ),
        (
            Fixture::Counter,
            hidings[1].clone(),
            SuspendedSeed::PastGate,
            "life 3 Inactive: \
          engine Suspended, model Accepted",
        ),
        (
            Fixture::Timer,
            reply,
            SuspendedSeed::Payload,
            "deliver 1 0 value 1 then drain: \
          engine Accepted [], model Idle []",
        ),
    ];
    for (app, command, seed, refusal) in seeds {
        let refused = check_suspended_press(app, &command, seed).unwrap_err();
        assert_eq!(refused, refusal);
        println!("{app:?} seed refused: {refused}");
    }
    let refusing = [Command::RefuseNext];
    let seeded = suspended_after(
        Fixture::RefusedCommit,
        &refusing,
        &press,
        SuspendedSeed::ForgetPress,
    );
    let seeded = seeded.unwrap_err();
    assert_eq!(
        seeded,
        "call post 3 0 then resume: engine Accepted [], model Accepted [(3, 0)]"
    );
    println!("RefusedCommit refusing seed refused: {seeded}");
}

/// On Overlap a reply already spent is delivered again after its sender is
/// retired. Both sides refuse it: the model by the gone owner, which it checks
/// before the spent capability; the engine by the capability's own spent
/// state. Without the retirement both answer Consumed.
fn check_spent_reply(retire: bool, model_retires: bool, engine_spends: bool) -> Result<(), String> {
    let app = Fixture::Overlap;
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    for step in app.setup() {
        model.step(step.clone());
        engine.try_step(step).unwrap();
    }
    let reply = |ticket| Command::Deliver {
        ticket,
        completion: REPLY,
    };
    let mut steps = vec![(reply(1), true, engine_spends), (reply(2), true, true)];
    if retire {
        steps.push((Command::Retire(3), model_retires, true));
    }
    for (step, on_model, on_engine) in steps {
        let expected = on_model.then(|| model.step(step.clone()).verdict);
        if on_engine {
            let actual = engine
                .try_step(step.clone())
                .map_err(|refused| refused.to_string())?;
            assert_eq!(engine.not_driven(), None, "{}", step.to_text());
            assert_eq!(Some(actual.verdict), expected.or(Some(actual.verdict)));
        }
    }
    let expected = model.step(reply(1)).verdict;
    let actual = engine.try_step(reply(1)).unwrap().verdict;
    match (retire, expected, actual) {
        (true, Verdict::OwnerGone, Verdict::Consumed)
        | (false, Verdict::Consumed, Verdict::Consumed) => Ok(()),
        (true, Verdict::OwnerGone, actual) => Err(format!(
            "the engine answered {actual:?}, not by the spent capability"
        )),
        (true, expected, _) => Err(format!(
            "the model answered {expected:?}, not by its gone owner"
        )),
        _ => Err(format!(
            "without the retirement: model {expected:?}, engine {actual:?}"
        )),
    }
}

#[test]
fn a_spent_reply_after_its_sender_is_retired() {
    let findings: toml::Value = include_str!("../findings.toml").parse().unwrap();
    let mut rows = findings["contract"].as_array().unwrap().iter();
    let row = rows.find(|row| row["name"].as_str() == Some("spent-reply-after-its-sender-retires"));
    let row = row.unwrap();
    assert_eq!(row["fixtures"].as_array().unwrap()[..], [3.into()]);
    assert_eq!(row["verdicts"].as_str(), Some("OwnerGone/Consumed"));
    check_spent_reply(true, true, true).unwrap();
    check_spent_reply(false, true, true).unwrap();
    // Seeds: the model keeps the sender, and the subject's reply is not spent.
    let seeded = check_spent_reply(true, false, true).unwrap_err();
    assert_eq!(seeded, "the model answered Consumed, not by its gone owner");
    println!("spent reply seed refused: {seeded}");
    let seeded = check_spent_reply(true, true, false).unwrap_err();
    // An unspent reply is root-owned work, which the hiding cannot retire.
    assert_eq!(
        seeded,
        "Cannot take retire 3: hiding the sender cannot retire or inactivate its root-owned work"
    );
    println!("spent reply seed refused: {seeded}");
}

/// Each alternative history of the spent-reply record is its difference:
/// both replies spent, the sender's visit retired, a spent reply delivered
/// again answers OwnerGone on the model and Consumed on the engine; without
/// the retirement both answer Consumed.
#[test]
fn spent_reply_alternatives_are_its_difference() {
    let findings: toml::Value = include_str!("../findings.toml").parse().unwrap();
    let mut rows = findings["contract"].as_array().unwrap().iter();
    let row = rows.find(|row| row["name"].as_str() == Some("spent-reply-after-its-sender-retires"));
    let alternatives = row.unwrap()["alternatives"].as_array().unwrap();
    assert_eq!(alternatives.len(), 5);
    let app = Fixture::Overlap;
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let last_pair = |tail: &str| {
        let text = format!("exact-schedule 2 {} 0\n{tail}", app as u16);
        let mut model = app.model();
        let mut engine = harness.subject(PressMode::Posted);
        for step in app.setup() {
            model.step(step.clone());
            engine.try_step(step).unwrap();
        }
        let mut pair = None;
        for step in Schedule::from_text(&text).unwrap().commands {
            let expected = model.step(step.clone()).verdict;
            let actual = engine.try_step(step.clone()).unwrap();
            assert_eq!(engine.not_driven(), None, "{}", step.to_text());
            pair = Some((expected, actual.verdict));
        }
        pair.unwrap()
    };
    for tail in alternatives {
        let tail = tail.as_str().unwrap();
        assert_eq!(
            last_pair(tail),
            (Verdict::OwnerGone, Verdict::Consumed),
            "{tail}"
        );
        assert_eq!(tail.matches("retire 1\n").count(), 1);
        let control = tail.replace("retire 1\n", "");
        assert_eq!(
            last_pair(&control),
            (Verdict::Consumed, Verdict::Consumed),
            "{control}"
        );
    }
}

/// The four visibility rows the gate refuses while suspended, taken past it
/// on every fixture whose sender can be hidden first: the step itself
/// differs, the model applying the change at once and the engine answering
/// Suspended with its control queued.
#[test]
fn visibility_while_suspended_differs_at_the_step() {
    let life = |life| Command::Life { owner: 3, life };
    let inactive = [life(Life::Inactive)];
    let cases: [(&[Command], Command); 4] = [
        (&[], Command::Retire(3)),
        (&[], life(Life::Inactive)),
        (&inactive, life(Life::Active)),
        (&inactive, life(Life::HiddenKept)),
    ];
    let mut outcomes = BTreeMap::<String, Vec<Fixture>>::new();
    for app in Fixture::ALL {
        for (first, command) in &cases {
            let gated = suspended_after(app, first, command, SuspendedSeed::None);
            let taken = suspended_after(app, first, command, SuspendedSeed::PastGate);
            let outcome = match (gated, taken) {
                (Err(refused), _) if refused.starts_with("Cannot take") => {
                    format!(
                        "{}: the hiding before Suspend is refused",
                        command.to_text()
                    )
                }
                // Timer's gated leg ends at the inactive-timer record's cell.
                (Ok("refused") | Err(_), Err(difference)) => difference,
                other => panic!("{app:?} {}: {other:?}", command.to_text()),
            };
            outcomes.entry(outcome).or_default().push(app);
        }
    }
    for (outcome, apps) in &outcomes {
        println!("{outcome}: {apps:?}");
    }
    let count = |outcome: &str| outcomes.get(outcome).map_or(0, Vec::len);
    let differs = |row: &str| count(&format!("{row}: engine Suspended, model Accepted"));
    let refused = |row: &str| count(&format!("{row}: the hiding before Suspend is refused"));
    assert_eq!(differs("retire 3") + differs("life 3 Inactive"), 20);
    assert_eq!(differs("life 3 Active") + differs("life 3 HiddenKept"), 12);
    assert_eq!(refused("life 3 Active") + refused("life 3 HiddenKept"), 8);
    assert_eq!(outcomes.len(), 6, "every taken step differs at the step");
}

/// On RetiredReply the fixture's one visibility control hides both senders'
/// "Ask" controls. With a sibling argument created and ticket 1 answered,
/// `life 3 Inactive` would hide owner 4's control while the model keeps owner
/// 4 active, so the adapter refuses the step by name and leaves every record
/// as it was. Seed: the step taken past the gate; the engine shows neither
/// sender's control while the model's owner 4 is live.
fn check_sibling_hiding(past_gate: bool) -> Result<(), String> {
    let app = Fixture::RetiredReply;
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    let sibling = Command::Create {
        parent: 2,
        kind: OwnerKind::Argument,
        key: 4,
    };
    let reply = Command::Deliver {
        ticket: 1,
        completion: REPLY,
    };
    for step in [app.setup(), vec![sibling, reply]].concat() {
        model.step(step.clone());
        engine.try_step(step).unwrap();
    }
    assert_eq!(engine.senders, [3, 4]);
    let shown = |engine: &Subject<'_>| {
        let controls = &engine.host.as_ref().unwrap().controls;
        ["Ask", "Ask again"].map(|id| controls.contains_key(id))
    };
    assert_eq!(shown(&engine), [true, true]);
    let hide = Command::Life {
        owner: 3,
        life: Life::Inactive,
    };
    if !past_gate {
        let before = (engine.observe(), engine.records());
        let sibling_alone = Command::Life {
            owner: 4,
            life: Life::Inactive,
        };
        let refused = engine
            .try_step(sibling_alone)
            .map_or_else(|refused| refused, |_| panic!("taken"));
        assert_eq!(
            refused.lacks,
            "the fixture has no control for a sibling sender's visibility alone"
        );
        let refused = engine
            .try_step(hide)
            .map_or_else(|refused| refused, |_| panic!("taken"));
        assert_eq!((engine.observe(), engine.records()), before);
        return (refused.lacks
            == "the fixture's visibility control covers a sibling sender the model's step leaves as it was")
            .then_some(())
            .ok_or_else(|| refused.to_string());
    }
    let expected = model.step(hide.clone()).observation;
    step_past_the_gate(&mut engine, hide);
    let live = |owner| owner_live(&expected, owner, None);
    match (live(3), live(4), shown(&engine)) {
        (false, true, [false, false]) => Err(
            "life 3 Inactive: the engine shows neither sender's control, the model keeps owner 4 active".into(),
        ),
        other => {
            println!("no difference at the hiding: {other:?}");
            Ok(())
        }
    }
}

#[test]
fn a_hiding_that_covers_a_sibling_sender_is_refused() {
    check_sibling_hiding(false).unwrap();
    let seeded = check_sibling_hiding(true).unwrap_err();
    assert_eq!(
        seeded,
        "life 3 Inactive: the engine shows neither sender's control, the model keeps owner 4 active"
    );
    println!("sibling hiding seed refused: {seeded}");
}

/// On Overlap after setup, action 0 sent again to the occupied primary and
/// secondary slots cancels tickets 1 and 2 on the engine, which the adapter
/// settles, while the drain's observation, the model's, keeps both pending:
/// the drain counts as matched. Delivering ticket 1 shows the difference: the
/// model accepts it and writes 1, the engine answers Cancelled. Without the
/// second send the delivery is accepted on both sides.
fn check_occupied_resend(resend: bool) -> Result<(), String> {
    let app = Fixture::Overlap;
    let harness = Harness::new(&Prepared::compile(app).unwrap()).unwrap();
    let mut model = app.model();
    let mut engine = harness.subject(PressMode::Posted);
    for step in app.setup() {
        model.step(step.clone());
        engine.try_step(step).unwrap();
    }
    if resend {
        let post = Command::Call {
            call: exact_model::Call::Posted,
            owner: 3,
            action: 0,
        };
        for step in [post, Command::Drain] {
            let expected = model.step(step.clone()).verdict;
            let actual = engine.try_step(step).unwrap().verdict;
            assert_eq!(expected, actual);
        }
    }
    let pending = |ticket| {
        engine.observe().capabilities.iter().any(|view| {
            view.work.identity.ticket == ticket && matches!(view.status, Status::Pending { .. })
        })
    };
    let settled: Vec<_> = engine.settled.iter().copied().collect();
    let drained = (pending(1) && pending(2), settled);
    let reply = Command::Deliver {
        ticket: 1,
        completion: REPLY,
    };
    let expected = model.step(reply.clone());
    let actual = engine.try_step(reply).unwrap();
    let delivered = (
        expected.verdict,
        expected.observation.state[&0],
        actual.verdict,
        engine.observe().state[&0],
    );
    match (drained, delivered) {
        ((true, settled), (Verdict::Accepted, 1, Verdict::Cancelled, 0)) if settled == [1, 2] => {
            Ok(())
        }
        other => Err(format!("{other:?}")),
    }
}

#[test]
fn a_resend_to_occupied_slots_differs_at_the_drain() {
    check_occupied_resend(true).unwrap();
    // Seed: the record's control, without the second send, run as its schedule.
    let seeded = check_occupied_resend(false).unwrap_err();
    assert_eq!(seeded, "((true, []), (Accepted, 1, Accepted, 1))");
    println!("occupied-slot seed refused: {seeded}");
}
