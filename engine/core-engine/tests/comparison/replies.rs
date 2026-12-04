use super::*;
use exact_engine_calls::AppSources;
use exact_engine_interim::Calling;
use exact_runner::DataSource;
use std::collections::BTreeSet;

#[path = "replies/actions.rs"]
mod actions;
#[path = "replies/hostile.rs"]
mod hostile;
#[path = "replies/named.rs"]
pub(super) mod named;
#[path = "replies/plans.rs"]
mod plans;
#[path = "replies/requests.rs"]
mod requests;
#[path = "replies/strict.rs"]
pub(super) mod strict;
#[path = "replies/summed.rs"]
mod summed;

include!("replies/carrier.rs");
include!("replies/schedules.rs");

pub(super) fn call_program(plan: &Plan, case: &contract_difftest::script::Case) -> Run {
    let mut core = Carrier::new(hosts(plan, false).unwrap().0, Calls::take_calls);
    let engine =
        Calling::<AppSources>::new(&plan.encode(), 7, Box::new(Measurer), VIEWPORT, Links::ALL)
            .unwrap();
    let mut interim = Carrier::new(Host::new(engine, plan), Calls::take_calls);
    let mut oracle = contract_difftest::oracle::Oracle::for_case(plan, case);
    let mut run = Run::default();
    compare(
        &mut run,
        "open",
        core.receipt(&Input::Open("/")),
        interim.receipt(&Input::Open("/")),
    );
    let initial_clock = case
        .launch
        .clock
        .map(contract_difftest::script::Event::Clock);
    let mut settle = |run: &mut Run,
                      core: &mut Carrier<CoreEngine>,
                      interim: &mut Carrier<Calling<AppSources>>| {
        for _ in 0..64 {
            let Some(index) = interim.next(false) else {
                return;
            };
            let Release::Call(work) = &interim.issued[index].1 else {
                panic!("synchronous app source answer")
            };
            let exact_plan::Value::List(args) = exact_plan::Value::from_bytes(&work.args).unwrap()
            else {
                panic!("encoded call arguments")
            };
            let value = oracle.query(&work.source, &args).unwrap();
            let answer = Reply::Called(Ok(value.to_bytes()));
            let label = format!("deliver {}", work.target);
            if index >= core.issued.len() {
                run.difference(
                    &label,
                    format!(
                        "core has {} releases, interim has {}",
                        core.issued.len(),
                        interim.issued.len()
                    ),
                );
                return;
            }
            compare(
                run,
                &label,
                core.answer(index, answer.clone()),
                interim.answer(index, answer),
            );
        }
        panic!("synchronous causes did not settle in 64 replies");
    };
    settle(&mut run, &mut core, &mut interim);
    for event in initial_clock.iter().chain(&case.events) {
        let a = case_input(&mut core.host, event).map_err(|v| format!("{v:?}"));
        let b = case_input(&mut interim.host, event).map_err(|v| format!("{v:?}"));
        compare(
            &mut run,
            &event.label(),
            core.observe(Outcome::Press(a)),
            interim.observe(Outcome::Press(b)),
        );
        settle(&mut run, &mut core, &mut interim);
    }
    run
}

