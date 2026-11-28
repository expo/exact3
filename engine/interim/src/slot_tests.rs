use super::*;
use std::{fmt::Write as _, time::Instant};

fn opened() -> Interim {
    let plan = contract::compile(
        "component App\n  state n = 0\n  action add\n    n = n + 1\n  view\n    button testId=\"add\" press=add\n      text \"Add\"\n",
    )
    .unwrap();
    let mut engine = Interim::from_plan(
        &plan.encode(),
        1,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    engine.map = Some(build::development_map(|_, _| None));
    engine.open("/").unwrap();
    engine
}

struct Fixed;
impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: size,
            height: size,
            baseline: size,
        }
    }
}

fn press(engine: &mut impl LifecycleCore) -> Turn {
    press_button(engine, "add", Verdict::Accepted)
}

fn press_button(engine: &mut impl LifecycleCore, test_id: &str, verdict: Verdict) -> Turn {
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: test_id.into(),
    }) else {
        panic!("the fixture has a {test_id} button");
    };
    let from = engine.core().next_turn_index();
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), verdict);
    engine.turns(from).pop().unwrap()
}

#[test]
fn an_ignored_commit_loses_the_accepted_slot_write() {
    let run = |uncached, ignore_commit| {
        let mut engine = opened();
        engine.slot_work.uncached = uncached;
        engine.slot_work.ignore_commit = ignore_commit;
        let turn = press(&mut engine);
        assert_eq!(
            engine.runner.as_ref().unwrap().slot("n"),
            Some(&Value::Number(1.))
        );
        turn
    };
    let expect = run(true, false);
    assert_eq!(expect.writes[0].value, "1");
    assert_eq!(run(false, false), expect);
    let refused = run(false, true);
    assert_eq!(refused.verdict, expect.verdict);
    assert!(refused.writes.is_empty());
    assert_ne!(refused, expect);
    println!("ignored commit refused: accepted press omitted the write of n = 1");
}

#[test]
fn reset_forgets_the_slots_even_when_the_new_runner_repeats_the_sequence() {
    let run = |ignore_reset| {
        let mut engine = opened();
        let initial = engine.turns(0)[0].writes.clone();
        assert_eq!(initial[0].value, "0");
        let sequence = engine.runner.take().unwrap().seq();
        engine.slot_work.ignore_reset = ignore_reset;
        engine.open("/").unwrap();
        assert_eq!(engine.runner.as_ref().unwrap().seq(), sequence);
        let reset = engine.turns(1).pop().unwrap();
        assert_eq!(reset.verdict, Verdict::Accepted);
        (reset.writes, initial)
    };
    let (actual, expected) = run(false);
    assert_eq!(actual, expected);
    let (refused, expected) = run(true);
    assert!(refused.is_empty());
    assert_ne!(refused, expected);
    println!("reset seed refused: the second open omitted the initial write of n = 0");
}

#[test]
fn a_commit_between_turns_refreshes_the_before_values() {
    let run = |uncached| {
        let mut engine = opened();
        engine.slot_work.uncached = uncached;
        engine.runner.as_mut().unwrap().act("add", vec![]).unwrap();
        let turn = press(&mut engine);
        let old = engine.detail(turn.index).unwrap().old.clone();
        assert_eq!(turn.writes[0].value, "2");
        assert_eq!(old, [Some("1".into())]);
        (turn, old)
    };
    assert_eq!(run(false), run(true));
}

#[test]
fn an_aborted_array_write_leaves_the_previous_value_for_the_next_record() {
    let plan = contract::compile(
        r#"component App
  state items = [1, 2]
  state divisor = 1
  derive shown = 10 / divisor
  action abort
    items = [8, 9]
    divisor = 0
  action add
    items = items.concat([3])
  view
    column
      button testId="abort" press=abort
        text `${shown}`
      button testId="add" press=add
        text `${items.length}`
"#,
    )
    .unwrap();
    let mut engine = Interim::from_plan(
        &plan.encode(),
        1,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::ALL,
    )
    .unwrap();
    engine.map = Some(build::development_map(|_, _| None));
    engine.open("/").unwrap();
    engine.take_slot_work();
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: "abort".into(),
    }) else {
        panic!("the fixture has an abort button");
    };
    let initial = engine
        .runner
        .as_ref()
        .unwrap()
        .slot("items")
        .unwrap()
        .clone();
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::CommitRefused);
    assert!(engine.turns(1)[0].writes.is_empty());
    assert_eq!(engine.take_slot_work(), [0; 2]);
    let current = engine.runner.as_ref().unwrap().slot("items").unwrap();
    assert!(exact_runner::compare::same(&initial, current));
    let turn = press(&mut engine);
    assert_eq!(turn.writes[0].value, "[1,2,3]");
    assert_eq!(
        engine.detail(turn.index).unwrap().old,
        [Some("[1,2]".into())]
    );
    assert_eq!(engine.take_slot_work(), [2, 12]);
}

