//! Every event and every later answer is observed at its own host turn.
use super::*;

const SOURCE: &str = include_str!("../../../../core-difftest/tests/fixtures/action.contract");

fn fixture(source: &str) -> plans::Fixture {
    let compiled = queue_fixture::compile(source);
    plans::Fixture {
        name: "action calls".into(),
        plan: Plan::decode(&compiled.encode()).unwrap(),
        kind: plans::Kind::Call,
    }
}

#[derive(Default)]
struct Schedules {
    agreed: usize,
}

impl Schedules {
    fn compare(
        &mut self,
        fixture: &plans::Fixture,
        steps: &[Input],
        seed: strict::Seed,
    ) -> Result<(), String> {
        match run_named(fixture, "actions", steps, true, seed) {
            Ran::Class("equal" | "unit", None) => {
                self.agreed += 1;
                Ok(())
            }
            Ran::Class(class, detail) => Err(format!("{class} {detail:?}")),
            Ran::Refused(keys) => Err(keys.join(", ")),
            Ran::Summary(_) => unreachable!(),
        }
    }

    fn expect(self, expected: usize) {
        assert_eq!(self.agreed, expected, "focused action schedules");
        println!("ACTION {} of {expected} schedules agreed", self.agreed);
    }
}

#[test]
fn generated_and_corpus_actions_agree_at_the_send_and_the_reply() {
    let mut schedules = Schedules::default();
    use Input::{Press, Reply};
    let mut failures = Vec::new();
    for mode in ["", " queue", " parallel"] {
        let mut rng = contract_difftest::rng::Rng::new(21);
        for _ in 0..8 {
            let start = rng.range(1, 64);
            let source = SOURCE
                .replace("count = 0", &format!("count = {start}"))
                .replace("as shape number", &format!("as shape number{mode}"));
            let f = fixture(&source);
            let steps = [
                Press("ask"),
                Press("bad"),
                Press("ask"),
                Press("clear"),
                Reply(0, Answer::Value(17)),
                Input::Drain(false, Answer::Value(23)),
                Press("ask"),
                Input::Drain(false, Answer::WrongClass),
                Press("clear"),
                Press("ask"),
                Input::Drain(false, Answer::Value(30)),
            ];
            if let Err(e) = schedules.compare(&f, &steps, strict::Seed::None) {
                failures.push(format!("{mode} {start}: {e}"));
            }
        }
    }
    let f = fixture(include_str!(
        "../../../../../semantics/corpus/mutations/send-in-branch.contract"
    ));
    if let Err(e) = schedules.compare(
        &f,
        &[
            Press("save"),
            Press("pin"),
            Press("save"),
            Input::Drain(false, Answer::Mistyped),
        ],
        strict::Seed::None,
    ) {
        failures.push(format!("corpus: {e}"));
    }
    assert!(
        failures.is_empty(),
        "{} cases: {failures:?}",
        failures.len()
    );
    schedules.expect(25);
}

#[test]
fn seeded_late_call_and_missing_cancellation_change_the_host_receipt() {
    let mut schedules = Schedules::default();
    let f = fixture(SOURCE);
    let steps = [Input::Press("ask"), Input::Press("ask")];
    schedules.compare(&f, &steps, strict::Seed::None).unwrap();
    for seed in [strict::Seed::LateRelease, strict::Seed::DropCancellation] {
        let error = schedules.compare(&f, &steps, seed).unwrap_err();
        assert!(error.starts_with("differs"), "{error}");
    }
    schedules.expect(1);
}

