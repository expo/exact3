#![forbid(unsafe_code)]
//! Exercises every unchecked primitive U01..U13 across all seven `Core` modes
//! (`Safe`, `Regs`, `Fetch`, `Ptrs`, `Value`, `Object`, `All`), checking exact
//! parity with `Core::Safe` on answers, fuel cuts, charge, refusals, and
//! snapshot/restore/fork images.

use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_vm::{Core, Realm, VerifiedBytecode};
use exact_js_vm_api::{
    bytecode::{BytecodeArtifact, Constant, Function, HandlerRange, Op},
    CallOutcome, Failure, Host, HostArg, HostValue, JsRealm, Limits, RequestId, Shape, Value,
};

struct NoHost;
impl Host for NoHost {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected async host call")
    }
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        Err(format!("no host op {op}"))
    }
}

#[derive(Debug, PartialEq)]
struct RunTrace {
    outcome: String,
    fuel: u64,
    charge: usize,
    retired: bool,
    image: Option<Vec<u8>>,
}

fn compile_module(src: &str) -> VerifiedBytecode {
    compile_and_verify::<Realm>(src, Mode::Module, &Default::default())
        .unwrap()
        .1
}

fn run_once(code: &VerifiedBytecode, core: Core, call_fuel: u64, rounds: usize) -> RunTrace {
    let limits = Limits {
        call_fuel,
        ..Default::default()
    };
    let mut r = Realm::new(limits, Default::default()).with_core(core);
    r.load(code.clone()).unwrap();
    let init = r.start_call("__init__", &[], &[], &Shape::Unit, &mut NoHost);
    let mut out = String::new();
    match init {
        CallOutcome::Settled(Ok(Value::Unit)) => {
            for i in 0..rounds {
                match r.start_call(
                    "main",
                    &[Value::Number(i as f64)],
                    &[Shape::Number],
                    &Shape::String,
                    &mut NoHost,
                ) {
                    CallOutcome::Settled(Ok(v)) => {
                        out.push_str(v.text());
                        out.push('|');
                    }
                    CallOutcome::Settled(Err(e)) => {
                        out.push_str(&format!("ERR:{}|", r.failure_message(&e)));
                        break;
                    }
                    CallOutcome::Pending(_) => {
                        out.push_str("PENDING|");
                        break;
                    }
                }
            }
        }
        CallOutcome::Settled(Err(e)) => {
            out.push_str(&format!("INIT_ERR:{}", r.failure_message(&e)))
        }
        other => out.push_str(&format!("INIT_OTHER:{other:?}")),
    }
    let image = if !r.is_retired() {
        Some(Realm::encode_snapshot(&r.snapshot().unwrap()).bytes)
    } else {
        None
    };
    RunTrace {
        outcome: out,
        fuel: r.fuel_spent(),
        charge: r.charged_bytes(),
        retired: r.is_retired(),
        image,
    }
}