/// A schedule's class against the core, or the current engine's own summary.
enum Ran {
    Class(&'static str, Option<String>),
    Refused(Vec<String>),
    Summary(String),
}

/// One schedule through the current engine and, when admitted, the core. Every reply is
/// built once from the current engine's release and the same bytes reach both engines.
fn run_schedule<E: Engine + Deadlines>(
    fixture: &plans::Fixture,
    label: &str,
    steps: &[Input],
    current: impl Fn() -> Carrier<E>,
    host: exact_core_engine::HostInputs,
    against_core: bool,
    seed: strict::Seed,
) -> Ran {
    let missing = if against_core {
        exact_core_link::admit(&fixture.plan).unwrap().missing
    } else {
        BTreeMap::new()
    };
    if against_core && !missing.is_empty() {
        return Ran::Refused(missing.keys().cloned().collect());
    }
    let mut right = current();
    let mut left = against_core.then(|| {
        let engine = CoreEngine::new(&fixture.plan, 7, host).unwrap();
        let mut host = Host::new(engine, &fixture.plan);
        if seed == strict::Seed::Renumbered {
            host.identities.seed = scene::Seed::Renumbered;
        }
        Carrier::new(host, Calls::take_calls)
    });
    let mut run = Run::default();
    let mut controller = Vec::new();
    let mut seeding = strict::Seeding::new(seed, steps);
    let inputs = std::iter::once(Input::Open("/"))
        .chain(steps.iter().cloned())
        .chain([Input::Observe]);
    let mut perform = |input: &Input, right: &mut Carrier<E>| {
        let delivery = match *input {
            Input::Reply(index, answer) | Input::Replay(index, answer) => {
                Some((index, answer, matches!(input, Input::Replay(..))))
            }
            _ => None,
        };
        let (expected, shared) = match delivery {
            Some((index, answer, replay)) => {
                let release = &right
                    .issued
                    .get(index)
                    .unwrap_or_else(|| {
                        panic!(
                            "{} {label} {input:?}: reference released {} tickets",
                            fixture.name,
                            right.issued.len()
                        )
                    })
                    .1;
                let reply = answer.for_release(release);
                let core_reply = seeding
                    .answer_for(index, answer)
                    .for_release(&right.issued[index].1);
                (
                    right.deliver(index, reply, replay),
                    Some((index, core_reply, replay)),
                )
            }
            None => (right.receipt(input), None),
        };
        assert!(
            matches!(expected.revision, Ok(None) | Ok(Some(Verdict::Accepted))),
            "{} {label} {input:?}: {:?}",
            fixture.name,
            expected.revision
        );
        assert!(
            !matches!(
                expected.outcome,
                Outcome::Press(Err(_)) | Outcome::Open(Err(_))
            ),
            "{} {label} {input:?}: {:?}",
            fixture.name,
            expected.outcome
        );
        controller.push(format!(
            "{:?} +{} -{} {}{} {:?}",
            expected.outcome,
            expected.releases.len(),
            expected.cancelled.len(),
            if expected.scene.published {
                "publish"
            } else {
                "quiet"
            },
            if expected.turns.is_empty() {
                "/no-turn"
            } else {
                ""
            },
            expected.texts.values().next(),
        ));
        let Some(actual) = left.as_mut() else {
            return;
        };
        let ordinal = controller.len() - 1;
        let step = match input {
            Input::Reply(ticket, _) => format!("{ordinal} reply {ticket}"),
            Input::Replay(ticket, _) => format!("{ordinal} replay {ticket}"),
            _ => format!("{ordinal} {input:?}"),
        };
        let receipt = match shared {
            Some((index, _, _)) if index >= actual.issued.len() => {
                run.difference(
                    &step,
                    format!(
                        "core has {} releases, interim has {}",
                        actual.issued.len(),
                        right.issued.len()
                    ),
                );
                return;
            }
            Some((index, reply, replay)) => actual.deliver(index, reply, replay),
            None if seed == strict::Seed::WiderViewport && matches!(input, Input::Resize(_)) => {
                let Input::Resize(mut viewport) = *input else {
                    unreachable!()
                };
                viewport.width += 1.;
                actual.receipt(&Input::Resize(viewport))
            }
            None => actual.receipt(input),
        };
        compare_as(&mut run, &step, seeding.receipt(receipt), expected, true);
    };
    for input in inputs {
        if let Input::Drain(reverse, answer) = input {
            let mut remaining = 32;
            while let Some(next) = right.next(reverse) {
                assert!(
                    remaining > 0,
                    "{} {label}: draining never settled",
                    fixture.name
                );
                remaining -= 1;
                perform(&Input::Reply(next, answer), &mut right);
            }
        } else {
            perform(&input, &mut right);
        }
    }
    if !against_core {
        return Ran::Summary(controller.join(" | "));
    }
    if run.other.is_none() && run.summed.is_some() {
        return Ran::Class("summed", run.past_detail());
    }
    let class = ["equal", "unit", "differs", "refused"][run.class()];
    Ran::Class(class, run.past_detail())
}

/// The stock measurer, or the one whose baseline is on the layout grid.
fn platform(grid: bool) -> Box<dyn Platform> {
    if grid {
        Box::new(GridBaseline)
    } else {
        Box::new(Measurer)
    }
}

fn current_carrier(fixture: &plans::Fixture, grid: bool) -> Box<dyn Fn() -> Carrier<Interim> + '_> {
    Box::new(move || {
        let host = reference_measured(&fixture.plan, VIEWPORT, platform(grid)).unwrap();
        Carrier::new(host, |_| Vec::new())
    })
}

fn calling_carrier(
    fixture: &plans::Fixture,
    grid: bool,
) -> Box<dyn Fn() -> Carrier<Calling<AppSources>> + '_> {
    Box::new(move || {
        let engine = Calling::<AppSources>::new(
            &fixture.plan.encode(),
            7,
            platform(grid),
            VIEWPORT,
            Links::ALL,
        )
        .unwrap();
        Carrier::new(Host::new(engine, &fixture.plan), Calls::take_calls)
    })
}

