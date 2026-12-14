//! Drive wire bodies and scopes through `exact-core-eval`, verifying values,
//! traps (including faulting byte offsets and operands), and operator laws.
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

fn eval(
    p: &Plan,
    params: &[Value],
    frames: &[Frame],
    body: impl FnOnce(&mut Asm),
) -> Result<Value, String> {
    let mut asm = Asm::new();
    body(&mut asm);
    eval_code(p, params, frames, &asm.finish(), None)
}

fn eval_code(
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
        eval(&p, &[], &frames, |a| field(a, 0)).unwrap(),
        Value::str("row")
    );
    assert_eq!(
        eval(&p, &[], &frames, |a| field(a, 1)).unwrap_err(),
        "BadField { pc: 3, index: 1 }"
    );
    assert_eq!(
        eval(&p, &[], &frames, |a| {
            a.load_item(1);
        })
        .unwrap_err(),
        "BadScope { pc: 0, depth: 1 }"
    );
    assert_eq!(
        eval(&p, &[], &[], |a| {
            a.load_param(2);
        })
        .unwrap_err(),
        "BadParam { pc: 0, index: 2 }"
    );
    assert_eq!(
        eval(&p, &[], &[], |a| {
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
            eval(&p, &[Value::Number(n)], &[], |a| {
                a.load_param(0).call(Stdlib::Range);
            })
            .unwrap_err(),
            expected
        );
    }
    assert_eq!(
        eval(&p, &[], &[], |a| {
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
        eval(&p, &[shared], &[], |a| {
            a.load_param(0).simple(Opcode::Unit).list(2);
        })
        .unwrap_err(),
        "ValueTooLarge { pc: 4 }"
    );
    let text = Value::str(&"x".repeat(exact_plan::strings::MAX_STRING / 2 + 1));
    assert_eq!(
        eval(&p, &[text], &[], |a| {
            a.load_param(0).load_param(0).simple(Opcode::Concat);
        })
        .unwrap_err(),
        "StringTooLong { pc: 6 }"
    );
}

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
    let core = eval(&p, std::slice::from_ref(&xs), &[], above(0.)).unwrap();
    assert!(given(&core), "the core's VM made a list");
    let core = eval(&p, std::slice::from_ref(&xs), &[], above(1.)).unwrap();
    assert_eq!(core, Value::list(vec![Value::Number(2.)]));
    assert!(!given(&core));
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
            let v = eval(&p, &[Value::Number(n), Value::Number(places)], &[], |a| {
                a.load_param(0).load_param(1).call(Stdlib::ToFixed);
            })
            .unwrap();
            assert!(v.as_str().is_some());
        }
    }
    let long = "ŉ".repeat(exact_plan::strings::MAX_STRING / 2);
    for text in ["Straße", "ΟΣ", "İ", "ǅ", "", long.as_str()] {
        for f in [Stdlib::ToLowerCase, Stdlib::ToUpperCase] {
            let result = eval(&p, &[Value::str(text)], &[], |a| {
                a.load_param(0).call(f);
            });
            let fits = text.len() < long.len() || f == Stdlib::ToLowerCase;
            assert_eq!(result.is_ok(), fits, "{} {result:?}", f.name());
        }
    }
    let mut asm = Asm::new();
    asm.load_param(0).call(Stdlib::Frame);
    let steps = exact_core_eval::lower(&asm.finish()).unwrap();
    let err = exact_core_eval::run(
        &steps,
        &p,
        &mut Inputs {
            params: &[Value::str("box")],
            frames: &[],
        },
    )
    .unwrap_err();
    assert_eq!(
        format!("{err:?}"),
        "MissingCapability { pc: 3, capability: \"geometry\" }"
    );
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
        eval(&p, &params, &[], |a| {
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
        let v = eval(&p, &[], &[], |body| {
            body.number(a).number(b).simple(Opcode::Add);
        })
        .unwrap();
        assert_eq!(v.as_number().unwrap().to_bits(), (a + b).to_bits());
    }
    for (operands, expected) in [
        (1, "StackUnderflow { pc: 1 }"),
        (2, "TypeMismatch { pc: 2, op: Add }"),
    ] {
        let failure = eval(&p, &[], &[], |body| {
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
                eval(&p, &[left.clone(), right.clone()], &[], |a| {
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
            let result = eval(&p, &[], &[], code);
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
        eval(&p, &[], &[], |a| {
            a.simple(None).simple(Unwrap);
        })
        .unwrap_err(),
        "UnwrapNone { pc: 1 }"
    );
}

const FIVE: [Opcode; 5] = [Opcode::Sub, Opcode::Rem, Opcode::Lt, Opcode::Le, Opcode::Ge];
const SIX: [Opcode; 6] = [
    Opcode::Add,
    Opcode::Mul,
    Opcode::Div,
    Opcode::Gt,
    Opcode::Eq,
    Opcode::Ne,
];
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
const STRINGS: [&str; 7] = ["", "a", "ab", "B", "😀", "\u{e000}", "～"];

fn shown(result: &Result<Value, String>) -> String {
    match result {
        Ok(Value::Number(n)) => format!("number {:016x}", n.to_bits()),
        other => format!("{other:?}"),
    }
}

fn operator_family(
    stand_in: Option<(Opcode, Opcode)>,
    retain: fn(Value) -> Value,
) -> ([usize; 4], Vec<String>) {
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
    let mut tally = [0; 4];
    let mut first = Vec::new();
    let mut case = |name: String, params: &[Value], body: &dyn Fn(&mut Asm)| {
        let mut asm = Asm::new();
        body(&mut asm);
        let code = asm.finish();
        let baseline = eval_code(&p, params, &[], &code, None).map(exact_core_eval::one_nan);
        let core = eval_code(&p, params, &[], &code, stand_in).map(retain);
        let class = match &core {
            Err(refusal) if refusal.starts_with("refused: opcode.") => 1,
            _ if shown(&core) != shown(&baseline) => 2,
            _ => 0,
        };
        tally[class] += 1;
        tally[3] += usize::from(matches!(&core, Ok(Value::Number(n)) if n.is_nan()));
        if class == 2 && first.len() < 8 {
            first.push(format!(
                "{name}: actual {}, baseline {}",
                shown(&core),
                shown(&baseline)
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

const OPERATOR_CASES: usize = 5 * (2 * 27 * 27 + 2 + 6 * 2 * 7 * 7 * 7);
const OPERATOR_NANS: usize = 2_759;

#[test]
fn subtraction_remainder_and_ordering_match_the_runner_in_every_case() {
    let (tally, first) = operator_family(None, exact_core_eval::one_nan);
    let [equal, refused, differing, nans] = tally;
    assert_eq!(
        [equal, refused, differing],
        [OPERATOR_CASES, 0, 0],
        "{first:?}"
    );
    assert_eq!(nans, OPERATOR_NANS);
    let p = plan();
    let number = |op, a: f64, b: f64| {
        let core = eval(&p, &[Value::Number(a), Value::Number(b)], &[], |asm| {
            asm.load_param(0).load_param(1).simple(op);
        })
        .map(exact_core_eval::one_nan);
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
        let v = eval(&p, &[Value::str(a), Value::str(b)], &[], |asm| {
            asm.load_param(0).load_param(1).simple(op);
        });
        assert_eq!(v.unwrap(), Value::Bool(want), "{a:?} {op:?} {b:?}");
    }
    for (op, operands) in [(Opcode::Sub, 1), (Opcode::Rem, 2), (Opcode::Ge, 2)] {
        let failure = eval(&p, &[], &[], |asm| {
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
    assert_eq!(refused, 50);
}

#[test]
fn a_core_that_keeps_another_nan_is_refused() {
    let signed = |value| match value {
        Value::Number(n) if n.is_nan() => {
            Value::Number(f64::from_bits(exact_core_eval::ONE_NAN | 1 << 63))
        }
        value => value,
    };
    let (tally, _) = operator_family(None, signed);
    assert_eq!((tally[2], tally[3]), (OPERATOR_NANS, OPERATOR_NANS));
}

#[test]
fn transfer_html_escapes_text_and_both_kinds_of_quoted_attribute_once() {
    let p = plan();
    let call = Stdlib::from_name("escapeHtml").expect("the transfer helper is a standard call");
    let escape = |s: &str| {
        eval(&p, &[Value::str(s)], &[], |a| {
            a.load_param(0).call(call);
        })
    };
    let raw = "峰 ☀️ & <Bay> \"North\" 'Lake' &amp;";
    let safe = "峰 ☀️ &amp; &lt;Bay&gt; &quot;North&quot; &#39;Lake&#39; &amp;amp;";
    assert_eq!(escape(raw).unwrap().as_str(), Some(safe));
    for s in ["", "El Capitan", "😀/é\n\u{301}"] {
        assert_eq!(escape(s).unwrap().as_str(), Some(s));
    }
    let mut a = Asm::new();
    a.load_param(0).call(call);
    let steps = exact_core_eval::lower(&a.finish()).unwrap();
    let error = exact_core_eval::run(
        &steps,
        &p,
        &mut Inputs {
            params: &[Value::Number(1.)],
            frames: &[],
        },
    )
    .unwrap_err();
    assert!(matches!(error, Trap::TypeMismatch { pc: 3, .. }));
}

#[test]
fn numeric_maps_select_only_a_single_item_and_a_pure_scalar() {
    let p = plan();
    for (op, name) in [
        (Opcode::Add, "add"),
        (Opcode::Sub, "sub"),
        (Opcode::Mul, "mul"),
        (Opcode::Div, "div"),
        (Opcode::Rem, "rem"),
    ] {
        for left in [true, false] {
            let mut a = Asm::new();
            let end = a.label();
            a.number(3.)
                .bind_local()
                .load_param(0)
                .each_item(Opcode::Map, end);
            if left {
                a.load_local(1);
            }
            a.load_local(0)
                .number(5.)
                .simple(Opcode::Sub)
                .simple(Opcode::Neg);
            if !left {
                a.load_local(1);
            }
            a.simple(op).place(end).drop_local();
            let code = a.finish();
            let linked = exact_core_eval::linked_body(&code).unwrap();
            assert!(
                linked.contains(&format!("project_{name}::<{left}>")),
                "{linked}"
            );
            for input in [
                Value::list(vec![
                    Value::Number(-0.),
                    Value::Number(8.),
                    Value::Number(-7.25),
                ]),
                Value::list(vec![]),
                Value::list(vec![Value::Number(1.), Value::Bool(false)]),
                Value::Unit,
            ] {
                let params = [input];
                let actual = eval_code(&p, &params, &[], &code, None);
                let expected = eval_code(&p, &params, &[], &code, Some((Opcode::Map, Opcode::Map)));
                match (actual, expected) {
                    (Ok(a), Ok(b)) => assert!(exact_core_eval::equivalent(
                        &exact_core_eval::one_nan(a),
                        &exact_core_eval::one_nan(b)
                    )),
                    (a, b) => assert_eq!(a, b),
                }
            }
        }
    }
    for invalid in [Opcode::LoadLocal, Opcode::LoadParam, Opcode::Add] {
        let mut a = Asm::new();
        let end = a.label();
        a.load_param(0).each_item(Opcode::Map, end);
        if invalid == Opcode::Add {
            a.simple(invalid);
        } else {
            a.op(invalid, &[Arg::U16(0)]);
        }
        a.load_local(0).simple(Opcode::Add).place(end);
        let linked = exact_core_eval::linked_body(&a.finish()).unwrap();
        assert!(!linked.contains("project_"), "{linked}");
    }
}

#[test]
fn projections_do_not_hoist_the_item_or_skip_a_failure_before_exhaustion() {
    let p = plan();
    // The higher local is the index. Its lower sibling varies on every invocation.
    let result = eval(&p, &[], &[], |a| {
        let end = a.label();
        a.number(8.)
            .number(4.)
            .list(2)
            .each_item(Opcode::Map, end)
            .load_local(0)
            .load_local(1)
            .simple(Opcode::Sub)
            .place(end);
    });
    assert_eq!(
        result.unwrap(),
        Value::list(vec![Value::Number(8.), Value::Number(3.)])
    );

    // A bad first item wins over a later iteration limit.
    let items = Value::list(vec![Value::Bool(false); 65_537]);
    let trap = eval(&p, &[items], &[], |a| {
        let end = a.label();
        a.load_param(0)
            .each_item(Opcode::Map, end)
            .load_local(0)
            .number(2.)
            .simple(Opcode::Mul)
            .place(end);
    })
    .unwrap_err();
    assert_eq!(trap, "TypeMismatch { pc: 20, op: Mul }");
}

#[test]
fn nested_number_maps_keep_the_original_work_limit_and_fault_location() {
    let p = plan();
    let rows = |count| {
        move |a: &mut Asm| {
            let outer = a.label();
            let inner = a.label();
            a.number(count)
                .call(Stdlib::Range)
                .each_item(Opcode::Map, outer)
                .number(100.)
                .call(Stdlib::Range)
                .each_item(Opcode::Map, inner)
                .load_local(0)
                .number(100.)
                .simple(Opcode::Mul)
                .load_local(2)
                .simple(Opcode::Add)
                .place(inner)
                .place(outer);
        }
    };
    let Value::List(items) = eval(&p, &[], &[], rows(100.)).unwrap() else {
        panic!()
    };
    let Value::List(last) = &items[99] else {
        panic!()
    };
    assert_eq!(last[99], Value::Number(9999.));
    let trap = eval(&p, &[], &[], rows(1000.)).unwrap_err();
    assert!(trap.starts_with("IterationLimit"), "{trap}");
    for count in [32768., 32769.] {
        let result = eval(&p, &[], &[], |a| {
            let end = a.label();
            a.number(count)
                .call(Stdlib::Range)
                .each_item(Opcode::Map, end)
                .number(1.)
                .load_local(0)
                .simple(Opcode::Add)
                .place(end);
        });
        assert_eq!(result.is_ok(), count == 32768.);
    }
}

#[test]
fn numeric_rows_count_every_occurrence_and_check_mixed_and_deep_tails() {
    let p = plan();
    let wrap = |v: Value| {
        eval(&p, &[v], &[], |a| {
            a.load_param(0).list(1);
        })
    };
    let row = Value::list(vec![Value::Number(1.); 64]);
    let mut nested = row.clone();
    for _ in 0..62 {
        nested = Value::list(vec![nested]);
    }
    wrap(nested.clone()).unwrap();
    assert_eq!(
        wrap(Value::list(vec![nested])).unwrap_err(),
        "ValueTooDeep { pc: 3 }"
    );

    let mut repeated = row;
    for _ in 0..18 {
        repeated = Value::list(vec![repeated.clone(), repeated]);
    }
    assert_eq!(wrap(repeated).unwrap_err(), "ValueTooLarge { pc: 3 }");

    let mut mixed = vec![Value::Number(0.); 99];
    mixed.push(Value::str(
        &"x".repeat(exact_plan::strings::MAX_STRING / 2 + 1),
    ));
    let shared = Value::list(mixed);
    assert_eq!(
        wrap(Value::list(vec![shared.clone(), shared])).unwrap_err(),
        "ValueTooLarge { pc: 3 }"
    );
}
