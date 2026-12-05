use super::{Active, Expr};
use crate::{census::Census, plan::Plan};
use exact_engine_api::host_seams::web_runtime::WebDom as Kernel;
use exact_engine_api::host_seams::web_runtime::{WebEvent as Event, WebRunner as Runner};
use exact_plan::{
    asm::Asm, builder::PlanBuilder, ActionsId, DerivesId, NodesId, Opcode, SlotsId, Stdlib, Value,
};
use exact_scene_schema::PropId;
use serde_json::{json, Value as Json};
use std::{fs, path::Path, process::Command};

const SEED: u64 = 0x9e3779b97f4a7c15;
const COUNT: usize = 2048;
const OUTSIDE_CASES: usize = 64;
const LARGE: usize = (1 << 25) + 1;
const N: SlotsId = SlotsId(0);
const W: SlotsId = SlotsId(1);
const FLAG: SlotsId = SlotsId(2);
const MARK: SlotsId = SlotsId(3);

const PAGE: &str = r#"component App
  state n = 2
  state word = "a ! "
  state flag = true
  state mark = 0
  derive doubled = n + n
  action run(value: string)
    n = 3
    word = value
    flag = false
    mark = 1
  view
    main
      input input=run aria-label="Run" testId="run"
      text n.toString()
      text word
      text flag.toString()
      text mark.toString()
"#;

struct Random(u64);

impl Random {
    fn take(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 as usize % limit
    }
}

fn number(body: &mut Asm, random: &mut Random) {
    match random.take(11) {
        0 => {
            body.load_slot(N);
        }
        1 => {
            body.number(0.0).number(0.0).simple(Opcode::Div);
        }
        2 => {
            body.number(-0.0);
        }
        3 => {
            body.number(0.0);
        }
        4 => {
            body.number(-2.0);
        }
        5 => {
            body.load_derive(DerivesId(0));
        }
        _ => {
            body.number(random.take(20) as f64);
        }
    }
}

fn condition(body: &mut Asm, random: &mut Random, depth: usize) {
    match random.take(if depth == 0 { 4 } else { 6 }) {
        0 => {
            body.bool(false);
        }
        1 => {
            body.bool(true);
        }
        2 => {
            body.load_slot(FLAG);
        }
        3 => {
            number(body, random);
            number(body, random);
            body.simple(
                [
                    Opcode::Eq,
                    Opcode::Ne,
                    Opcode::Lt,
                    Opcode::Le,
                    Opcode::Gt,
                    Opcode::Ge,
                ][random.take(6)],
            );
        }
        choice => {
            let short = body.label();
            let end = body.label();
            condition(body, random, depth - 1);
            if choice == 5 {
                body.simple(Opcode::Not);
            }
            body.jump_if_false(short);
            condition(body, random, depth - 1);
            body.jump(end).place(short).bool(choice == 5).place(end);
        }
    }
}

fn nested_number(body: &mut Asm, random: &mut Random, depth: usize) {
    if depth == 0 {
        number(body, random);
        if random.take(2) == 0 {
            number(body, random);
            body.simple(
                [
                    Opcode::Add,
                    Opcode::Sub,
                    Opcode::Mul,
                    Opcode::Div,
                    Opcode::Rem,
                ][random.take(5)],
            );
        }
        return;
    }
    let other = body.label();
    let end = body.label();
    condition(body, random, depth - 1);
    body.jump_if_false(other);
    nested_number(body, random, depth - 1);
    body.jump(end).place(other);
    nested_number(body, random, depth - 1);
    body.place(end);
}