/// Run one named schedule of one fixture through both engines.
fn run_named(
    fixture: &plans::Fixture,
    label: &str,
    steps: &[Input],
    against_core: bool,
    seed: strict::Seed,
) -> Ran {
    run_measured(fixture, label, steps, against_core, seed, false)
}

/// One named schedule on the stock host, or on the host whose baseline is on the grid.
fn run_measured(
    fixture: &plans::Fixture,
    label: &str,
    steps: &[Input],
    against_core: bool,
    seed: strict::Seed,
    grid: bool,
) -> Ran {
    let host = if grid {
        grid_baseline_inputs()
    } else {
        measured()
    };
    if fixture.kind.calls() {
        let current = calling_carrier(fixture, grid);
        run_schedule(fixture, label, steps, current, host, against_core, seed)
    } else {
        let current = current_carrier(fixture, grid);
        run_schedule(fixture, label, steps, current, host, against_core, seed)
    }
}

/// One named schedule held to bit-equal frames on every catalogue. A typography catalogue
/// publishes each text's first-line baseline, the core's on the 1/64 px grid it lays out on
/// and the current engine's as its host measured it (LLP 1190). The stock host's baseline,
/// 12.8 px at 16, is between grid points, so a stock run that shows a text is there within
/// the unit at best. Such a run is repeated with only that metric rounded to the grid, for
/// both engines, and the repeat is the answer.
fn run_exact(fixture: &plans::Fixture, label: &str, steps: &[Input], seed: strict::Seed) -> Ran {
    let stock = run_named(fixture, label, steps, true, seed);
    if !cfg!(exact_typography) || !matches!(stock, Ran::Class("unit", None)) {
        return stock;
    }
    run_measured(fixture, label, steps, true, seed, true)
}

fn matrix(against_core: bool) {
    let mut fixtures = plans::fixtures();
    fixtures.extend(plans::catalogue());
    let mut totals = BTreeMap::<String, usize>::new();
    let mut ledger = String::new();
    for fixture in &fixtures {
        for (label, steps) in extra_schedules(fixture) {
            match run_named(fixture, label, &steps, against_core, strict::Seed::None) {
                Ran::Summary(summary) => println!("{}\t{label}\t{summary}", fixture.name),
                Ran::Refused(keys) => {
                    for key in &keys {
                        *totals.entry(format!("refused {key}")).or_default() += 1;
                    }
                    *totals.entry("refused".into()).or_default() += 1;
                    ledger.push_str(&format!(
                        "{}\t{label}\trefused {}\n",
                        fixture.name,
                        keys.join(" ")
                    ));
                }
                Ran::Class(class, detail) => {
                    *totals.entry(class.into()).or_default() += 1;
                    if let Some(detail) = &detail {
                        println!("{}\t{label}\t{class}\t{detail}", fixture.name);
                    }
                    let class = match detail {
                        Some(detail) => format!("{class} {detail}"),
                        None => class.into(),
                    };
                    ledger.push_str(&format!("{}\t{label}\t{class}\n", fixture.name));
                }
            }
        }
    }
    println!("reply plans={} {totals:?}", fixtures.len());
    if against_core {
        strict::check_reply_ledger(&ledger);
        assert_eq!(totals.get("differs").copied().unwrap_or(0), 0);
    }
}

#[test]
#[ignore = "runs the generated reply schedules in the hourly suite"]
fn current_engine_reply_schedules() {
    matrix(false);
}

#[test]
#[ignore = "runs the generated reply schedules in the hourly suite"]
fn replies_compare_on_every_admitted_plan() {
    matrix(true);
}

#[test]
fn source_slice_must_be_admitted() {
    let fixture = plans::fixtures().remove(0);
    assert_eq!(fixture.name, "source-slice");
    let admission = exact_core_link::admit(&fixture.plan).unwrap();
    assert!(admission.missing.is_empty(), "{:?}", admission.missing);
}

#[test]
fn fetch_slices_must_be_admitted() {
    for fixture in plans::fixtures()
        .into_iter()
        .filter(|f| matches!(f.kind, plans::Kind::Fetch | plans::Kind::Route))
    {
        let admission = exact_core_link::admit(&fixture.plan).unwrap();
        assert!(
            admission.missing.is_empty(),
            "{} {:?}",
            fixture.name,
            admission.missing
        );
    }
}

