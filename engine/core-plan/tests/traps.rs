//! Drive the same wire body and scope through both VMs. Observe the value
//! or the complete trap, including the offending byte offset and operand.
use exact_core_eval::{Scope, Trap};
use exact_plan::{
    asm::{Arg, Asm},
    Opcode, Plan, SlotsId, Stdlib, Value,
};
use exact_runner::vm;
struct Inputs<'a> {
    params: &'a [Value],
    frames: &'a [vm::Frame],
}
impl Scope for Inputs<'_> {
    fn executable(&self, _: u32) -> Option<std::rc::Rc<[exact_core_eval::Step]>> {
        None
    }
    fn cut(&self, region: Option<u32>) -> Option<u16> {
        region.is_none().then_some(0)
    }
    fn slot(&mut self, _: SlotsId, pc: usize) -> Result<Value, Trap> {
        Err(Trap::Malformed { pc })
    }
    fn param(&self, index: u16, pc: usize) -> Result<Value, Trap> {
        self.params
            .get(index as usize)
            .cloned()
            .ok_or(Trap::BadParam { pc, index })
    }
    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.frames
            .iter()
            .rev()
            .nth(depth as usize)
            .and_then(|f| f.item.clone())
            .ok_or(Trap::BadScope { pc, depth })
    }
}
/// One wire body on the core's VM and on the runner's, in that order.
fn both(
    p: &Plan,
    params: &[Value],
    frames: &[vm::Frame],
    body: impl FnOnce(&mut Asm),
) -> [Result<Value, String>; 2] {
    let mut asm = Asm::new();
    body(&mut asm);
    let code = asm.finish();
    let strings = vm::intern(p);
    let env = vm::Env {
        demand: None,
        plan: p,
        strings: &strings,
        router: None,
        lists: Some(&exact_runner::LISTS),
        format: Some(exact_runner::formatting),
        geometry: None,
        slots: &[],
        derives: &[],
        resources: (&[]).into(),
        params,
        frames,
        now_ms: 0.,
        pending_resources: (&[]).into(),
        current_resources: (&[]).into(),
        failed_resources: (&[]).into(),
        failed_why: (&[]).into(),
        pending_mutations: &[],
        failed_mutations: &[],
        store_dependent_derives: &[],
        store_dependent_resources: (&[]).into(),
    };
    let expected = vm::eval(&code, &env, &[])
        .map(|o| o.value)
        .map_err(|e| format!("{e:?}"));
    let steps = exact_core_eval::lower(&code).unwrap();
    let actual = exact_core_eval::run(&steps, p, &mut Inputs { params, frames })
        .map_err(|e| format!("{e:?}"));
    [actual, expected]
}
fn compare(
    p: &Plan,
    params: &[Value],
    frames: &[vm::Frame],
    body: impl FnOnce(&mut Asm),
) -> Result<Value, String> {
    let [actual, expected] = both(p, params, frames, body);
    assert_eq!(actual, expected);
    actual
}
fn plan() -> Plan {
    contract::compile("component App\n  view\n    text \"traps\"\n").unwrap()
}

