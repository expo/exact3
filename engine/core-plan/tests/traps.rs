//! Drive wire bodies and scopes through the core VM and check values, traps
//! (including exact faulting byte offset and operand), and operator laws.
use exact_core_eval::{Scope, Trap};
use exact_plan::{
    asm::{Arg, Asm},
    Opcode, Plan, SlotsId, Stdlib, Value,
};

#[derive(Default)]
struct Frame {
    item: Option<Value>,
}

struct Inputs<'a> {
    params: &'a [Value],
    frames: &'a [Frame],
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

/// Evaluate assembled code on the core VM. `stand_in` replaces each instruction of
/// its first opcode with the step of its second.
fn run_core(
    p: &Plan,
    params: &[Value],
    frames: &[Frame],
    code: &[u8],
    stand_in: Option<(Opcode, Opcode)>,
) -> Result<Value, String> {
    exact_core_eval::lower(code)
        .map_err(|key| format!("refused: {key}"))
        .and_then(|mut steps| {
            if let Some((replaced, with)) = stand_in {
                let mut r = exact_plan::bytes::Reader::new(code);
                for step in &mut steps {
                    if exact_core_eval::instruction(&mut r).unwrap().0 == replaced {
                        step.run = exact_core_eval::handler(with).unwrap();
                    }
                }
            }
            exact_core_eval::run(&steps, p, &mut Inputs { params, frames })
                .map_err(|e| format!("{e:?}"))
        })
}

fn eval_body(
    p: &Plan,
    params: &[Value],
    frames: &[Frame],
    body: impl FnOnce(&mut Asm),
) -> Result<Value, String> {
    let mut asm = Asm::new();
    body(&mut asm);
    run_core(p, params, frames, &asm.finish(), None)
}