#[test]
fn fetch_mutations_must_be_admitted_in_each_mode() {
    for fixture in plans::fixtures()
        .into_iter()
        .filter(|f| f.kind == plans::Kind::Mutation)
    {
        let admission = exact_core_link::admit(&fixture.plan).unwrap();
        assert!(
            admission.missing.is_empty(),
            "{} {:?}",
            fixture.name,
            admission.missing
        );
    }
}

#[test]
fn refused_source_delivery_keeps_the_presented_value_reports_failure_and_spends_the_ticket() {
    let source = r#"component App
  resource answer = read() as shape number
  derive level = answer == 0 ? 1 : answer
  view
    column
      text `number ${answer}` role="heading" aria-level=level testId="answer"
      text `${pending(answer)} ${failed(answer)}` testId="phase"
      button "Retry" press=retry width=96 testId="retry"
  action retry
    refresh answer
"#;
    let plan = contract::compile(source).unwrap();
    let mut host = Carrier::new(hosts(&plan, false).unwrap().0, Calls::take_calls);
    let boot = host.receipt(&Input::Open("/"));
    assert_eq!(boot.releases.len(), 1);
    assert_eq!(boot.revision, Ok(Some(Verdict::Accepted)));
    let refused = host.receipt(&Input::Reply(0, Answer::Value(7)));
    assert_eq!(refused.outcome, Outcome::Delivery(Verdict::CommitRefused));
    assert_eq!(refused.revision, Ok(Some(Verdict::Accepted)));
    let text = |receipt: &Receipt, at: usize| format!("{:?}", receipt.texts.values().nth(at));
    assert_eq!(
        text(&refused, 1),
        text(&boot, 1),
        "the presented value is kept"
    );
    assert!(
        text(&refused, 2).contains("false true"),
        "{}",
        text(&refused, 2)
    );
    assert!(refused.releases.is_empty() && refused.cancelled.is_empty());
    let late = host.receipt(&Input::Reply(0, Answer::Value(2)));
    assert_eq!(late.outcome, Outcome::Delivery(Verdict::Consumed));
    assert_eq!(late.texts, refused.texts);
    let reissued = host.receipt(&Input::Press("retry"));
    assert_eq!(reissued.releases.len(), 1);
    assert_eq!(
        reissued.texts, boot.texts,
        "the replacement request is already pending"
    );
    let landed = host.receipt(&Input::Reply(1, Answer::Value(2)));
    assert_eq!(landed.outcome, Outcome::Delivery(Verdict::Accepted));
    assert!(landed.scene.published);
}

/// A durable completion answers no one-shot work. Delivered to an app call or to HTTP
/// work it is a refused reply that spends the capability, in the core as in the current
/// engine, journal and scene alike; a core that took it for the work's answer is caught.
#[test]
fn a_durable_completion_is_a_refused_reply_in_both_engines() {
    use Answer::{Durable, Value};
    use Input::{Open, Reply};
    for name in ["source-slice", "app-source", "state-arguments"] {
        let fixture = plans::fixtures()
            .into_iter()
            .find(|p| p.name == name)
            .unwrap();
        let steps = [Reply(0, Durable), Reply(0, Value(1))];
        match run_named(&fixture, "durable", &steps, true, strict::Seed::None) {
            Ran::Class("equal" | "unit", _) => {}
            Ran::Class(class, detail) => panic!("{name}: {class} {detail:?}"),
            Ran::Refused(keys) => panic!("{name}: refused {keys:?}"),
            Ran::Summary(summary) => panic!("{name}: {summary}"),
        }
        let core = || {
            let mut carrier =
                Carrier::new(hosts(&fixture.plan, false).unwrap().0, Calls::take_calls);
            carrier.receipt(&Open("/"));
            carrier
        };
        let mut host = core();
        let refused = host.receipt(&Reply(0, Durable));
        assert_eq!(refused.outcome, Outcome::Delivery(Verdict::ReplyRefused));
        let spent = host.receipt(&Reply(0, Value(1)));
        assert_eq!(spent.outcome, Outcome::Delivery(Verdict::Consumed));
        let mut taken = Run::default();
        compare(
            &mut taken,
            "a durable completion taken for the answer",
            core().receipt(&Reply(0, Value(1))),
            core().receipt(&Reply(0, Durable)),
        );
        assert!(taken.other.is_some(), "{name}: the seed is not caught");
    }
}