fn program(builder: &mut PlanBuilder, i: usize, random: &mut Random) -> (&'static str, usize, Asm) {
    let mut body = Asm::new();
    let no = body.label();
    let end = body.label();
    let mut input_len = 1;
    let kind = match i % 8 {
        0 => {
            body.load_slot(N);
            if i == 0 {
                body.bool(false);
            } else {
                condition(&mut body, random, 1);
            }
            body.jump_if_false(no).simple(Opcode::Neg);
            if i == 0 {
                body.number(0.0);
            } else {
                number(&mut body, random);
            }
            body.jump(end)
                .place(no)
                .number(0.0)
                .place(end)
                .simple(Opcode::Add)
                .store_slot(N);
            "operand below a branch"
        }
        1 => {
            let yes = builder.str(if i == 1 {
                "yes"
            } else {
                ["yes", "🙂", "é", "left"][random.take(4)]
            });
            let other = builder.str(if i == 1 {
                "no"
            } else {
                ["no", "𐀀", "opposite", "right"][random.take(4)]
            });
            let empty = builder.str("");
            body.load_slot(W).bind_local();
            if i == 1 {
                body.bool(true);
            } else {
                condition(&mut body, random, 1);
            }
            body.jump_if_false(no).str(yes);
            if i % 16 == 9 {
                body.load_param(0).simple(Opcode::Concat);
            }
            body.bind_local();
            if i == 1 || random.take(2) == 0 {
                body.str(empty);
            } else {
                let local = builder.str("local:");
                body.str(local).bind_local().load_local(2).drop_local();
            }
            body.jump(end)
                .place(no)
                .str(other)
                .bind_local()
                .load_local(0)
                .place(end)
                .load_local(1)
                .simple(Opcode::Concat)
                .store_slot(W)
                .drop_local()
                .drop_local();
            "local shared across arms"
        }
        2 => {
            if i == 2 {
                input_len = LARGE;
            } else {
                input_len = random.take(63) + 1;
            }
            body.load_param(0)
                .load_param(0)
                .simple(Opcode::Concat)
                .call(Stdlib::Length)
                .bind_local()
                .bool(true)
                .store_slot(FLAG)
                .drop_local();
            "unused local evaluation"
        }
        3 => {
            body.place(no).place(end);
            nested_number(&mut body, random, 2);
            body.store_slot(N);
            "nested conditional"
        }
        4 => {
            body.place(no).place(end);
            condition(&mut body, random, 2);
            body.store_slot(FLAG);
            "short-circuit condition"
        }
        5 => {
            body.place(no).place(end);
            let initial = builder.str("next");
            body.str(initial)
                .store_slot(W)
                .load_slot(W)
                .call(Stdlib::Trim)
                .bind_local()
                .load_local(0)
                .call(Stdlib::Length)
                .store_slot(N)
                .drop_local();
            "read after write"
        }
        6 => {
            condition(&mut body, random, 1);
            body.jump_if_false(no);
            number(&mut body, random);
            body.simple(Opcode::Some)
                .jump(end)
                .place(no)
                .simple(Opcode::None)
                .place(end);
            number(&mut body, random);
            body.simple(Opcode::Some)
                .simple(if random.take(2) == 0 {
                    Opcode::Eq
                } else {
                    Opcode::Ne
                })
                .store_slot(FLAG);
            "option comparison"
        }
        _ => {
            body.place(no).place(end);
            let bang = builder.str("!");
            body.load_slot(W)
                .str(bang)
                .call(Stdlib::IndexOf)
                .call(Stdlib::ToString)
                .store_slot(W);
            let start = random.take(4) as f64;
            body.load_slot(W)
                .number(start)
                .number(start + 2.0)
                .call(Stdlib::Slice)
                .str(bang)
                .call(Stdlib::Includes)
                .store_slot(FLAG);
            "string calls"
        }
    };
    body.number((i + 1) as f64)
        .store_slot(MARK)
        .simple(Opcode::Unit);
    (kind, input_len, body)
}

fn reason(error: &exact_engine_api::host_seams::web_runtime::WebError) -> Json {
    use exact_engine_api::host_seams::{vm::Trap, web_runtime::WebError as RunnerError};
    match error {
        RunnerError::NonFiniteValue { name } => json!({"reason":"NonFiniteValue","name":name}),
        RunnerError::Trap(Trap::StringTooLong { .. }) => json!({"reason":"StringTooLong"}),
        RunnerError::Evaluation { error, .. } => reason(error),
        other => json!({"reason":format!("{other:?}")}),
    }
}

fn values(runner: &Runner<()>) -> Vec<Json> {
    ["n", "word", "flag", "mark"]
        .iter()
        .map(|name| match runner.slot(name).unwrap() {
            Value::Number(n) if n.to_bits() == (-0.0f64).to_bits() => json!(["number", "-0"]),
            Value::Number(n) => json!(["number", n]),
            Value::Bool(b) => json!(["boolean", b]),
            value => json!(["string", value.as_str().unwrap()]),
        })
        .collect()
}

fn outside_body(builder: &mut PlanBuilder, i: usize, bound: bool) -> (&'static str, String, Asm) {
    // The initial word starts with "a". Start the next word with a
    // generated string absent from the initial one, or place it at index 1.
    let marker = char::from(b'b' + (i % 24) as u8).to_string();
    let needle = builder.str(&marker);
    let mut derive = Asm::new();
    derive
        .number(1.0)
        .load_slot(W)
        .str(needle)
        .call(Stdlib::IndexOf)
        .simple(Opcode::Div);
    let derive = builder.code(derive);
    builder.set_derive_body(DerivesId(0), derive);

    let input = if (i / 2).is_multiple_of(2) {
        marker
    } else {
        format!("a{marker}")
    };
    let mut body = Asm::new();
    body.load_param(0)
        .store_slot(W)
        .number((i + 1) as f64)
        .store_slot(MARK)
        .simple(Opcode::Unit);
    let kind = if bound {
        "field repair after a derive refuses"
    } else {
        "refusal outside the action body"
    };
    (kind, input, body)
}