struct Restoring;

impl DataSource for Restoring {
    fn query(&mut self, name: &str, args: &[Value]) -> Result<Value, DataError> {
        match (name, args) {
            ("echo", [value]) => Ok(value.clone()),
            _ => Declared.query(name, args),
        }
    }
}

impl TicketHistory for Restoring {
    fn finished_ticket(&mut self, _: Ticket, _: Verdict) {}
    fn ticket_verdict(&self, _: Ticket) -> Option<Verdict> {
        None
    }
    #[cfg(exact_app_calls)]
    fn keep_finished_tickets(&self) -> bool {
        false
    }
    #[cfg(exact_app_calls)]
    fn visit_ticket(&self) {}
}

impl Answering for Restoring {
    const CALLS: bool = true;
    type Clock = Clockless;

    fn fresh() -> Self {
        Self
    }
    fn issued(&mut self, _: &RequestOut, _: &Capability) -> bool {
        false
    }
    fn released(&mut self) -> Vec<Call<Capability>> {
        vec![]
    }
    fn land(&mut self, _: &Plan, _: Ticket, reply: Reply) -> Result<Outcome, String> {
        http(reply)
    }
    fn wrote(runner: &mut Runner<Self>, writes: &mut Vec<Write>) {
        assert!(
            writes.is_empty(),
            "the hook receives an empty resource-write vector"
        );
        if let Some(answer) = runner.resource("answer") {
            writes.push(Write {
                slot: "answer".into(),
                value: json(answer),
                source: None,
            });
        }
        if runner.slot("n") == Some(&Value::Number(0.)) {
            let seq = runner.seq();
            assert!(
                runner
                    .adopt_store(vec![("exact.state.n".into(), b"1".to_vec())])
                    .unwrap()
                    .any
            );
            assert_eq!(runner.seq(), seq);
        }
    }
}

#[test]
fn a_reset_after_a_write_hook_records_the_new_runners_initial_slots() {
    let plan = contract::compile(
        "component App\n  state n = 0 persist\n  action zero\n    n = 0\n  view\n    button testId=\"add\" press=zero\n      text \"Zero\"\n",
    )
    .unwrap()
    .encode();
    let mut engine =
        Calling::<Restoring>::new(&plan, 1, Box::new(Fixed), DEFAULT_VIEWPORT, Links::ALL).unwrap();
    engine.open("/").unwrap();
    let initial = engine.turns(0)[0].writes.clone();
    assert_eq!(initial[0].value, "0");
    engine.runner.take().unwrap();
    engine.open("/").unwrap();
    let reset = engine.turns(1).pop().unwrap();
    assert_eq!(reset.writes, initial);
}

fn write_hook_order(seed: bool) {
    let engine = contract::compile(
        r#"shape Answer
  number: number
source read() as shape Answer
  url "https://fixture.example/answer"
component App
  state first = 1
  state second = 2
  resource answer = read() as shape Answer else empty()
  view
    text `${first} ${second} ${answer.number}`
"#,
    )
    .unwrap()
    .encode();
    let mut engine =
        Calling::<Restoring>::new(&engine, 1, Box::new(Fixed), DEFAULT_VIEWPORT, Links::ALL)
            .unwrap();
    engine.open("/").unwrap();
    let mut writes = engine.turns(0).pop().unwrap().writes;
    if seed {
        writes.rotate_right(1);
    }
    assert_eq!(
        writes.iter().map(|w| w.slot.as_str()).collect::<Vec<_>>(),
        ["first", "second", "answer"],
        "the hook's resource write follows the slot writes"
    );
}