#[test]
fn reply_comparison_catches_each_seed_at_its_own_checkpoint() {
    use Answer::Value;
    use Input::{Open, Press, Reply};
    let fixture = plans::fixtures()
        .into_iter()
        .find(|p| p.name == "state-arguments")
        .unwrap();
    let boot = || {
        let mut carrier = Carrier::new(reference_host(&fixture.plan).unwrap(), |_| Vec::new());
        let initial = carrier.receipt(&Open("/"));
        assert_eq!(initial.releases.len(), 2);
        carrier
    };
    let mut wrong_ticket = Run::default();
    compare(
        &mut wrong_ticket,
        "wrong ticket",
        boot().receipt(&Reply(1, Value(1))),
        boot().receipt(&Reply(0, Value(1))),
    );
    let ticket = wrong_ticket.other.unwrap();
    assert!(
        ticket.contains("turn journal")
            && ticket.contains("Deliver(1)")
            && ticket.contains("Deliver(2)"),
        "{ticket}"
    );

    let mut changed_body = Run::default();
    compare(
        &mut changed_body,
        "changed body field",
        boot().receipt(&Reply(0, Value(2))),
        boot().receipt(&Reply(0, Value(1))),
    );
    let field = changed_body.other.unwrap();
    assert!(
        field.contains("number 1") && field.contains("number 2"),
        "{field}"
    );

    let mut dropped_cancellation = Run::default();
    let mut dropped = boot().receipt(&Press("refresh"));
    assert_eq!(dropped.cancelled.len(), 1);
    dropped.cancelled.clear();
    compare(
        &mut dropped_cancellation,
        "dropped cancellation",
        dropped,
        boot().receipt(&Press("refresh")),
    );
    let cancellation = dropped_cancellation.other.unwrap();
    assert!(
        cancellation.contains("cancelled tickets: core [], interim [1]"),
        "{cancellation}"
    );
    println!("seed refusals {ticket}\n{field}\n{cancellation}");
}

#[test]
fn an_optional_reply_field_reaches_a_later_action_and_matches_the_cold_scene() {
    let source = r#"shape Item
  note: option<string>
shape Answer
  item: Item
source read() as shape Answer
  url "https://source.example/answer"
component App
  resource answer = read() as shape Answer
  state seen = "unset"
  action remember
    seen = match answer.item.note { case some(value) => value, case none => "none" }
  view
    column
      text seen testId="seen"
      button "Remember" press=remember width=96 testId="remember"
"#;
    let plan = contract::compile(source).unwrap();
    for (answer, seen) in [
        (Answer::Value(1), "yes"),
        (Answer::OptionalMissing, "none"),
        (Answer::Null, "none"),
        (Answer::Mistyped, "none"),
        (Answer::Missing, "none"),
    ] {
        let mut core = Carrier::new(hosts(&plan, false).unwrap().0, Calls::take_calls);
        let mut current = Carrier::new(reference_host(&plan).unwrap(), |_| Vec::new());
        let mut run = Run::default();
        for input in [
            Input::Open("/"),
            Input::Reply(0, answer),
            Input::Press("remember"),
        ] {
            compare(
                &mut run,
                &format!("{input:?}"),
                core.receipt(&input),
                current.receipt(&input),
            );
        }
        assert!(run.class() < 2, "{:?}", run.other.or(run.summed));
        let expected = format!("state seen = \"{seen}\"");
        assert_eq!(source.matches("state seen = \"unset\"").count(), 1);
        let cold_source = source.replace("state seen = \"unset\"", &expected);
        let cold_plan = contract::compile(&cold_source).unwrap();
        let mut cold = Carrier::new(hosts(&cold_plan, false).unwrap().0, Calls::take_calls);
        let cold = cold.receipt(&Input::Open("/"));
        let live = observe(&mut core.host, true);
        let difference = classify::classify(&live, &cold.scene);
        assert_eq!((difference.geometry, difference.other), (None, None));
    }
}

#[test]
fn a_work_capability_cannot_reach_another_construction() {
    let fixture = plans::fixtures().remove(0);
    let mut old = Carrier::new(hosts(&fixture.plan, false).unwrap().0, Calls::take_calls);
    old.receipt(&Input::Open("/"));
    let (cap, work) = &old.issued[0];
    for (session, expected) in [(8, Verdict::WrongSession), (7, Verdict::StaleGeneration)] {
        let mut engine = CoreEngine::new(&fixture.plan, session, measured()).unwrap();
        engine.open("/").unwrap();
        let calls = engine.take_calls();
        assert_eq!(calls.len(), 2);
        let value = Answer::Value(1).for_release(work);
        assert_eq!(engine.deliver(cap, value.clone()), expected);
        assert_eq!(
            engine.deliver(&calls[0].capability, value),
            Verdict::Accepted
        );
    }
}