/// Independent reference evaluator for the operator family (binary arithmetic,
/// UTF-16 string / IEEE-754 numeric ordering, equality, and conditional jumps).
fn eval_operator_reference(code: &[u8], params: &[Value]) -> Result<Value, String> {
    let mut stack: Vec<Value> = Vec::new();
    let mut r = exact_plan::bytes::Reader::new(code);
    while !r.is_empty() {
        let pc = r.position();
        let (op, args) = exact_core_eval::instruction(&mut r).map_err(|e| format!("{e:?}"))?;
        match op {
            Opcode::LoadParam => {
                let index = args[0] as u16;
                let v = params
                    .get(index as usize)
                    .cloned()
                    .ok_or_else(|| format!("BadParam {{ pc: {pc}, index: {index} }}"))?;
                stack.push(v);
            }
            Opcode::Number => {
                stack.push(Value::Number(f64::from_bits(args[0])));
            }
            Opcode::Jump => {
                r = exact_plan::bytes::Reader::new(code);
                r.bytes(args[0] as usize).map_err(|e| format!("{e:?}"))?;
            }
            Opcode::JumpIfFalse => {
                let cond = stack
                    .pop()
                    .ok_or_else(|| format!("StackUnderflow {{ pc: {pc} }}"))?;
                let Value::Bool(b) = cond else {
                    return Err(format!("TypeMismatch {{ pc: {pc}, op: JumpIfFalse }}"));
                };
                if !b {
                    r = exact_plan::bytes::Reader::new(code);
                    r.bytes(args[0] as usize).map_err(|e| format!("{e:?}"))?;
                }
            }
            Opcode::Add | Opcode::Sub | Opcode::Mul | Opcode::Div | Opcode::Rem => {
                let right = stack
                    .pop()
                    .ok_or_else(|| format!("StackUnderflow {{ pc: {pc} }}"))?;
                let left = stack
                    .pop()
                    .ok_or_else(|| format!("StackUnderflow {{ pc: {pc} }}"))?;
                let (Value::Number(a), Value::Number(b)) = (left, right) else {
                    return Err(format!("TypeMismatch {{ pc: {pc}, op: {op:?} }}"));
                };
                let out = match op {
                    Opcode::Add => a + b,
                    Opcode::Sub => a - b,
                    Opcode::Mul => a * b,
                    Opcode::Div => a / b,
                    Opcode::Rem => a % b,
                    _ => unreachable!(),
                };
                stack.push(Value::Number(out));
            }
            Opcode::Lt | Opcode::Le | Opcode::Gt | Opcode::Ge => {
                let right = stack
                    .pop()
                    .ok_or_else(|| format!("StackUnderflow {{ pc: {pc} }}"))?;
                let left = stack
                    .pop()
                    .ok_or_else(|| format!("StackUnderflow {{ pc: {pc} }}"))?;
                let out = match (&left, &right) {
                    (Value::Number(a), Value::Number(b)) => match op {
                        Opcode::Lt => a < b,
                        Opcode::Le => a <= b,
                        Opcode::Gt => a > b,
                        Opcode::Ge => a >= b,
                        _ => unreachable!(),
                    },
                    (a, b) if a.is_str() && b.is_str() => {
                        let cmp = a
                            .as_str()
                            .unwrap()
                            .encode_utf16()
                            .cmp(b.as_str().unwrap().encode_utf16());
                        match op {
                            Opcode::Lt => cmp.is_lt(),
                            Opcode::Le => cmp.is_le(),
                            Opcode::Gt => cmp.is_gt(),
                            Opcode::Ge => cmp.is_ge(),
                            _ => unreachable!(),
                        }
                    }
                    _ => return Err(format!("TypeMismatch {{ pc: {pc}, op: {op:?} }}")),
                };
                stack.push(Value::Bool(out));
            }
            Opcode::Eq | Opcode::Ne => {
                let right = stack
                    .pop()
                    .ok_or_else(|| format!("StackUnderflow {{ pc: {pc} }}"))?;
                let left = stack
                    .pop()
                    .ok_or_else(|| format!("StackUnderflow {{ pc: {pc} }}"))?;
                let eq = match (&left, &right) {
                    (Value::Number(a), Value::Number(b)) => a == b,
                    (Value::Bool(a), Value::Bool(b)) => a == b,
                    (a, b) if a.is_str() && b.is_str() => a.as_str() == b.as_str(),
                    (Value::Unit, Value::Unit) => true,
                    (Value::Option(_), Value::Option(_))
                    | (Value::List(_), Value::List(_))
                    | (Value::Record(_), Value::Record(_)) => left == right,
                    _ => return Err(format!("TypeMismatch {{ pc: {pc}, op: {op:?} }}")),
                };
                stack.push(Value::Bool(if op == Opcode::Eq { eq } else { !eq }));
            }
            Opcode::Return => break,
            other => panic!("unexpected opcode in operator reference: {other:?}"),
        }
    }
    Ok(stack.pop().unwrap_or(Value::Unit))
}

fn plan() -> Plan {
    contract::compile("component App\n  view\n    text \"traps\"\n").unwrap()
}