#[test]
fn the_write_hook_appends_resource_writes_after_slot_writes() {
    write_hook_order(false);
}

#[test]
#[should_panic(expected = "the hook's resource write follows the slot writes")]
fn a_resource_write_before_slot_writes_fails_the_hook_check() {
    write_hook_order(true);
}

#[test]
fn present_options_differ_as_their_contents_do() {
    let some = |n: f64| Value::Option(Some(std::rc::Rc::new(Value::Number(n))));
    assert!(slots::certainly_different(&some(1.), &some(2.)));
    assert!(!slots::certainly_different(&some(0.), &some(-0.)));
    let none = Value::Option(None);
    for content in [
        Value::Number(-0.0),
        Value::Bool(false),
        Value::str("null"),
        Value::list(vec![Value::Unit]),
        Value::record(vec![Value::Unit]),
    ] {
        let present = Value::some(content);
        assert_ne!(json(&present), json(&none));
        assert!(slots::certainly_different(&present, &none));
        assert!(slots::certainly_different(&none, &present));
    }
    for content in [
        Value::Number(f64::NAN),
        Value::Number(f64::INFINITY),
        Value::Unit,
        none.clone(),
    ] {
        let present = Value::some(content);
        assert_eq!(json(&present), json(&none));
        assert!(!slots::certainly_different(&present, &none));
        assert!(!slots::certainly_different(&none, &present));
    }
}

#[test]
fn a_store_adopted_by_the_write_hook_is_the_next_turns_old_value() {
    for slots in [4, 64] {
        let mut source = String::from("component App\n  state n = 0 persist\n");
        for slot in 1..slots {
            writeln!(source, "  state padding{slot} = 0").unwrap();
        }
        source.push_str(
            "  action zero\n    n = 0\n  view\n    button testId=\"add\" press=zero\n      text \"Zero\"\n",
        );
        let plan = contract::compile(&source).unwrap().encode();
        let run = |keep_after_write_hook| {
            let mut engine =
                Calling::<Restoring>::new(&plan, 1, Box::new(Fixed), DEFAULT_VIEWPORT, Links::ALL)
                    .unwrap();
            engine.slot_work.keep_after_write_hook = keep_after_write_hook;
            engine.map = Some(build::development_map(|_, _| None));
            engine.open("/").unwrap();
            assert_eq!(engine.turns(0)[0].writes[0].value, "0");
            assert_eq!(
                engine.runner.as_ref().unwrap().slot("n"),
                Some(&Value::Number(1.))
            );
            engine.take_slot_work();
            let start = Instant::now();
            let turn = press(&mut engine);
            let old = engine.detail(turn.index).unwrap().old.clone();
            let work = engine.take_slot_work();
            if !keep_after_write_hook {
                assert_eq!(work, [2; 2]);
                println!(
                    "{slots} slots | press after a write hook | {work:?} | {} µs",
                    start.elapsed().as_micros()
                );
            }
            (turn, old)
        };

        let (turn, old) = run(false);
        assert_eq!(turn.writes.len(), 1, "the press restores n to zero");
        assert_eq!(turn.writes[0].slot, "n");
        assert_eq!(turn.writes[0].value, "0");
        assert_eq!(old, [Some("1".into())]);
        let (seeded, old) = run(true);
        assert!(seeded.writes.is_empty() && old.is_empty());
    }
    println!("kept write-hook snapshot refused: the press omitted n = 0 with old n = 1");
}

fn check_slot_work_limit(counts: [usize; 2]) {
    let mut engine = opened();
    engine.slot_work.counts.set(counts);
    let turn = press(&mut engine);
    assert_eq!(turn.writes[0].value, "1");
    assert_eq!(engine.detail(turn.index).unwrap().old, [Some("0".into())]);
    assert_eq!(engine.take_slot_work(), counts.map(|n| n.saturating_add(2)));
}

#[test]
fn slot_byte_work_at_its_limit_cannot_interrupt_a_turn() {
    check_slot_work_limit([0, usize::MAX]);
}