/// Exercises arithmetic, bitwise, boolean/non-boolean branches, constants,
/// globals, closures/upvalues/cells, inline+overflow object fields, instances,
/// prototypes, sibling prototypes, dictionary prototypes, remembered absences,
/// store hits, exceptions, and snapshot/fork copy-on-write across all 7 modes.
#[test]
fn all_cores_match_safe_across_all_primitives_and_cow_fork() {
    let src = r#"
let gCount = 10;
const DP = { d1: 100, d2: 200, d3: 300 };
delete DP.d1;
const baseProto = { inh: 7 };

class Box {
    constructor(v) {
        this.a = v;
        this.b = v + 1;
        this.c = v + 2;
        this.d = v + 3;
        this.e = v + 4;
        this.f = v + 5;
    }
    sum() {
        return this.a + this.b + this.c + this.d + this.e + this.f;
    }
}

function makeCounter(seed) {
    let cell = seed;
    const fixed = seed + 1;
    function bump() {
        cell = cell + 1;
    }
    return function (k) {
        if (k & 1) bump();
        return cell + fixed;
    };
}

const counter = makeCounter(3);
const box = new Box(2);
const dictChild = Object.create(DP);
dictChild.own = 5;

export function main(round) {
    let acc = 0;
    for (let i = 0; i < 6; i++) {
        const x = (i * 3 + round) - (i % 2);
        const y = (x & 7) | (i << 1) ^ (i >> 1);
        acc += y;
        if (!x || x === 0) acc += 1;
        if (x == null) acc += 99;
    }
    gCount = gCount + 1;
    box.a = box.a + 1;
    box.f = box.f + 2;
    const p = Object.create(baseProto);
    p.sib = 11;
    const child = Object.create(p);
    child.x = 1;
    let absent = child.missing;
    let dictHit = dictChild.d2 + dictChild.own;
    let cVal = counter(round);
    let caught = 0;
    try {
        if (round === 1) throw "boom";
        caught = 1;
    } catch (e) {
        caught = e === "boom" ? 2 : 3;
    }
    const arr = [10, 20, 30];
    const str = "hello" + String(round);
    return [
        acc,
        gCount,
        box.sum(),
        child.sib,
        child.inh,
        String(absent),
        dictHit,
        cVal,
        caught,
        arr[1],
        typeof box,
        str,
    ].join(",");
}
"#;
    let code = compile_module(src);
    let reference = run_once(&code, Core::Safe, 1_000_000, 4);
    assert!(reference.outcome.contains("object,hello3|"));

    for core in Core::ALL_MODES {
        let got = run_once(&code, core, 1_000_000, 4);
        assert_eq!(got, reference, "mismatch on {core:?}");
    }

    // Exercise Arc::make_mut copy-on-write on U13 (inline + overflow SetProp after snapshot/fork).
    let cow_run = |core: Core| {
        let mut live = Realm::new(Limits::default(), Default::default()).with_core(core);
        live.load(code.clone()).unwrap();
        assert_eq!(
            live.start_call("__init__", &[], &[], &Shape::Unit, &mut NoHost),
            CallOutcome::Settled(Ok(Value::Unit))
        );
        // Warm IC caches first.
        let r0 = live.start_call(
            "main",
            &[Value::Number(0.0)],
            &[Shape::Number],
            &Shape::String,
            &mut NoHost,
        );
        let snap = live.snapshot().unwrap();
        let encoded = Realm::encode_snapshot(&snap);
        // Mutate live realm via warm SetProp store_hit (inline `box.a` + overflow `box.f`).
        let r_live = live.start_call(
            "main",
            &[Value::Number(1.0)],
            &[Shape::Number],
            &Shape::String,
            &mut NoHost,
        );
        // Fork from pre-write snapshot and restore from encoded bytes: both must be unaffected.
        let mut forked = Realm::fork(&snap).unwrap().with_core(core);
        let r_fork = forked.start_call(
            "main",
            &[Value::Number(2.0)],
            &[Shape::Number],
            &Shape::String,
            &mut NoHost,
        );
        let mut restored = Realm::from_checkpoint(&encoded, Limits::default())
            .unwrap()
            .with_core(core);
        let r_rest = restored.start_call(
            "main",
            &[Value::Number(2.0)],
            &[Shape::Number],
            &Shape::String,
            &mut NoHost,
        );
        (
            format!("{r0:?}|{r_live:?}|{r_fork:?}|{r_rest:?}"),
            live.fuel_spent(),
            forked.fuel_spent(),
            restored.fuel_spent(),
            live.charged_bytes(),
            forked.charged_bytes(),
            Realm::encode_snapshot(&live.snapshot().unwrap()).bytes,
            Realm::encode_snapshot(&forked.snapshot().unwrap()).bytes,
        )
    };
    let ref_cow = cow_run(Core::Safe);
    for core in Core::ALL_MODES {
        assert_eq!(
            cow_run(core),
            ref_cow,
            "COW/fork/restore mismatch on {core:?}"
        );
    }
}

/// Tests wide-table fetch (U04 WIDE) and exception handler unwinds directly
/// via verified hand-assembled bytecode under every `Core` mode.
#[test]
fn wide_registers_and_handler_unwind_match_safe_across_all_cores() {
    let mut f = Function::new("main", 4120);
    f.emit_wide(Op::LoadConst, &[4105, 0]);
    f.emit_wide(Op::LoadInt, &[4106, 7]);
    f.emit_wide(Op::Add, &[4107, 4105, 4106]);
    let try_start = f.emit_wide(Op::Throw, &[4107]);
    let catch_pc = f.emit_wide(Op::LoadInt, &[4109, 100]);
    f.emit_wide(Op::Add, &[4110, 4108, 4109]);
    f.emit_wide(Op::Return, &[4110]);
    f.handlers.push(HandlerRange {
        start: try_start,
        end: catch_pc,
        handler_pc: catch_pc,
        catch_reg: 4108,
    });
    let mut artifact = BytecodeArtifact::new(vec![f]);
    artifact.constants.push(Constant::Number(35.0));
    let code = Realm::verify_bytecode(&artifact.encode()).unwrap();

    let run = |core: Core| {
        let mut r = Realm::new(Limits::default(), Default::default()).with_core(core);
        r.load(code.clone()).unwrap();
        let ans = r.start_call("main", &[], &[], &Shape::Number, &mut NoHost);
        (ans, r.fuel_spent(), r.charged_bytes())
    };
    let expected = run(Core::Safe);
    assert_eq!(expected.0, CallOutcome::Settled(Ok(Value::Number(142.0))));
    for core in Core::ALL_MODES {
        assert_eq!(run(core), expected, "wide/handler mismatch on {core:?}");
    }
}

