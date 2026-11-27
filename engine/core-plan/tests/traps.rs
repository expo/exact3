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
fn compare(
    p: &Plan,
    params: &[Value],
    frames: &[vm::Frame],
    body: impl FnOnce(&mut Asm),
) -> Result<Value, String> {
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
#[test]
fn formatted_ties_and_time_match_the_runner_and_casing_is_refused() {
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
    // Casing is refused until a shared leaf exists; it never reaches a run.
    for f in [Stdlib::ToLowerCase, Stdlib::ToUpperCase] {
        let mut asm = Asm::new();
        asm.load_param(0).call(f);
        let refused = exact_core_eval::lower(&asm.finish()).err();
        assert_eq!(refused, Some(format!("stdlib.{}", f.name())));
    }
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