#[test]
#[ignore = "Compares generated emitted JavaScript turns with the runner in Bun."]
fn generated_standalone_handlers_match_the_runner() {
    let started = std::time::Instant::now();
    println!(
        "standalone handler seed {SEED:#018x}, {COUNT} bodies and {OUTSIDE_CASES} dependent derive cases"
    );
    let compiled = contract::compile(PAGE).unwrap();
    let bound_page =
        contract::compile(&PAGE.replace("input input=run", "input value=word input=run")).unwrap();
    let mut rows = Vec::with_capacity(COUNT + OUTSIDE_CASES);
    let mut random = Random(SEED);
    let mut outside_refusals = [0, 0];
    for i in 0..COUNT + OUTSIDE_CASES {
        let bound = i >= COUNT && i % 2 == 1;
        let mut builder =
            PlanBuilder::from_plan(if bound { &bound_page } else { &compiled }.clone());
        let (kind, input_len, input, body) = if i < COUNT {
            let (kind, input_len, body) = program(&mut builder, i, &mut random);
            (kind, input_len, None, body)
        } else {
            let (kind, input, body) = outside_body(&mut builder, i, bound);
            (kind, input.len(), Some(input), body)
        };
        let body = builder.code(body);
        builder.set_action_body(ActionsId(0), body);
        let raw = builder.finish().unwrap();
        let plan = Plan::new(&raw);
        let code: Vec<_> = exact_engine_api::host_seams::vm::instructions(plan.code(body))
            .map(|i| {
                let i = i.unwrap();
                match i.op {
                    Opcode::Number => format!("Number({:?})", i.number),
                    _ => format!("{:?} {:?}", i.op, &i.args[..i.op.operands().len()]),
                }
            })
            .collect();
        let mut runner = Runner::boot(
            raw.clone(),
            (),
            Kernel::with_monospace(),
            Default::default(),
            "/",
        )
        .unwrap();
        let before = values(&runner);
        let key = runner.kernel().find_first_by_test_id("run").unwrap();
        let view = runner.kernel().node_by_key(key).unwrap().id;
        let event_text = input.clone().unwrap_or_else(|| "a".repeat(input_len));
        let verdict = runner.dispatch(view, Event::Input(event_text.into()));
        let want = values(&runner);
        if i >= COUNT {
            if verdict.is_err() {
                assert!(format!("{verdict:?}").contains("doubled"), "{verdict:?}");
                outside_refusals[usize::from(bound)] += 1;
            }
            assert_eq!(verdict.is_ok(), !(i / 2).is_multiple_of(2));
        }
        assert_eq!(
            verdict.is_ok(),
            want[3] == json!(["number", (i + 1) as f64])
        );

        // The writer receives raw scalar values at these four text probes.
        // Keeping the browser's coercion outside the probe retains signed zero.
        let mut active = Active::default();
        let mut census = Census::default();
        let input_node = raw
            .nodes
            .iter()
            .position(|node| node.handlers.len != 0)
            .unwrap() as u32;
        active.node(&plan, NodesId(input_node), false, false, false, &mut census);
        let probes: Vec<_> = (0..4).map(|i| input_node + 1 + i).collect();
        for (id, node) in probes.iter().copied().enumerate() {
            active
                .bindings
                .insert((node, PropId::Text), Expr::Slot(id as u32));
        }
        let script = if census.refusals.is_empty() {
            let cold = crate::control::ColdControls {
                reader: true,
                mounted_reader: true,
                ..Default::default()
            };
            let html = active.script(&plan, cold, &mut census).unwrap();
            json!({"html":html})
        } else {
            json!({"refusal":format!("{:?}", census.refusals)})
        };
        rows.push(json!({
            "i":i,"kind":kind,"code":code,"inputLen":input_len,"inputNode":input_node,"probes":probes,
            "before":before,"want":want,"reason":verdict.as_ref().err().map(reason),"runnerRefusal":verdict.err().map(|e|format!("{e:?}")),
            "script":script,"input":input,
            "fieldBefore":bound.then(|| before[1][1].clone()),
            "fieldWant":bound.then(|| want[1][1].clone()),
        }));
    }
    assert_eq!(outside_refusals, [OUTSIDE_CASES / 4; 2]);
    println!(
        "checked plans and runner in {} ms",
        started.elapsed().as_millis()
    );
    let scratch = tempfile::tempdir().unwrap();
    let input = scratch.path().join("handlers.json");
    fs::write(&input, serde_json::to_vec(&rows).unwrap()).unwrap();
    let runner = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/standalone-generated.mjs");
    let status = Command::new("bun").arg(runner).arg(input).status().unwrap();
    assert!(
        status.success(),
        "generated standalone action comparison failed"
    );
}