#[test]
fn slot_encoding_work_at_its_limit_cannot_interrupt_a_turn() {
    check_slot_work_limit([usize::MAX, 0]);
}

#[cfg(debug_assertions)]
#[test]
fn scroll_slot_work_at_its_limit_cannot_interrupt_a_turn() {
    let mut engine = opened();
    engine.at.scroll_work.set([0, 0, 0, usize::MAX, 0]);
    let turn = press(&mut engine);
    assert_eq!(turn.writes[0].value, "1");
    assert_eq!(engine.take_scroll_work()[3], usize::MAX);
}

fn array_source(rows: usize) -> String {
    format!(
        r#"component App
  state items = range({rows})
  action add
    items = items.concat([1])
  action replace
    items = [8, 9]
  action twice
    items = [3, 4]
    items = [6, 7]
  view
    column
      button testId="add" press=add
        text `${{items.length}}`
      button testId="replace" press=replace
        text "Replace"
      button testId="twice" press=twice
        text "Write twice"
      list virtualized=true height=160 width="100%" estimated-item-height=40 testId="list"
        for i in range(100) key=i
          text `Row ${{i}}` height=40
"#,
    )
}

fn array_engine(rows: usize, mapped: bool) -> Interim {
    mapped_engine(&array_source(rows), mapped)
}

fn mapped_engine(source: &str, mapped: bool) -> Interim {
    journal_engine(source, mapped, false)
}

fn journal_engine(source: &str, mapped: bool, eager: bool) -> Interim {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("app.contract");
    let (plan, map) = contract::compile_path_source_mapped(&path, source).unwrap();
    let bytes = plan.encode();
    let mut engine =
        Interim::from_plan(&bytes, 1, Box::new(Fixed), DEFAULT_VIEWPORT, Links::ALL).unwrap();
    engine.slot_work.eager_records = eager;
    if mapped {
        engine
            .development_sites(&map.development_table(&bytes, directory.path()).unwrap())
            .unwrap();
    }
    engine.open("/").unwrap();
    engine
}

fn fill_array_window(engine: &mut Interim, offset: f64) {
    let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
        test_id: "list".into(),
    }) else {
        panic!("the fixture has a list");
    };
    let sequence = engine.runner.as_ref().unwrap().seq();
    let from = engine.next_turn_index();
    assert_eq!(
        engine.post(Event::Scroll {
            node,
            motion: ScrollMotion::Offset(offset),
            position: None,
        }),
        Verdict::Queued
    );
    assert_eq!(engine.run(), Verdict::Accepted);
    assert!(engine.runner.as_ref().unwrap().seq() > sequence);
    assert!(engine.turns(from).last().unwrap().writes.is_empty());
    let revision = engine
        .take_revision()
        .unwrap()
        .expect("the new window publishes");
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            1,
            revision.header.revision,
            revision.header.generation
        )),
        Verdict::Accepted
    );
    assert_eq!(engine.take_slot_work(), [0; 2]);
}

fn array_json(engine: &Interim) -> String {
    json(engine.runner.as_ref().unwrap().slot("items").unwrap())
}

#[test]
fn the_second_write_uses_the_value_adopted_between_turns() {
    let mut engine = array_engine(100, true);
    let first = press(&mut engine);
    assert_eq!(first.writes.len(), 1);
    engine
        .runner
        .as_mut()
        .unwrap()
        .act("replace", vec![])
        .unwrap();
    let second = press(&mut engine);
    assert_eq!(second.writes[0].value, "[8,9,1]");
    assert_eq!(
        engine.detail(second.index).unwrap().old,
        [Some("[8,9]".into())]
    );
}

fn edit_source(rows: usize) -> String {
    format!(
        r#"shape Row
  id: number
  title: string

component App
  state items = range({rows}).map(i => Row(id=i, title=`Title ${{i}}`))
  action add
    items = items.concat([Row(id={rows}, title="Added")])
  action remove
    items = items.slice(0, -1)
  action rename
    items = items.map((row, i) => i == {last} ? Row(id=row.id, title="Renamed") : row)
  view
    column
      button testId="add" press=add
        text `${{items.length}}`
      button testId="remove" press=remove
        text "Remove"
      button testId="rename" press=rename
        text "Rename"
      list virtualized=true height=160 width="100%" estimated-item-height=40 testId="list"
        for i in range(100) key=i
          text `Row ${{i}}` height=40
"#,
        last = rows - 1,
    )
}