// A send argument is checked after executing the whole action and before writes land.
#[test]
fn a_late_body_trap_and_a_nonfinite_send_keep_their_distinct_causes() {
    let source = SOURCE
        .replace(
            "  action clear",
            r#"  action refuse
    previous = 55
    send answer = lookup(1 / divisor, count)
  action trap
    previous = 55
    send answer = lookup(1 / divisor, count)
    count = range(divisor + 0.5).length
  action clear"#,
        )
        .replace(
            "      text `",
            r#"      button "Refuse" press=refuse testId="refuse"
      button "Trap" press=trap testId="trap"
      text `"#,
        );
    let plan = contract::compile(&source).unwrap();
    let mut core = hosts(&plan, false).unwrap().0;
    core.engine.open("/").unwrap();
    core.receive().unwrap();
    for (name, key) in [
        ("refuse", "action.source-argument"),
        ("trap", "action.trap"),
    ] {
        let before = core.engine.turns(0).len() as u64;
        let Ok(Answered::Node(Some(node))) = core.engine.sync(Question::Find {
            test_id: name.into(),
        }) else {
            panic!("{name}")
        };
        assert_eq!(
            core.send(Event::Press { node }),
            (Verdict::Queued, Verdict::CommitRefused)
        );
        let cause = core
            .engine
            .action_refusal(before)
            .expect("a recorded refusal");
        assert_eq!(core.engine.refusal(before), Some(key));
        assert_eq!(plan.str(plan.action(cause.action.unwrap()).name), name);
        let message = cause.message(&plan);
        assert!(message.contains(&format!("Action `{name}` refused")));
        if name == "refuse" {
            assert!(message.contains("source argument 1"));
        }
        if name == "trap" {
            let body = plan.code(plan.action(cause.action.unwrap()).body);
            let pc = exact_runner::vm::instructions(body)
                .map(Result::unwrap)
                .find(|ins| {
                    ins.op == exact_plan::Opcode::Call
                        && ins.args[0] == exact_plan::Stdlib::Range as u64
                })
                .unwrap()
                .pc;
            assert!(message.contains(&format!("at byte {pc}")));
            assert_eq!(
                cause.error,
                exact_core_plan::ActionError::Trap(exact_core_eval::Trap::RangeCount {
                    pc,
                    non_finite: false
                })
            );
        }
        assert!(core.engine.take_calls().is_empty());
        assert!(core.engine.turns(before)[0].writes.is_empty());
        assert!(core.receive().unwrap().is_none());
    }
}

#[test]
fn only_a_committed_success_dispatches_its_continuation() {
    let mut schedules = Schedules::default();
    use Input::{Press, Reply};
    let mut failures = Vec::new();
    for mode in ["", " queue"] {
        for body in [
            "previous = shown",
            "previous = 1 / divisor",
            "answer = none",
            "count = count + 1",
        ] {
            let source = SOURCE
                .replace(
                    "as shape number",
                    &format!("as shape number{mode} then finish"),
                )
                .replace(
                    "  action ask",
                    &format!("  action finish\n    {body}\n  action ask"),
                );
            let f = fixture(&source);
            let steps = [
                Press("ask"),
                Press("ask"),
                Reply(0, Answer::Value(5)),
                Input::Clock(0.),
                Input::Drain(false, Answer::Value(4)),
                Press("ask"),
                Input::Drain(false, Answer::Mistyped),
                Press("bad"),
                Press("clear"),
            ];
            if let Err(why) = schedules.compare(&f, &steps, strict::Seed::None) {
                failures.push(format!("{mode} {body}: {why}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    schedules.expect(8);
}

/// The carrier resolves these calls after the presses have committed. An invalid
/// key refuses the answer's turn; the next input still starts from the sent state.
#[test]
fn an_invalid_row_key_refuses_the_later_answer() {
    let mut schedules = Schedules::default();
    use Input::{Press, Reply};
    for source in [
        include_str!("../../../../../semantics/corpus/edge/key-infinity.contract"),
        include_str!("../../../../../semantics/corpus/edge/key-nan.contract"),
    ] {
        let f = fixture(source);
        schedules
            .compare(
                &f,
                &[
                    Press("load"),
                    Reply(0, Answer::Items(&[])),
                    Press("load"),
                    Reply(1, Answer::Items(&["first"])),
                    Press("fix"),
                    Press("load"),
                    Reply(2, Answer::Items(&["first"])),
                ],
                strict::Seed::None,
            )
            .unwrap();
    }
    let f = fixture(include_str!(
        "../../../../../semantics/corpus/shell/refused-answer.contract"
    ));
    schedules
        .compare(
            &f,
            &[Press("ask"), Reply(0, Answer::Value(3)), Press("bump")],
            strict::Seed::None,
        )
        .unwrap();
    schedules.expect(3);
}

#[test]
fn repeated_sends_and_assignments_share_one_committed_snapshot() {
    let mut schedules = Schedules::default();
    use Input::{Drain, Press};
    let mut gaps = vec![];
    for mode in ["", " queue", " parallel"] {
        let send = "send answer = lookup(was, prior)";
        for body in [
            format!("{send}\n    send answer = lookup(was + 1, prior)"),
            format!("answer = some(12)\n    {send}"),
            format!("{send}\n    answer = some(12)"),
            format!("{send}\n    answer = some(12)\n    send answer = lookup(was + 1, prior)"),
        ] {
            let source = SOURCE
                .replace("as shape number", &format!("as shape number{mode}"))
                .replace(send, &body);
            if mode.is_empty() && body.matches("send answer").count() == 2 {
                let err = contract::compile(&source)
                    .err()
                    .expect("two newest sends are refused");
                assert!(err.to_string().contains("analyze-send-twice"));
                continue;
            }
            let f = fixture(&source);
            if let Err(error) = schedules.compare(
                &f,
                &[
                    Press("ask"),
                    Press("ask"),
                    Drain(true, Answer::Value(3)),
                    Press("bad"),
                    Press("clear"),
                ],
                strict::Seed::None,
            ) {
                gaps.push(format!("{mode} {body}: {error}"));
            }
        }
    }
    assert!(gaps.is_empty(), "{gaps:#?}");
    schedules.expect(10);
}

#[test]
fn a_full_queue_or_parallel_set_can_retry_the_refused_press() {
    let mut schedules = Schedules::default();
    for (mode, accepted) in [(" queue", 65), (" parallel", 64)] {
        let f = fixture(&SOURCE.replace("as shape number", &format!("as shape number{mode}")));
        let mut steps = vec![Input::Press("ask"); accepted + 1];
        steps.extend([
            Input::Reply(0, Answer::Value(7)),
            Input::Press("ask"),
            Input::Press("clear"),
        ]);
        steps.extend((1..=accepted).map(|ticket| Input::Reply(ticket, Answer::Value(8))));
        schedules.compare(&f, &steps, strict::Seed::None).unwrap();
    }
    schedules.expect(2);
}

#[test]
fn the_answer_continuation_reads_the_delivery_clock() {
    let mut schedules = Schedules::default();
    let f = fixture(
        &SOURCE
            .replace("as shape number", "as shape number then finish")
            .replace(
                "  action ask",
                "  action finish\n    previous = performanceNow()\n  action ask",
            ),
    );
    schedules
        .compare(
            &f,
            &[
                Input::LendClock(4.),
                Input::Press("ask"),
                Input::LendClock(17.),
                Input::Reply(0, Answer::Value(3)),
            ],
            strict::Seed::None,
        )
        .unwrap();
    schedules.expect(1);
}

#[path = "../../support/action_queue.rs"]
mod queue_fixture;

#[test]
fn queued_and_parallel_answers_settle_against_their_readers() {
    let mut schedules = Schedules::default();
    use Input::*;
    let mut gaps = Vec::new();
    for mode in ["queue", "parallel"] {
        for follow in [
            "",
            "previous = shown",
            "previous = 1 / divisor",
            "send other = fetch(\"ok\")",
        ] {
            let f = fixture(&queue_fixture::source(mode, follow));
            let steps = [
                Reply(0, Answer::Value(3)),
                Press("invalid"),
                Press("refresh"),
                LendClock(4.),
                HoldNext,
                Press("sender"),
                Press("ask"),
                Press("assign"),
                LendClock(31.),
                Reply(if mode == "queue" { 2 } else { 3 }, Answer::Fraction),
                Acknowledge,
                Reply(if mode == "queue" { 3 } else { 2 }, Answer::Value(5)),
                Press("ask"),
                Drain(false, Answer::Value(7)),
                Clock(0.),
            ];
            if let Err(e) = schedules.compare(&f, &steps, strict::Seed::None) {
                gaps.push(format!("{mode} {follow}: {e}"));
            }
        }
    }
    assert!(gaps.is_empty(), "{}", gaps.join("\n"));
    schedules.expect(8);
}

#[test]
fn a_live_input_runs_the_head_left_due_by_its_refused_continuation() {
    let f = fixture(
        &SOURCE
            .replace("as shape number", "as shape number queue then finish")
            .replace(
                "  action ask",
                "  action finish\n    previous = 1 / divisor\n  action ask",
            ),
    );
    fn run<E: Engine + Calls + Deadlines>(mut h: Host<E>) -> (Vec<u8>, Vec<u8>, Option<Deadline>) {
        h.engine.open("/").unwrap();
        assert_eq!(h.engine.live_clock(Box::new(|| 3.)), Verdict::Accepted);
        let node = |h: &mut Host<E>, name: &str| {
            let Ok(Answered::Node(Some(node))) = h.engine.sync(Question::Find {
                test_id: name.into(),
            }) else {
                panic!("{name}")
            };
            node
        };
        let ask = node(&mut h, "ask");
        let clear = node(&mut h, "clear");
        for _ in 0..2 {
            assert_eq!(
                h.send(Event::Press { node: ask }),
                (Verdict::Queued, Verdict::Accepted)
            );
        }
        let [first] = h.engine.take_calls().try_into().ok().expect("first call");
        assert_eq!(h.engine.live_clock(Box::new(|| 23.)), Verdict::Accepted);
        assert_eq!(
            h.engine.deliver(
                &first.capability,
                Reply::Called(Ok(exact_plan::Value::Number(7.).to_bytes()))
            ),
            Verdict::CommitRefused
        );
        assert!(h.engine.take_calls().is_empty());
        assert_eq!(
            h.send(Event::Press { node: clear }),
            (Verdict::Queued, Verdict::Accepted)
        );
        let [next] = h
            .engine
            .take_calls()
            .try_into()
            .ok()
            .expect("waiting call before the input");
        (first.args, next.args, h.engine.deadline())
    }
    let interim = Calling::<exact_engine_calls::CapturedAppSources<true, false>>::new(
        &f.plan.encode(),
        7,
        Box::new(Measurer),
        VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    let expected = run(Host::new(interim, &f.plan));
    assert_eq!(run(hosts(&f.plan, false).unwrap().0), expected);
    println!("ACTION 1 of 1 schedules agreed");
}

#[test]
fn an_action_records_the_reader_that_raised_the_trap() {
    let base = "component App\n  state n = 0\n  action edit\n    n = 0.5\n  view\n    column\n      button \"Edit\" press=edit testId=\"edit\"\n";
    for (declaration, view, place) in [
        (
            "  derive size = range(n).length\n",
            "      text size.toString()\n",
            "derive `size`",
        ),
        (
            "",
            "      text \"title\" aria-label=range(n).length.toString()\n",
            "binding",
        ),
        (
            "  resource feed = read(range(n).length) as shape number\n",
            "      text feed.toString()\n",
            "resource `feed`",
        ),
        (
            "",
            "      for v in range(n) key=v\n        text v.toString()\n",
            "region",
        ),
    ] {
        let plan = queue_fixture::compile(
            &(base.replace("  action edit", &format!("{declaration}  action edit")) + view),
        );
        let mut h = hosts(&plan, false).unwrap().0;
        h.engine.open("/").unwrap();
        let Ok(Answered::Node(Some(node))) = h.engine.sync(Question::Find {
            test_id: "edit".into(),
        }) else {
            panic!("edit")
        };
        let turn = h.engine.turns(0).len() as u64;
        assert_eq!(
            h.send(Event::Press { node }),
            (Verdict::Queued, Verdict::CommitRefused)
        );
        let message = h.engine.action_refusal(turn).unwrap().message(&plan);
        assert!(
            message.contains(place)
                && message.contains("at byte")
                && !message.starts_with("Action"),
            "{place}: {message}"
        );
    }
}