#[test]
fn scope_indices_value_sizes_and_iteration_payloads_match() {
    let p = plan();
    let item = Value::record(vec![Value::str("row")]);
    let frames = [vm::Frame {
        item: Some(item),
        ..Default::default()
    }];
    let field = |a: &mut Asm, index| {
        a.load_item(0).op(Opcode::Field, &[Arg::U16(index)]);
    };
    assert_eq!(
        compare(&p, &[], &frames, |a| field(a, 0)).unwrap(),
        Value::str("row")
    );
    assert_eq!(
        compare(&p, &[], &frames, |a| field(a, 1)).unwrap_err(),
        "BadField { pc: 3, index: 1 }"
    );
    assert_eq!(
        compare(&p, &[], &frames, |a| {
            a.load_item(1);
        })
        .unwrap_err(),
        "BadScope { pc: 0, depth: 1 }"
    );
    assert_eq!(
        compare(&p, &[], &[], |a| {
            a.load_param(2);
        })
        .unwrap_err(),
        "BadParam { pc: 0, index: 2 }"
    );
    assert_eq!(
        compare(&p, &[], &[], |a| {
            a.simple(Opcode::Eq);
        })
        .unwrap_err(),
        "StackUnderflow { pc: 0 }"
    );
    for (n, expected) in [
        (3.5, "RangeCount { pc: 3, non_finite: false }"),
        (f64::INFINITY, "RangeCount { pc: 3, non_finite: true }"),
        (65537., "IterationLimit { pc: 3 }"),
    ] {
        assert_eq!(
            compare(&p, &[Value::Number(n)], &[], |a| {
                a.load_param(0).call(Stdlib::Range);
            })
            .unwrap_err(),
            expected
        );
    }
    assert_eq!(
        compare(&p, &[], &[], |a| {
            a.number(0.);
            for _ in 0..65 {
                a.simple(Opcode::Some);
            }
        })
        .unwrap_err(),
        "ValueTooDeep { pc: 73 }"
    );
    let mut shared = Value::Unit;
    for _ in 0..23 {
        shared = Value::list(vec![shared.clone(), shared]);
    }
    assert_eq!(
        compare(&p, &[shared], &[], |a| {
            a.load_param(0).simple(Opcode::Unit).list(2);
        })
        .unwrap_err(),
        "ValueTooLarge { pc: 4 }"
    );
    let text = Value::str(&"x".repeat(exact_plan::strings::MAX_STRING / 2 + 1));
    assert_eq!(
        compare(&p, &[text], &[], |a| {
            a.load_param(0).load_param(0).simple(Opcode::Concat);
        })
        .unwrap_err(),
        "StringTooLong { pc: 6 }"
    );
}
/// A filter that keeps every item answers the list it was given, the same allocation,
/// on both VMs; one that drops an item answers a new list.
#[test]
fn a_filter_that_keeps_every_item_answers_its_own_list() {
    let p = plan();
    let xs = Value::list(vec![Value::Number(1.), Value::Number(2.)]);
    let above = |limit: f64| {
        move |a: &mut Asm| {
            let end = a.label();
            a.load_param(0)
                .each_item(Opcode::Filter, end)
                .load_local(0)
                .number(limit)
                .simple(Opcode::Gt)
                .place(end);
        }
    };
    let given = |v: &Value| match (v, &xs) {
        (Value::List(a), Value::List(b)) => exact_plan::Items::ptr_eq(a, b),
        _ => false,
    };
    let [core, runner] = both(&p, std::slice::from_ref(&xs), &[], above(0.));
    assert_eq!(core, runner);
    assert!(given(&runner.unwrap()), "the runner's VM made a list");
    assert!(given(&core.unwrap()), "the core's VM made a list");
    let [core, runner] = both(&p, std::slice::from_ref(&xs), &[], above(1.));
    assert_eq!(core, runner);
    assert_eq!(core.clone().unwrap(), Value::list(vec![Value::Number(2.)]));
    assert!(!given(&runner.unwrap()) && !given(&core.unwrap()));
}