#[test]
fn scope_indices_value_sizes_and_iteration_payloads_match() {
    let p = plan();
    let item = Value::record(vec![Value::str("row")]);
    let frames = [Frame { item: Some(item) }];
    let field = |a: &mut Asm, index| {
        a.load_item(0).op(Opcode::Field, &[Arg::U16(index)]);
    };
    assert_eq!(
        eval_body(&p, &[], &frames, |a| field(a, 0)).unwrap(),
        Value::str("row")
    );
    assert_eq!(
        eval_body(&p, &[], &frames, |a| field(a, 1)).unwrap_err(),
        "BadField { pc: 3, index: 1 }"
    );
    assert_eq!(
        eval_body(&p, &[], &frames, |a| {
            a.load_item(1);
        })
        .unwrap_err(),
        "BadScope { pc: 0, depth: 1 }"
    );
    assert_eq!(
        eval_body(&p, &[], &[], |a| {
            a.load_param(2);
        })
        .unwrap_err(),
        "BadParam { pc: 0, index: 2 }"
    );
    assert_eq!(
        eval_body(&p, &[], &[], |a| {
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
            eval_body(&p, &[Value::Number(n)], &[], |a| {
                a.load_param(0).call(Stdlib::Range);
            })
            .unwrap_err(),
            expected
        );
    }
    assert_eq!(
        eval_body(&p, &[], &[], |a| {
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
        eval_body(&p, &[shared], &[], |a| {
            a.load_param(0).simple(Opcode::Unit).list(2);
        })
        .unwrap_err(),
        "ValueTooLarge { pc: 4 }"
    );
    let text = Value::str(&"x".repeat(exact_plan::strings::MAX_STRING / 2 + 1));
    assert_eq!(
        eval_body(&p, &[text], &[], |a| {
            a.load_param(0).load_param(0).simple(Opcode::Concat);
        })
        .unwrap_err(),
        "StringTooLong { pc: 6 }"
    );
}

/// A filter that keeps every item answers the list it was given, the same allocation;
/// one that drops an item answers a new list.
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
    let kept = eval_body(&p, std::slice::from_ref(&xs), &[], above(0.)).unwrap();
    assert_eq!(kept, xs);
    assert!(given(&kept), "the core's VM made a list");
    let filtered = eval_body(&p, std::slice::from_ref(&xs), &[], above(1.)).unwrap();
    assert_eq!(filtered, Value::list(vec![Value::Number(2.)]));
    assert!(!given(&filtered));
}

#[test]
fn formatted_ties_time_and_casing_match_the_runner() {
    let p = plan();
    for (n, places, expected) in [
        (-0., 0., "0"),
        (0.125, 2., "0.13"),
        (-0.25, 1., "-0.3"),
        (-0.125, 2., "-0.13"),
        (2.5, 0., "3"),
        (1.005, 2., "1.00"),
        (1e21, 0., "1e+21"),
        (1e-320, 2., "0.00"),
        (f64::INFINITY, 2., ""),
    ] {
        let got = eval_body(&p, &[Value::Number(n), Value::Number(places)], &[], |a| {
            a.load_param(0).load_param(1).call(Stdlib::ToFixed);
        })
        .unwrap();
        assert_eq!(got, Value::str(expected), "toFixed({n}, {places})");
    }
    // Casing maps through the leaf both engines call, bounded by the string limit.
    // `ŉ` is two bytes and its uppercase three, so only that mapping passes the limit.
    let long = "ŉ".repeat(exact_plan::strings::MAX_STRING / 2);
    for text in ["Straße", "ΟΣ", "İ", "ǅ", "", long.as_str()] {
        for f in [Stdlib::ToLowerCase, Stdlib::ToUpperCase] {
            let result = eval_body(&p, &[Value::str(text)], &[], |a| {
                a.load_param(0).call(f);
            });
            let fits = text.len() < long.len() || f == Stdlib::ToLowerCase;
            assert_eq!(result.is_ok(), fits, "{} {result:?}", f.name());
            if let Ok(v) = result {
                let want = match f {
                    Stdlib::ToLowerCase => text.to_lowercase(),
                    Stdlib::ToUpperCase => text.to_uppercase(),
                    _ => unreachable!(),
                };
                assert_eq!(v, Value::str(&want), "{}({text:?})", f.name());
            }
        }
    }
    // A layout read has no step; it is refused by its name and never reaches a run.
    let mut asm = Asm::new();
    asm.load_param(0).call(Stdlib::Frame);
    let refused = exact_core_eval::lower(&asm.finish()).err();
    assert_eq!(refused.as_deref(), Some("stdlib.frame"));
    for (n, offset, mode, expected) in [
        (-0.5, -60., "2-digit", "11:00 PM"),
        (0., 1081., "short", ""),
        (253402300799999., 0., "short", "11:59 PM"),
    ] {
        let params = [
            Value::Number(n),
            Value::Number(offset),
            Value::str(mode),
            Value::str(""),
        ];
        let got = eval_body(&p, &params, &[], |a| {
            for i in 0..4 {
                a.load_param(i);
            }
            a.call(Stdlib::FormatTime);
        })
        .unwrap();
        assert_eq!(
            got,
            Value::str(expected),
            "formatTime({n}, {offset}, {mode})"
        );
    }
}

#[test]
fn numeric_addition_uses_the_runner_value_and_operand_traps() {
    let p = plan();
    for (a, b) in [(0.5, 2.), (-0., -0.), (f64::MAX, f64::MAX)] {
        let v = eval_body(&p, &[], &[], |body| {
            body.number(a).number(b).simple(Opcode::Add);
        })
        .unwrap();
        assert_eq!(v.as_number().unwrap().to_bits(), (a + b).to_bits());
    }
    for (operands, expected) in [
        (1, "StackUnderflow { pc: 1 }"),
        (2, "TypeMismatch { pc: 2, op: Add }"),
    ] {
        let failure = eval_body(&p, &[], &[], |body| {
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
                eval_body(&p, &[left.clone(), right.clone()], &[], |a| {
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
            let result = eval_body(&p, &[], &[], code);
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
        eval_body(&p, &[], &[], |a| {
            a.simple(None).simple(Unwrap);
        })
        .unwrap_err(),
        "UnwrapNone { pc: 1 }"
    );
}

/// Subtraction, remainder and the ordered comparisons, which this family draws.
const FIVE: [Opcode; 5] = [Opcode::Sub, Opcode::Rem, Opcode::Lt, Opcode::Le, Opcode::Ge];
/// The binary operators the family nests them with.
const SIX: [Opcode; 6] = [
    Opcode::Add,
    Opcode::Mul,
    Opcode::Div,
    Opcode::Gt,
    Opcode::Eq,
    Opcode::Ne,
];
/// The zeros, an integer past 2^53, the smallest and largest magnitudes, NaN and the
/// infinities.
const NUMBERS: [f64; 13] = [
    0.,
    -0.,
    1.,
    -1.,
    2.5,
    -7.25,
    5e-324,
    f64::MAX,
    f64::MIN,
    9007199254740992.,
    f64::NAN,
    f64::INFINITY,
    f64::NEG_INFINITY,
];
/// Strings whose order by UTF-16 code units is not their order by code point.
const STRINGS: [&str; 7] = ["", "a", "ab", "B", "😀", "\u{e000}", "～"];

/// A result with a number's bits, so the sign of a zero and the bits of a NaN take part.
fn shown(result: &Result<Value, String>) -> String {
    match result {
        Ok(Value::Number(n)) => format!("number {:016x}", n.to_bits()),
        other => format!("{other:?}"),
    }
}

/// How a reading on the core, as the core retains it, agrees with the reference.
#[derive(Debug, PartialEq)]
enum Agreement {
    Bits,
    OneNan,
    Differs,
}

fn agreement(core: &Result<Value, String>, reference: &Result<Value, String>) -> Agreement {
    let nan = |reading: &Result<Value, String>| match reading {
        Ok(Value::Number(n)) if n.is_nan() => Some(n.to_bits()),
        _ => None,
    };
    match (nan(core), nan(reference)) {
        (Some(exact_core_eval::ONE_NAN), Some(exact_core_eval::ONE_NAN)) => Agreement::Bits,
        (Some(exact_core_eval::ONE_NAN), Some(_)) => Agreement::OneNan,
        (Some(_), _) => Agreement::Differs,
        _ if shown(core) == shown(reference) => Agreement::Bits,
        _ => Agreement::Differs,
    }
}

fn operator_family(
    stand_in: Option<(Opcode, Opcode)>,
    retain: fn(Value) -> Value,
) -> ([usize; 5], Vec<String>) {
    let p = plan();
    let mut operands: Vec<_> = NUMBERS.into_iter().map(Value::Number).collect();
    operands.extend(STRINGS.into_iter().map(Value::str));
    operands.extend([
        Value::Bool(false),
        Value::Bool(true),
        Value::Unit,
        Value::NONE,
        Value::some(Value::Number(1.)),
        Value::list(vec![Value::Number(1.)]),
        Value::record(vec![Value::Number(1.)]),
    ]);
    let mut tally = [0; 5];
    let mut first = Vec::new();
    let mut case = |name: String, params: &[Value], body: &dyn Fn(&mut Asm)| {
        let mut asm = Asm::new();
        body(&mut asm);
        let code = asm.finish();
        let reference = eval_operator_reference(&code, params);
        let core = run_core(&p, params, &[], &code, stand_in).map(retain);
        let agreement = agreement(&core, &reference);
        let class = match &core {
            Err(refusal) if refusal.starts_with("refused: opcode.") => 1,
            _ if agreement == Agreement::Differs => 2,
            _ => 0,
        };
        tally[class] += 1;
        tally[3] += usize::from(agreement == Agreement::OneNan);
        tally[4] += usize::from(matches!(&core, Ok(Value::Number(n)) if n.is_nan()));
        if class == 2 && first.len() < 8 {
            first.push(format!(
                "{name}: core {}, reference {}",
                shown(&core),
                shown(&reference)
            ));
        }
    };
    for op in FIVE {
        if stand_in.is_some_and(|(replaced, _)| replaced != op) {
            continue;
        }
        for left in &operands {
            for right in &operands {
                let params = [left.clone(), right.clone()];
                case(format!("{left:?} {op:?} {right:?}"), &params, &|a| {
                    a.load_param(0).load_param(1).simple(op);
                });
                case(format!("{left:?} {op:?} {right:?} ?"), &params, &|a| {
                    let (otherwise, end) = (a.label(), a.label());
                    a.load_param(0).load_param(1).simple(op);
                    a.jump_if_false(otherwise).load_param(0).jump(end);
                    a.place(otherwise).load_param(1).place(end);
                });
            }
        }
        for count in 0..2 {
            case(format!("{op:?} of {count}"), &[], &|a| {
                for _ in 0..count {
                    a.number(1.);
                }
                a.simple(op);
            });
        }
        let nested = [0, 1, 2, 5, 10, 11, 12].map(|at| NUMBERS[at]);
        for outer in SIX {
            for a in nested {
                for b in nested {
                    for c in nested {
                        let params = [a, b, c].map(Value::Number);
                        case(format!("({a} {op:?} {b}) {outer:?} {c}"), &params, &|asm| {
                            asm.load_param(0).load_param(1).simple(op);
                            asm.load_param(2).simple(outer);
                        });
                        case(format!("{c} {outer:?} ({a} {op:?} {b})"), &params, &|asm| {
                            asm.load_param(2).load_param(0).load_param(1);
                            asm.simple(op).simple(outer);
                        });
                    }
                }
            }
        }
    }
    (tally, first)
}

/// The family's size: the cases on each side of the comparison.
const OPERATOR_CASES: usize = 5 * (2 * 27 * 27 + 2 + 6 * 2 * 7 * 7 * 7);
/// The cases whose reading is a NaN.
const OPERATOR_NANS: usize = 2_759;

/// Each of the five agrees with the reference semantics in every case of the family,
/// value or trap, at the faulting byte.
#[test]
fn subtraction_remainder_and_ordering_match_the_runner_in_every_case() {
    let (tally, first) = operator_family(None, exact_core_eval::one_nan);
    let [equal, refused, differing, by_rule, nans] = tally;
    println!("operator family: {equal} equal, {refused} refused and {differing} differing of {OPERATOR_CASES}; {nans} readings hold a NaN, {by_rule} of them agree by the one-NaN rule");
    assert_eq!(
        [equal, refused, differing],
        [OPERATOR_CASES, 0, 0],
        "{first:?}"
    );
    assert_eq!(nans, OPERATOR_NANS);
    assert!(by_rule <= nans);
    let p = plan();
    let number = |op, a: f64, b: f64| {
        let mut asm = Asm::new();
        asm.load_param(0).load_param(1).simple(op);
        let code = asm.finish();
        let params = [Value::Number(a), Value::Number(b)];
        let core = run_core(&p, &params, &[], &code, None).map(exact_core_eval::one_nan);
        let reference = eval_operator_reference(&code, &params);
        assert_ne!(agreement(&core, &reference), Agreement::Differs);
        match core.unwrap() {
            Value::Number(n) => format!("{n:?}"),
            other => format!("{other:?}"),
        }
    };
    for (op, a, b, want) in [
        (Opcode::Sub, -0., 0., "-0.0"),
        (Opcode::Sub, 0., 0., "0.0"),
        (Opcode::Sub, f64::INFINITY, f64::INFINITY, "NaN"),
        (Opcode::Sub, 0.1, 0.3, "-0.19999999999999998"),
        (Opcode::Rem, -7.5, 2., "-1.5"),
        (Opcode::Rem, 7.5, -2., "1.5"),
        (Opcode::Rem, -4., 2., "-0.0"),
        (Opcode::Rem, 5., 0., "NaN"),
        (Opcode::Rem, f64::INFINITY, 2., "NaN"),
        (Opcode::Rem, 5., f64::NEG_INFINITY, "5.0"),
        (Opcode::Rem, 1e300, 7., "1.0"),
        (Opcode::Lt, -0., 0., "Bool(false)"),
        (Opcode::Le, -0., 0., "Bool(true)"),
        (Opcode::Ge, 0., -0., "Bool(true)"),
        (Opcode::Lt, f64::NAN, 1., "Bool(false)"),
        (Opcode::Le, f64::NAN, f64::NAN, "Bool(false)"),
        (Opcode::Ge, 1., f64::NAN, "Bool(false)"),
        (Opcode::Lt, f64::NEG_INFINITY, f64::MIN, "Bool(true)"),
        (Opcode::Ge, f64::INFINITY, f64::MAX, "Bool(true)"),
    ] {
        assert_eq!(number(op, a, b), want, "{a:?} {op:?} {b:?}");
    }
    for (op, a, b, want) in [
        (Opcode::Lt, "😀", "\u{e000}", true),
        (Opcode::Ge, "😀", "\u{e000}", false),
        (Opcode::Le, "a", "ab", true),
        (Opcode::Le, "ab", "ab", true),
        (Opcode::Lt, "ab", "ab", false),
        (Opcode::Ge, "", "", true),
        (Opcode::Lt, "B", "a", true),
    ] {
        let v = eval_body(&p, &[Value::str(a), Value::str(b)], &[], |asm| {
            asm.load_param(0).load_param(1).simple(op);
        });
        assert_eq!(v.unwrap(), Value::Bool(want), "{a:?} {op:?} {b:?}");
    }
    for (op, operands) in [(Opcode::Sub, 1), (Opcode::Rem, 2), (Opcode::Ge, 2)] {
        let failure = eval_body(&p, &[], &[], |asm| {
            for _ in 0..operands {
                asm.simple(Opcode::Unit);
            }
            asm.simple(op);
        });
        let want = match operands {
            1 => "StackUnderflow { pc: 1 }".to_string(),
            _ => format!("TypeMismatch {{ pc: 2, op: {op:?} }}"),
        };
        assert_eq!(failure.unwrap_err(), want);
    }
}

/// Seeds: each of the five on the step of each other binary operator. The family counts a
/// difference for every one, so no step of the eleven passes for another of the five.
#[test]
fn an_operator_on_the_step_of_another_is_refused() {
    let mut refused = 0;
    for replaced in FIVE {
        for with in FIVE.into_iter().chain(SIX) {
            if with == replaced {
                continue;
            }
            let (tally, _) = operator_family(Some((replaced, with)), exact_core_eval::one_nan);
            assert_eq!(tally[1], 0, "{replaced:?} must lower");
            assert!(tally[2] > 0, "{with:?}'s step passes for {replaced:?}'s");
            refused += 1;
        }
    }
    println!("operator seeds: {refused} refused");
    assert_eq!(refused, 50);
}

/// Seed: a core that kept the sign a NaN was computed with. The comparison counts a
/// difference for every reading that holds a NaN, so the rule admits the one NaN alone.
#[test]
fn a_core_that_keeps_another_nan_is_refused() {
    let signed = |value| match value {
        Value::Number(n) if n.is_nan() => {
            Value::Number(f64::from_bits(exact_core_eval::ONE_NAN | 1 << 63))
        }
        value => value,
    };
    let (tally, _) = operator_family(None, signed);
    assert_eq!((tally[2], tally[3]), (OPERATOR_NANS, 0));
}