/// Tests every single fuel cut from 0 up to completion across all 7 `Core` modes.
#[test]
fn every_fuel_cut_matches_safe_across_all_cores() {
    let src = r#"
const o = { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6 };
export function main(k) {
    let s = 0;
    for (let i = 0; i < 4; i++) {
        o.a = o.a + i;
        o.f = o.f + 1;
        s += o.a + o.f + (i & 1);
    }
    return String(s + k);
}
"#;
    let code = compile_module(src);
    let full = run_once(&code, Core::Safe, 100_000, 2);
    assert!(!full.retired);
    // Measure exact warm-up costs so the warm snapshot records exact limits,
    // allowing `from_checkpoint` to grant any exact budget `fuel` via `task_fuel`.
    let (init_cost, warm_cost, call_cost) = {
        let mut r = Realm::new(Limits::default(), Default::default()).with_core(Core::Safe);
        r.load(code.clone()).unwrap();
        assert_eq!(
            r.start_call("__init__", &[], &[], &Shape::Unit, &mut NoHost),
            CallOutcome::Settled(Ok(Value::Unit))
        );
        let c0 = r.fuel_spent();
        assert_eq!(
            r.start_call(
                "main",
                &[Value::Number(0.0)],
                &[Shape::Number],
                &Shape::String,
                &mut NoHost,
            ),
            CallOutcome::Settled(Ok(Value::str("50")))
        );
        let c1 = r.fuel_spent() - c0;
        let out = r.start_call(
            "main",
            &[Value::Number(1.0)],
            &[Shape::Number],
            &Shape::String,
            &mut NoHost,
        );
        assert!(matches!(out, CallOutcome::Settled(Ok(_))));
        let c2 = r.fuel_spent() - c0 - c1;
        (c0, c1, c2)
    };
    let warm_total = init_cost + warm_cost;
    let min_call_limit = init_cost.max(warm_cost);
    assert!(call_cost > 20 && call_cost < 400, "call_cost={call_cost}");

    // Build warm snapshot per core (ICs, turn strings, store hits all active).
    let build_warm = |core: Core| {
        let mut r = Realm::new(
            Limits {
                call_fuel: min_call_limit,
                task_fuel: warm_total,
                ..Default::default()
            },
            Default::default(),
        )
        .with_core(core);
        r.load(code.clone()).unwrap();
        assert_eq!(
            r.start_call("__init__", &[], &[], &Shape::Unit, &mut NoHost),
            CallOutcome::Settled(Ok(Value::Unit))
        );
        assert_eq!(
            r.start_call(
                "main",
                &[Value::Number(0.0)],
                &[Shape::Number],
                &Shape::String,
                &mut NoHost,
            ),
            CallOutcome::Settled(Ok(Value::str("50")))
        );
        Realm::encode_snapshot(&r.snapshot().unwrap())
    };
    let warm_safe = build_warm(Core::Safe);
    for core in Core::ALL_MODES {
        assert_eq!(build_warm(core).bytes, warm_safe.bytes);
    }

    let warm_budget = |core: Core, fuel: u64| {
        let mut cut = Realm::from_checkpoint(
            &warm_safe,
            Limits {
                call_fuel: min_call_limit + fuel,
                task_fuel: warm_total + fuel,
                ..Default::default()
            },
        )
        .unwrap()
        .with_core(core);
        let out = cut.start_call(
            "main",
            &[Value::Number(1.0)],
            &[Shape::Number],
            &Shape::String,
            &mut NoHost,
        );
        let msg = match &out {
            CallOutcome::Settled(Err(e)) => cut.failure_message(e),
            other => format!("{other:?}"),
        };
        (
            msg,
            cut.fuel_spent(),
            cut.charged_bytes(),
            cut.is_retired(),
            (!cut.is_retired()).then(|| Realm::encode_snapshot(&cut.snapshot().unwrap()).bytes),
        )
    };
    for fuel in 0..=call_cost + 2 {
        let expected = warm_budget(Core::Safe, fuel);
        for core in Core::ALL_MODES {
            if core == Core::Safe {
                continue;
            }
            assert_eq!(
                warm_budget(core, fuel),
                expected,
                "fuel cut {fuel} differed on {core:?}"
            );
        }
    }
}

/// Verifies reserved-global store refusal (`ReservedGlobal`) matches `Core::Safe`
/// across all modes (ensuring `StoreGlobal` fast path never bypasses reserved check).
#[test]
fn reserved_global_refusal_matches_safe_across_all_cores() {
    let mut init = Function::new("__init__", 2);
    init.emit(Op::LoadInt, &[0, 1]);
    init.emit(Op::StoreGlobal, &[2, 0]);
    init.emit(Op::LoadUndef, &[1]);
    init.emit(Op::Return, &[1]);
    let mut artifact = BytecodeArtifact::new(vec![init]);
    artifact.globals = 5;
    let code = Realm::verify_bytecode(&artifact.encode()).unwrap();

    let run = |core: Core| {
        let mut r = Realm::new(Limits::default(), Default::default()).with_core(core);
        r.load(code.clone()).unwrap();
        let out = r.start_call("__init__", &[], &[], &Shape::Unit, &mut NoHost);
        let refusal = match out {
            CallOutcome::Settled(Err(Failure::Refused(ref r))) => r.code.clone(),
            other => panic!("expected refusal, got {other:?}"),
        };
        (refusal, r.fuel_spent(), r.charged_bytes(), r.is_retired())
    };
    let expected = run(Core::Safe);
    assert_eq!(expected.0, "ReservedGlobal");
    assert!(expected.3);
    for core in Core::ALL_MODES {
        assert_eq!(run(core), expected, "refusal mismatch on {core:?}");
    }
}