#[test]
fn formatted_ties_time_and_casing_match_the_runner() {
    let p = plan();
    for n in [
        -0.,
        0.125,
        -0.25,
        -0.125,
        2.5,
        1.005,
        1e21,
        1e-320,
        f64::INFINITY,
    ] {
        for places in [0., 1., 2., 100.] {
            compare(&p, &[Value::Number(n), Value::Number(places)], &[], |a| {
                a.load_param(0).load_param(1).call(Stdlib::ToFixed);
            })
            .unwrap();
        }
    }
    // Casing maps through the leaf both engines call, bounded by the string limit.
    // `ŉ` is two bytes and its uppercase three, so only that mapping passes the limit.
    let long = "ŉ".repeat(exact_plan::strings::MAX_STRING / 2);
    for text in ["Straße", "ΟΣ", "İ", "ǅ", "", long.as_str()] {
        for f in [Stdlib::ToLowerCase, Stdlib::ToUpperCase] {
            let result = compare(&p, &[Value::str(text)], &[], |a| {
                a.load_param(0).call(f);
            });
            let fits = text.len() < long.len() || f == Stdlib::ToLowerCase;
            assert_eq!(result.is_ok(), fits, "{} {result:?}", f.name());
        }
    }
    // A layout read has no step; it is refused by its name and never reaches a run.
    let mut asm = Asm::new();
    asm.load_param(0).call(Stdlib::Frame);
    let refused = exact_core_eval::lower(&asm.finish()).err();
    assert_eq!(refused.as_deref(), Some("stdlib.frame"));
    for (n, offset, mode) in [
        (-0.5, -60., "2-digit"),
        (0., 1081., "short"),
        (253402300799999., 0., "short"),
    ] {
        let params = [
            Value::Number(n),
            Value::Number(offset),
            Value::str(mode),
            Value::str(""),
        ];
        compare(&p, &params, &[], |a| {
            for i in 0..4 {
                a.load_param(i);
            }
            a.call(Stdlib::FormatTime);
        })
        .unwrap();
    }
}

#[test]
fn numeric_addition_uses_the_runner_value_and_operand_traps() {
    let p = plan();
    for (a, b) in [(0.5, 2.), (-0., -0.), (f64::MAX, f64::MAX)] {
        let v = compare(&p, &[], &[], |body| {
            body.number(a).number(b).simple(Opcode::Add);
        })
        .unwrap();
        assert_eq!(v.as_number().unwrap().to_bits(), (a + b).to_bits());
    }
    for (operands, expected) in [
        (1, "StackUnderflow { pc: 1 }"),
        (2, "TypeMismatch { pc: 2, op: Add }"),
    ] {
        let failure = compare(&p, &[], &[], |body| {
            for _ in 0..operands {
                body.simple(Opcode::Unit);
            }
            body.simple(Opcode::Add);
        })
        .unwrap_err();
        assert_eq!(failure, expected);
    }
}

#[test]
fn ordering_conditions_and_option_branches_match_the_runner_at_the_faulting_byte() {
    use Opcode::*;
    let p = plan();
    for (left, right, greater, less) in [
        (Value::str("😀"), Value::str("\u{e000}"), false, true),
        (Value::str("ab"), Value::str("a"), true, false),
        (Value::Number(f64::NAN), Value::Number(1.), false, false),
        (Value::Number(5.), Value::Number(1.), true, false),
        (Value::Number(60.), Value::Number(60.), false, false),
    ] {
        for (op, want) in [(Gt, greater), (Lt, less)] {
            assert_eq!(
                compare(&p, &[left.clone(), right.clone()], &[], |a| {
                    a.load_param(0).load_param(1).simple(op);
                })
                .unwrap(),
                Value::Bool(want)
            );
        }
    }
    for op in [Not, Pop, Unwrap, Gt, Lt, JumpIfNone] {
        for operands in [0, 2] {
            let code = |a: &mut Asm| {
                for _ in 0..operands {
                    a.simple(Unit);
                }
                if op == JumpIfNone {
                    let end = a.label();
                    a.jump_if_none(end);
                    a.place(end);
                } else {
                    a.simple(op);
                }
            };
            let result = compare(&p, &[], &[], code);
            if operands == 0 {
                assert_eq!(result.unwrap_err(), "StackUnderflow { pc: 0 }");
            } else if op == Pop {
                assert_eq!(result.unwrap(), Value::Unit);
            } else {
                assert_eq!(
                    result.unwrap_err(),
                    format!("TypeMismatch {{ pc: 2, op: {op:?} }}")
                );
            }
        }
    }
    assert_eq!(
        compare(&p, &[], &[], |a| {
            a.simple(None).simple(Unwrap);
        })
        .unwrap_err(),
        "UnwrapNone { pc: 1 }"
    );
}