#[test]
fn array_edits_encode_only_the_values_the_turn_needs() {
    let mut failures = Vec::new();
    for rows in [100, 10_000] {
        for mapped in [false, true] {
            let mut engine = mapped_engine(&edit_source(rows), mapped);
            engine.take_slot_work();
            fill_array_window(&mut engine, 201.);
            for action in ["add", "remove", "rename"] {
                let earlier = array_json(&engine);
                let start = Instant::now();
                let turn = press_button(&mut engine, action, Verdict::Accepted);
                let elapsed = start.elapsed().as_micros();
                let [write] = turn.writes.as_slice() else {
                    panic!("expected one {action} write, got {}", turn.writes.len());
                };
                assert_eq!(write.slot, "items");
                assert_eq!(write.value, array_json(&engine));
                if mapped {
                    assert_eq!(
                        engine.detail(turn.index).unwrap().old,
                        [Some(earlier.clone())]
                    );
                }
                let [encodings, bytes] = engine.take_slot_work();
                let old_encodings = usize::from(mapped);
                let expected = [
                    1 + old_encodings,
                    write.value.len() + old_encodings * earlier.len(),
                ];
                println!("{rows} rows | map {mapped} | {action} | {encodings} encodings, {bytes} B | {elapsed} µs");
                if [encodings, bytes] != expected {
                    failures.push((rows, mapped, action, [encodings, bytes], expected));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn replacing_positive_zero_with_negative_zero_in_a_list_records_no_write() {
    let source = r#"component App
  state items = [0.0]
  action change
    items = [-0.0]
  view
    button testId="change" press=change
      text "Change"
"#;
    for mapped in [false, true] {
        let mut engine = mapped_engine(source, mapped);
        let prior = engine
            .runner
            .as_ref()
            .unwrap()
            .slot("items")
            .unwrap()
            .clone();
        engine.take_slot_work();
        let turn = press_button(&mut engine, "change", Verdict::Accepted);
        let current = engine.runner.as_ref().unwrap().slot("items").unwrap();
        let Value::List(items) = current else {
            panic!("state is a list")
        };
        assert!(exact_runner::compare::same(&items[0], &Value::Number(-0.0)));
        assert!(!exact_runner::compare::same(&prior, current));
        assert_eq!(array_json(&engine), "[0]");
        assert!(turn.writes.is_empty());
        if mapped {
            assert!(engine.detail(turn.index).unwrap().old.is_empty());
        }
        assert_eq!(engine.take_slot_work(), [2, 6]);
    }
}

#[test]
fn the_journal_uses_the_final_encoding_and_records_equal_arrays_once() {
    let mut engine = array_engine(100, true);
    let replace = |engine: &mut Interim| press_button(engine, "replace", Verdict::Accepted);
    let initial = engine.turns(0).pop().unwrap();
    assert_eq!(engine.detail(initial.index).unwrap().old, [None]);
    engine.take_slot_work();
    let initial_bytes = array_json(&engine).len();
    let first = replace(&mut engine);
    assert_eq!(first.writes[0].value, "[8,9]");
    assert_eq!(
        engine.detail(first.index).unwrap().old[0]
            .as_ref()
            .unwrap()
            .len(),
        initial_bytes
    );
    assert_eq!(
        engine.take_slot_work(),
        [2, initial_bytes + first.writes[0].value.len()]
    );
    let prior = engine
        .runner
        .as_ref()
        .unwrap()
        .slot("items")
        .unwrap()
        .clone();
    assert!(replace(&mut engine).writes.is_empty());
    assert!(!exact_runner::compare::same(
        &prior,
        engine.runner.as_ref().unwrap().slot("items").unwrap()
    ));
    engine.take_slot_work();
    let turn = press_button(&mut engine, "twice", Verdict::Accepted);
    assert_eq!(turn.writes.len(), 1);
    assert_eq!(turn.writes[0].value, "[6,7]");
    assert_eq!(
        engine.detail(turn.index).unwrap().old,
        [Some("[8,9]".into())]
    );
    if cfg!(debug_assertions) {
        let text = array_source(100);
        let source = turn.writes[0]
            .source
            .expect("the final assignment has a source");
        assert!(text[source.start as usize..source.end as usize].contains("[6, 7]"));
    } else {
        assert_eq!(turn.writes[0].source, None);
    }
    assert_eq!(engine.take_slot_work(), [2, 10]);
}

struct Pairs(u64);

impl Pairs {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn leaf(&mut self) -> (Value, Value) {
        let bits = self.next();
        match bits % 6 {
            0 => (Value::Bool(bits & 8 == 0), Value::Bool(bits & 16 == 0)),
            1 => {
                let text = |n: u64| {
                    Value::str(&format!(
                        "é\n\r\t\0\"\\{}{}",
                        char::from(n as u8 & 31),
                        n & 3
                    ))
                };
                (text(bits), text(self.next()))
            }
            2 => (
                Value::Number(f64::from_bits(bits)),
                Value::Number(f64::from_bits(bits ^ 1)),
            ),
            3 => (Value::Unit, Value::Option(None)),
            4 => (Value::Number(f64::NAN), Value::Option(None)),
            _ => (Value::Number(0.0), Value::Number(-0.0)),
        }
    }

    fn pair(&mut self, depth: usize) -> (Value, Value) {
        let kind = self.next() % 7;
        if depth == 0 || kind == 0 {
            return self.leaf();
        }
        let (a, b) = self.pair(depth - 1);
        if kind == 1 {
            return (Value::some(a), Value::some(b));
        }
        let shared = self.pair(depth - 1).0;
        let left = vec![shared.clone(), a];
        let mut right = vec![shared, b];
        if kind == 2 || kind == 6 {
            right.push(Value::Unit);
        }
        if kind == 3 {
            (Value::record(right), Value::list(left))
        } else if kind == 4 || kind == 6 {
            (Value::record(left), Value::record(right))
        } else {
            (Value::list(left), Value::list(right))
        }
    }
}

fn json_difference_check(
    differing: impl Fn(&Value, &Value) -> bool,
) -> (usize, usize, usize, Option<String>) {
    let mut pairs = Pairs(0x67b3_58a2_709e_1dc4);
    let numbers = [
        0.0,
        -0.0,
        1.0,
        f64::from_bits(1.0f64.to_bits() + 1),
        f64::MAX,
        f64::MIN,
        f64::from_bits(f64::MAX.to_bits() - 1),
        f64::from_bits(1),
        f64::from_bits(2),
        f64::MIN_POSITIVE,
        -f64::MIN_POSITIVE,
        1e15 - 1.0,
        1e15,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    let edges = numbers.into_iter().flat_map(|a| {
        numbers
            .into_iter()
            .map(move |b| (Value::Number(a), Value::Number(b)))
    });
    let generated = (0..24_000).map(|i| pairs.pair(i % 4));
    let (mut checked, mut distinct, mut collisions, mut first) = (0, 0, 0, None);
    for (a, b) in edges.chain(generated) {
        checked += 1;
        if differing(&a, &b) {
            distinct += 1;
            let left = json(&a);
            if left == json(&b) {
                collisions += 1;
                first.get_or_insert_with(|| format!("{a:?} and {b:?} both encode as {left}"));
            }
        }
    }
    (checked, distinct, collisions, first)
}

#[test]
fn a_proven_json_difference_has_different_encodings() {
    let (checked, distinct, collisions, first) = json_difference_check(slots::certainly_different);
    println!("{checked} generated pairs, {distinct} proven differences");
    assert!(checked >= 20_000 && distinct >= 5_000);
    assert_eq!(collisions, 0, "{first:?}");
}

#[test]
fn accepting_a_signed_zero_bit_difference_fails_the_json_check() {
    let (_, _, collisions, first) = json_difference_check(|a, b| {
        matches!((a, b), (Value::Number(a), Value::Number(b))
            if *a == 0.0 && *b == 0.0 && a.to_bits() != b.to_bits())
            || slots::certainly_different(a, b)
    });
    assert!(collisions >= 2);
    let reason = first.unwrap();
    assert!(
        reason.contains("-0.0") && reason.ends_with("both encode as 0"),
        "{reason}"
    );
    println!("signed-zero seed refused: {reason}");
}

fn host_reader_work(
    rows: usize,
    mapped: bool,
    latest: impl Fn(&Calling<Declared>) -> Option<u64>,
) -> [usize; 2] {
    let mut engine = Calling(mapped_engine(
        &RECORD_FIXTURE.replace("ROWS", &rows.to_string()),
        mapped,
    ));
    let mut find = |test_id: &str| {
        let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
            test_id: test_id.into(),
        }) else {
            panic!("expected {test_id}");
        };
        Event::Press { node }
    };
    let append = find("append");
    let small = find("add");
    let step = |engine: &mut Calling<Declared>, event| {
        assert_eq!(engine.post(event), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
    };
    engine.take_slot_work();
    step(&mut engine, append);
    engine.forget_turns(1);
    let start = Instant::now();
    for from in 2..102 {
        assert_eq!(latest(&engine), Some(from - 1));
        step(&mut engine, small.clone());
        assert_eq!(latest(&engine), Some(from));
        let mut heads = engine.call_turn_heads(from);
        let head = heads.next().expect("the press recorded a turn");
        assert_eq!((head.index, head.verdict), (from, Verdict::Accepted));
        assert!(matches!(head.cause, Cause::Event(input) if input == &small));
        assert!(heads.next().is_none());
    }
    let work = engine.take_slot_work();
    println!(
        "{rows} rows | 100 reader steps | {work:?} | {:?}",
        start.elapsed()
    );
    work
}

#[test]
fn turn_heads_do_not_encode_recorded_writes() {
    for rows in [100, 10_000] {
        for mapped in [false, true] {
            assert_eq!(
                host_reader_work(rows, mapped, Calling::latest_turn_index),
                [0; 2],
                "turn-head readers encoded recorded writes"
            );
        }
    }
}

#[test]
#[should_panic(expected = "turn-head readers encoded recorded writes")]
fn owned_turn_exports_fail_the_turn_head_cost_law() {
    assert_eq!(
        host_reader_work(10_000, false, |engine| engine
            .latest_turn()
            .map(|turn| turn.index)),
        [0; 2],
        "turn-head readers encoded recorded writes"
    );
}

#[test]
fn changing_a_record_option_encodes_no_unread_json() {
    for mapped in [false, true] {
        let source = include_str!("../../../contract/corpus/records.contract");
        let plan = contract::compile(source).unwrap().encode();
        let mut engine =
            Calling::<Restoring>::new(&plan, 1, Box::new(Fixed), DEFAULT_VIEWPORT, Links::ALL)
                .unwrap();
        if mapped {
            engine.map = Some(build::development_map(|_, _| None));
        }
        engine.open("/").unwrap();
        engine.take_slot_work();
        for (test_id, value) in [
            ("retitle", r#"["Errands","eggs",false]"#),
            ("discard", "null"),
        ] {
            let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
                test_id: test_id.into(),
            }) else {
                panic!("expected {test_id}");
            };
            let index = engine.next_turn_index();
            assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
            assert_eq!(
                engine.take_slot_work(),
                [0; 2],
                "{test_id} encoded an unread option"
            );
            let turn = &engine.turns(index)[0];
            assert_eq!(turn.writes.len(), 1);
            assert_eq!(
                (turn.writes[0].slot.as_str(), turn.writes[0].value.as_str()),
                ("draft", value)
            );
            assert_eq!(engine.take_slot_work()[0], 1);
        }
    }
}

fn check_unread_append(eager: bool) {
    for rows in [100, 10_000] {
        for mapped in [false, true] {
            let mut engine = journal_engine(&edit_source(rows), mapped, eager);
            let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find {
                test_id: "add".into(),
            }) else {
                panic!("expected an append button");
            };
            for forget in [false, true] {
                let index = engine.next_turn_index();
                engine.take_slot_work();
                let started = Instant::now();
                assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
                assert_eq!(engine.run(), Verdict::Accepted);
                if forget {
                    engine.forget_turns(index);
                }
                let work = engine.take_slot_work();
                println!(
                    "{rows} rows | map {mapped} | forget {forget} | append | {work:?} | {:?}",
                    started.elapsed()
                );
                assert_eq!(work, [0; 2], "unread append encoded a recorded value");
                assert_eq!(engine.next_turn_index(), index + 1);
            }
        }
    }
}

#[test]
fn recording_an_unread_append_spends_no_json_at_either_size() {
    check_unread_append(false);
}

#[test]
#[should_panic(expected = "unread append encoded a recorded value")]
fn seeded_eager_encoding_fails_the_unread_append_law() {
    check_unread_append(true);
}

const RECORD_FIXTURE: &str = r#"component App
  state n = 1
  state divisor = 1
  state draft = ""
  state items = range(ROWS)
  derive shown = 10 / divisor
  action add
    n = n + 1
  action append
    items = items.concat([3])
  action typed(v: string)
    draft = v
  action abort
    n = n + 1
    divisor = 0
  view
    column
      button testId="add" press=add
        text `${shown}`
      button testId="append" press=append
        text `${items.length}`
      button testId="abort" press=abort
        text "Abort"
      input testId="field" value=draft input=typed aria-label="Draft"
      list virtualized=true testId="list" height=96 width="100%" estimated-item-height=32
        for i in range(100) key=i
          text `Row ${i}` height=32
"#;

fn record_transcript(
    source: &str,
    mapped: bool,
    eager: bool,
    seed_current: bool,
) -> Vec<(Turn, Option<Detail>)> {
    let mut engine = journal_engine(source, mapped, eager);
    let mut find = |id: &str| {
        let Ok(Answered::Node(Some(node))) = engine.sync(Question::Find { test_id: id.into() })
        else {
            panic!("expected {id} in the record fixture");
        };
        node
    };
    let small = Event::Press { node: find("add") };
    let append = Event::Press {
        node: find("append"),
    };
    let field = find("field");
    let list = find("list");
    let abort = Event::Press {
        node: find("abort"),
    };
    let scroll = |offset| Event::Scroll {
        node: list,
        motion: ScrollMotion::Offset(offset),
        position: None,
    };
    for (event, verdict) in [
        (small.clone(), Verdict::Accepted),
        (
            Event::Text {
                node: field,
                text: "a\n\"é".into(),
            },
            Verdict::Accepted,
        ),
        (scroll(96.), Verdict::Accepted),
        (scroll(128.), Verdict::Accepted),
        (append.clone(), Verdict::Accepted),
        (abort, Verdict::CommitRefused),
        (small, Verdict::Accepted),
        (append, Verdict::Accepted),
    ] {
        assert_eq!(engine.post(event), Verdict::Queued);
        assert_eq!(engine.run(), verdict);
        while let Some(revision) = engine.take_revision().unwrap() {
            let h = revision.header;
            assert_eq!(
                engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)),
                Verdict::Accepted,
            );
        }
    }
    if seed_current {
        let current = engine.runner.as_ref().unwrap().slot("n").unwrap().clone();
        let write = &mut engine.turns[1].as_mut().unwrap().writes[0];
        assert_eq!(write.slot, "n");
        write.value = record::KeptValue::Value(current);
    }
    engine
        .turns(0)
        .into_iter()
        .map(|turn| {
            let detail = engine.detail(turn.index).cloned();
            (turn, detail)
        })
        .collect()
}

fn check_record_transcript(seed_current: bool) {
    for rows in [100, 10_000] {
        let source = RECORD_FIXTURE.replace("ROWS", &rows.to_string());
        for mapped in [false, true] {
            let expected = record_transcript(&source, mapped, true, false);
            let observed = record_transcript(&source, mapped, false, seed_current);
            assert_eq!(expected.len(), 9);
            assert_eq!(observed.len(), expected.len());
            for ((actual, detail), (eager, eager_detail)) in observed.into_iter().zip(expected) {
                assert!(
                    actual == eager && detail == eager_detail,
                    "record transcript differs at turn {} with {rows} rows and map {mapped}",
                    eager.index
                );
            }
        }
    }
}

#[test]
fn deferred_record_transcripts_equal_eager_records() {
    check_record_transcript(false);
}

#[test]
#[should_panic(expected = "record transcript differs at turn 1")]
fn seeded_live_value_fails_the_record_transcript() {
    check_record_transcript(true);
}
