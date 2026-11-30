#![forbid(unsafe_code)]
//! Call-focused differential suite comparing the raw core (`Core::All` and
//! individual modes) against the safe reference (`Core::Safe`) on:
//! 1. Generated programs mixing calls of every kind (0/1/3/8/11 args, missing
//!    and extra args, methods, closures with upvalues and mutable cells,
//!    constructors including derived `super`, `try`/`catch`/`finally` returns,
//!    multi-frame throws, generators, rest/`arguments`, bound/apply/spread,
//!    `typeof`, and recursion).
//! 2. Recursion to the exact 10,000-frame stack limit and one frame past it.
//! 3. Snapshot, restore, and fork taken mid-callee (via generator suspension
//!    and nested `async`/`await` suspension).
//! 4. Exhaustive fuel-cut sweeps and heap-limit sweeps comparing answer, fuel,
//!    charge, refusal, image, and every live frame's `(func, pc, argc, dest,
//!    regs)` at the cut.
//! 5. Seeded call defects verified red (`FramePcOffByOne`,
//!    `ChargeAfterRefusal`, `StaleCallArgument`).

use exact_js_compile::compile_artifact;
use exact_js_conformance::LocalHost;
use exact_js_syntax::{parse, Mode};
use exact_js_vm::{verify_with_units, Core, CutFrame, Realm, VerifiedBytecode};
use exact_js_vm_api::{
    bytecode::{BytecodeArtifact, Function, Op},
    CallOutcome, JsRealm, Limits, SessionInputs, Shape, Value,
};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn pick(&mut self, n: usize) -> usize {
        (self.next() as usize) % n
    }
}

fn compile_module(src: &str) -> (u32, VerifiedBytecode) {
    let m = parse(src, Mode::Module, &Default::default()).unwrap();
    let a = compile_artifact(&m).unwrap();
    let units = a.required_units;
    let code = verify_with_units(&a.encode(), units).unwrap();
    (units, code)
}

#[derive(Debug, PartialEq, Eq)]
struct CutObservation {
    outcome: String,
    fuel: u64,
    charge: usize,
    retired: bool,
    image: Option<Vec<u8>>,
    frames: Vec<CutFrame>,
}

fn format_outcome(r: &Realm, out: &CallOutcome) -> String {
    match out {
        CallOutcome::Settled(Ok(v)) => format!("OK:{v:?}"),
        CallOutcome::Settled(Err(e)) => format!("ERR:{}", r.failure_message(e)),
        CallOutcome::Pending(id) => format!("PENDING:{}", id.0),
    }
}

fn generate_call_program(rng: &mut Rng, id: usize) -> String {
    let mut s = String::new();
    s.push_str(
        r#"
let gLog = 0;
function f0() { return 7; }
function f1(a) { return (a === undefined ? 100 : a) + 1; }
function f3(a, b, c) {
    return (a === undefined ? 10 : a) + (b === undefined ? 20 : b) + (c === undefined ? 30 : c);
}
function f8(a, b, c, d, e, g, h, j) {
    return (a || 0) + (b || 0) + (c || 0) + (d || 0) + (e || 0) + (g || 0) + (h || 0) + (j === undefined ? 50 : j);
}
function f11(a,b,c,d,e,f,g,h,i,j,k) { return a + f + (k === undefined ? 99 : k); }
function fRest(a, ...rest) { let t = a; for (let i = 0; i < rest.length; i++) t += rest[i]; return t; }
function fArgs(a, b) { a = 9; return arguments.length * 10 + (arguments[0] || 0) + (arguments[1] || 0) + a; }
function makeClos(seed) {
    let cell = seed;
    const imm = seed * 3 + 1;
    function bump(d) { cell += d; return cell; }
    return function (x) { return bump(x) + imm + cell; };
}
class Base {
    tag = 5;
    constructor(v) { this.v = v; }
    m(k) { return this.v + this.tag + k; }
}
class Sub extends Base {
    extra = 2;
    constructor(v, w) { super(v); this.w = w; }
    m(k) { return super.m(k) + this.w + this.extra; }
}
function RetObj(v) { this.v = v; if (v & 1) return { v: v + 100 }; }
function tryRet(x) { try { return x + 3; } catch (e) { return -1; } }
function tryFin(x) { try { return x + 4; } finally { gLog += 1; } }
function deepThrow(n, boom) {
    try {
        if (n === 0) { if (boom) throw new TypeError("deep:" + boom); return 11; }
        return 1 + deepThrow(n - 1, boom);
    } finally { gLog += 1; }
}
function rec(n) { return n <= 0 ? 1 : 1 + rec(n - 1); }
function* innerGen(x) { let acc = x; yield acc; acc += 5; yield acc; return acc + 1; }
function* outerGen(x) { const r = yield* innerGen(x); return r + 2; }
const clos = makeClos(4);
const bFn = f3.bind(null, 2);
const baseObj = new Base(3);
const subObj = new Sub(3, 6);
const plain = { k: 8, m(a, b) { return this.k + a + (b === undefined ? 40 : b); } };
const pxFn = new Proxy(function(x) { return x + 2; }, {});
"#,
    );
    s.push_str("export function run(round) {\n  let acc = round;\n");
    let steps = 5 + rng.pick(6);
    for _ in 0..steps {
        match rng.pick(12) {
            0 => s.push_str("  acc += f0() + f1(round) + f1();\n"),
            1 => s.push_str("  acc += f8(1,2,3,4,5,6,7,round) + f3(round) + f3(1,2,3,4,5);\n"),
            2 => s.push_str("  acc += f11(1,2,3,4,5,6,7,8,9,10,round) + f11(1,2,3,4,5,6);\n"),
            3 => s.push_str("  acc += plain.m(round, 2) + plain.m(round) + baseObj.m(round) + subObj.m(round);\n"),
            4 => s.push_str("  acc += clos(round + 1) + fRest(round, 1, 2, 3) + fArgs(round, 4);\n"),
            5 => s.push_str("  acc += new Base(round).m(1) + new Sub(round, 2).m(1) + new RetObj(round).v;\n"),
            6 => s.push_str("  acc += tryRet(round) + tryFin(round);\n"),
            7 => s.push_str("  try { acc += deepThrow(4, round & 1); } catch (e) { acc += e.message.length; }\n"),
            8 => s.push_str("  acc += rec(6 + (round & 3));\n"),
            9 => s.push_str("  { const it = outerGen(round); let r; while (!(r = it.next()).done) acc += r.value; acc += r.value; }\n"),
            10 => s.push_str("  acc += bFn(round, 5) + f3.call(null, 1, round, 3) + f3.apply(null, [1, 2, round]) + f3(...[round, 2, 3]);\n"),
            _ => s.push_str("  for (const x of [undefined, null, true, round, 's', plain, f0, pxFn]) { acc += (typeof x).length; if (typeof x === 'function') acc += 1; }\n"),
        }
    }
    s.push_str(&format!("  return 'p{id}:' + acc + ':' + gLog;\n}}\n"));
    s
}

fn run_lifecycle_snapshot_fork_restore(code: &VerifiedBytecode, core: Core) -> Vec<u8> {
    let mut host = LocalHost;
    let limits = Limits {
        call_fuel: 5_000_000,
        ..Default::default()
    };
    let mut r = Realm::new(limits, Default::default()).with_core(core);
    r.load(code.clone()).unwrap();
    assert_eq!(
        r.start_call("__init__", &[], &[], &Shape::Unit, &mut host),
        CallOutcome::Settled(Ok(Value::Unit))
    );
    let r0 = r.start_call(
        "run",
        &[Value::Number(0.0)],
        &[Shape::Number],
        &Shape::String,
        &mut host,
    );
    let snap = r.snapshot().unwrap();
    let encoded = Realm::encode_snapshot(&snap);
    let r1 = r.start_call(
        "run",
        &[Value::Number(1.0)],
        &[Shape::Number],
        &Shape::String,
        &mut host,
    );
    let mut forked = Realm::fork(&snap).unwrap().with_core(core);
    let rf = forked.start_call(
        "run",
        &[Value::Number(1.0)],
        &[Shape::Number],
        &Shape::String,
        &mut host,
    );
    let mut restored = Realm::from_checkpoint(&encoded, limits)
        .unwrap()
        .with_core(core);
    let rr = restored.start_call(
        "run",
        &[Value::Number(1.0)],
        &[Shape::Number],
        &Shape::String,
        &mut host,
    );
    let mut digest = format!(
        "{r0:?}|{r1:?}|{rf:?}|{rr:?}|f={},{},{}|c={},{},{}|",
        r.fuel_spent(),
        forked.fuel_spent(),
        restored.fuel_spent(),
        r.charged_bytes(),
        forked.charged_bytes(),
        restored.charged_bytes(),
    )
    .into_bytes();
    digest.extend(&encoded.bytes);
    digest.extend(&Realm::encode_snapshot(&r.snapshot().unwrap()).bytes);
    digest.extend(&Realm::encode_snapshot(&forked.snapshot().unwrap()).bytes);
    digest.extend(&Realm::encode_snapshot(&restored.snapshot().unwrap()).bytes);
    digest
}

#[test]
fn generated_call_programs_match_safe_live_snapshot_restore_and_fork() {
    let mut rng = Rng(0xca11_5eed_1189_u64);
    let count = if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
        12
    } else {
        48
    };
    for id in 0..count {
        let src = generate_call_program(&mut rng, id);
        let (_, code) = compile_module(&src);
        let expected = run_lifecycle_snapshot_fork_restore(&code, Core::Safe);
        let got = run_lifecycle_snapshot_fork_restore(&code, Core::All);
        assert_eq!(
            got, expected,
            "call program #{id} differed on Core::All:\n{src}"
        );
        if id % 6 == 0 {
            for core in [
                Core::Regs,
                Core::Fetch,
                Core::Ptrs,
                Core::Value,
                Core::Object,
            ] {
                assert_eq!(
                    run_lifecycle_snapshot_fork_restore(&code, core),
                    expected,
                    "call program #{id} differed on {core:?}"
                );
            }
        }
    }
}

#[test]
fn recursion_at_stack_limit_and_one_past_matches_safe() {
    let gc_stress = std::env::var_os("EXACT_JS_GC_STRESS").is_some();
    // `start_call` enters `main` (depth 1) via a CallExport wrapper (depth 2).
    // Test exact depth 10,000 and 10,001 (one past) normally; under GC_STRESS
    // every frame push triggers a full mark-sweep GC (O(depth^2)), so test 120.
    let (ok_depth, fail_depth) = if gc_stress { (120, 121) } else { (9996, 9997) };
    let src = format!(
        r#"
let unwound = 0;
function rWin(k) {{ return k === 0 ? 1 : 1 + rWin(k - 1); }}
function rTry(k) {{ try {{ return k === 0 ? 1 : 1 + rTry(k - 1); }} finally {{ unwound += 1; }} }}
function rArgs(k) {{ return k === 0 ? arguments.length : 1 + rArgs(k - 1); }}
function probe(fn, start) {{
    let ok = 0;
    let err = "";
    try {{ ok = fn(start); }} catch (e) {{ err = e.constructor.name + ":" + e.message; }}
    return ok + "|" + err;
}}
export function run(kind) {{
    unwound = 0;
    const fn = kind === 0 ? rWin : kind === 1 ? rTry : rArgs;
    // Exact boundary: main(1) + export wrapper(1) + probe(1) + fn(9996..0 = 9997) = 10,000!
    const atLimit = probe(fn, {ok_depth});
    const onePast = probe(fn, {fail_depth});
    return atLimit + "/" + onePast + "/" + unwound;
}}
"#
    );
    let (_, code) = compile_module(&src);
    let run = |core: Core| {
        let mut host = LocalHost;
        let limits = Limits {
            call_fuel: 200_000_000,
            heap_bytes: 32 << 20,
            ..Default::default()
        };
        let mut r = Realm::new(limits, Default::default()).with_core(core);
        r.load(code.clone()).unwrap();
        assert_eq!(
            r.start_call("__init__", &[], &[], &Shape::Unit, &mut host),
            CallOutcome::Settled(Ok(Value::Unit))
        );
        let mut outs = Vec::new();
        for kind in 0..3 {
            let out = r.start_call(
                "run",
                &[Value::Number(kind as f64)],
                &[Shape::Number],
                &Shape::String,
                &mut host,
            );
            outs.push(format_outcome(&r, &out));
        }
        (
            outs,
            r.fuel_spent(),
            r.charged_bytes(),
            Realm::encode_snapshot(&r.snapshot().unwrap()).bytes,
        )
    };
    let expected = run(Core::Safe);
    if !gc_stress {
        // Confirm the exact boundary was hit (9996 succeeds, 9997 throws RangeError)!
        for (k, o) in expected.0.iter().enumerate() {
            assert!(
                o.contains("9997|/") && o.contains("0|RangeError:call stack depth"),
                "kind {k} did not hit exact 10,000 / 10,001 boundary: {o}"
            );
        }
    }
    assert_eq!(
        run(Core::All),
        expected,
        "stack-limit recursion differed on Core::All"
    );
}

#[test]
fn snapshot_restore_and_fork_inside_callee_matches_safe() {
    // Part A: Generator suspended 3 frames deep (with yield*, captured mutable cell,
    // and open try/finally) -> snapshot, fork, checkpoint restore, then resume with
    // next / throw / return.
    let gen_src = r#"
let finLog = "";
function makeGen(seed) {
    let cell = seed;
    function* leaf(a, b) {
        const local = a + b + cell;
        try {
            const got = yield local;
            cell += got;
            return local + cell;
        } catch (e) {
            finLog += "C:" + e;
            return -local;
        } finally {
            finLog += "F";
        }
    }
    function* mid(x) {
        const prefix = x * 2;
        const inner = yield* leaf(prefix, 3);
        return prefix + inner + cell;
    }
    return mid(seed);
}
const g = makeGen(5);
export function park() { const r = g.next(); return r.done + ":" + r.value + ":" + finLog; }
export function resumeNext() { const r = g.next(11); return r.done + ":" + r.value + ":" + finLog; }
export function resumeThrow() { const r = g.throw("boom"); return r.done + ":" + r.value + ":" + finLog; }
export function resumeReturn() { const r = g.return(77); return r.done + ":" + r.value + ":" + finLog; }
"#;
    let (_, gen_code) = compile_module(gen_src);
    let run_gen = |core: Core| {
        let mut host = LocalHost;
        let limits = Limits::default();
        let mut r = Realm::new(limits, Default::default()).with_core(core);
        r.load(gen_code.clone()).unwrap();
        r.start_call("__init__", &[], &[], &Shape::Unit, &mut host);
        let out_parked = r.start_call("park", &[], &[], &Shape::String, &mut host);
        let parked = format_outcome(&r, &out_parked);
        let snap = r.snapshot().unwrap();
        let encoded = Realm::encode_snapshot(&snap);
        let mut fork_throw = Realm::fork(&snap).unwrap().with_core(core);
        let mut rest_ret = Realm::from_checkpoint(&encoded, limits)
            .unwrap()
            .with_core(core);
        let mut rest_next = Realm::from_checkpoint(&encoded, limits)
            .unwrap()
            .with_core(core);

        let out_a = r.start_call("resumeNext", &[], &[], &Shape::String, &mut host);
        let a = format_outcome(&r, &out_a);
        let out_b = rest_next.start_call("resumeNext", &[], &[], &Shape::String, &mut host);
        let b = format_outcome(&rest_next, &out_b);
        assert_eq!(a, b);
        let out_c = fork_throw.start_call("resumeThrow", &[], &[], &Shape::String, &mut host);
        let c = format_outcome(&fork_throw, &out_c);
        let out_d = rest_ret.start_call("resumeReturn", &[], &[], &Shape::String, &mut host);
        let d = format_outcome(&rest_ret, &out_d);
        (
            (parked, a, c, d),
            (
                r.fuel_spent(),
                fork_throw.fuel_spent(),
                rest_ret.fuel_spent(),
            ),
            (
                r.charged_bytes(),
                fork_throw.charged_bytes(),
                rest_ret.charged_bytes(),
            ),
            (
                encoded.bytes,
                Realm::encode_snapshot(&r.snapshot().unwrap()).bytes,
                Realm::encode_snapshot(&fork_throw.snapshot().unwrap()).bytes,
                Realm::encode_snapshot(&rest_ret.snapshot().unwrap()).bytes,
            ),
        )
    };
    assert_eq!(
        run_gen(Core::All),
        run_gen(Core::Safe),
        "mid-callee generator snapshot/fork/restore differed"
    );

    // Part B: Async call chain suspended 5 frames deep awaiting a pending Promise ->
    // snapshot, fork, checkpoint restore, settle and drain microtasks.
    let async_src = r#"
let release;
const gate = new Promise(resolve => { release = resolve; });
async function chain(n, acc) {
    let cell = acc + n;
    const bump = () => { cell += 1; return cell; };
    if (n === 0) {
        const v = await gate;
        return bump() + v;
    }
    const sub = await chain(n - 1, cell);
    return sub + bump();
}
export async function launch() { return await chain(5, 2); }
export function settle() { release(10); return 1; }
"#;
    let (_, async_code) = compile_module(async_src);
    let run_async = |core: Core| {
        let mut host = LocalHost;
        let limits = Limits::default();
        let mut r = Realm::new(limits, Default::default()).with_core(core);
        r.load(async_code.clone()).unwrap();
        r.start_call("__init__", &[], &[], &Shape::Unit, &mut host);
        let CallOutcome::Pending(cid) = r.start_call("launch", &[], &[], &Shape::Number, &mut host)
        else {
            panic!("expected pending async callee")
        };
        let snap = r.snapshot().unwrap();
        let encoded = Realm::encode_snapshot(&snap);
        let mut forked = Realm::fork(&snap).unwrap().with_core(core);
        let mut restored = Realm::from_checkpoint(&encoded, limits)
            .unwrap()
            .with_core(core);
        let mut settled = Vec::new();
        for realm in [&mut r, &mut forked, &mut restored] {
            let out_s = realm.start_call("settle", &[], &[], &Shape::Number, &mut host);
            let s = format_outcome(realm, &out_s);
            let turn = realm.step_task(&mut host);
            assert!(turn.failed.is_none());
            let ans = turn
                .settled
                .iter()
                .find(|(id, _)| *id == cid)
                .unwrap()
                .1
                .clone();
            settled.push((
                s,
                format!("{ans:?}"),
                realm.fuel_spent(),
                realm.charged_bytes(),
                Realm::encode_snapshot(&realm.snapshot().unwrap()).bytes,
            ));
        }
        assert_eq!(settled[0], settled[1]);
        assert_eq!(settled[0], settled[2]);
        (encoded.bytes, settled.pop().unwrap())
    };
    assert_eq!(
        run_async(Core::All),
        run_async(Core::Safe),
        "mid-callee async snapshot/fork/restore differed"
    );
}

fn build_wide_callee_module() -> VerifiedBytecode {
    // Function 0: main() calls wide_callee(7, 9) via windowed CallMethod.
    // Function 1: wide_callee has 4120 registers (frame fuel = 4120 / 4096 = 1!).
    let mut main = Function::new("main", 6);
    main.emit(Op::NewClosure, &[0, 1, 0, 0]);
    main.emit(Op::LoadUndef, &[1]); // receiver
    main.emit(Op::LoadInt, &[2, 7]);
    main.emit(Op::LoadInt, &[3, 9]);
    main.emit(Op::CallMethod, &[4, 0, 1, 2, 2]);
    main.emit(Op::Return, &[4]);

    let mut wide = Function::new("", 4120);
    wide.emit(Op::Add, &[3, 1, 2]);
    wide.emit_wide(Op::LoadInt, &[4110, 100]);
    wide.emit_wide(Op::Add, &[4111, 3, 4110]);
    wide.emit_wide(Op::Return, &[4111]);

    let artifact = BytecodeArtifact::new(vec![main, wide]);
    Realm::verify_bytecode(&artifact.encode()).unwrap()
}

fn sweep_fuel_and_frames(
    code: &VerifiedBytecode,
    has_init: bool,
    arg: Option<f64>,
    answer_shape: &Shape,
    #[cfg(debug_assertions)] seed_all: Option<exact_js_vm::Seed>,
) -> Vec<String> {
    let mut host = LocalHost;
    let (args, shapes): (Vec<Value>, Vec<Shape>) = match arg {
        Some(v) => (vec![Value::Number(v)], vec![Shape::Number]),
        None => (vec![], vec![]),
    };
    let mut probe = Realm::new(Limits::default(), Default::default()).with_core(Core::Safe);
    probe.load(code.clone()).unwrap();
    if has_init {
        let init_out = probe.start_call("__init__", &[], &[], &Shape::Unit, &mut host);
        assert!(
            matches!(init_out, CallOutcome::Settled(Ok(_))),
            "__init__ failed: {init_out:?}"
        );
    }
    let base_snap = Realm::encode_snapshot(&probe.snapshot().unwrap());
    let before = probe.fuel_spent();
    let out = probe.start_call("run", &args, &shapes, answer_shape, &mut host);
    assert!(
        matches!(out, CallOutcome::Settled(Ok(_))),
        "full run failed: {out:?}"
    );
    let cost = probe.fuel_spent() - before;

    let mut observe = |core: Core, fuel: u64, apply_seed: bool| -> CutObservation {
        let mut r = probe
            .restore_in_session(
                &base_snap,
                Limits {
                    call_fuel: fuel,
                    ..Default::default()
                },
                Some(SessionInputs::default()),
            )
            .unwrap()
            .with_core(core);
        r.enable_cut_trace();
        #[cfg(debug_assertions)]
        if apply_seed {
            if let Some(seed) = seed_all {
                r.seed(seed);
            }
        }
        #[cfg(not(debug_assertions))]
        let _ = apply_seed;
        let out = r.start_call("run", &args, &shapes, answer_shape, &mut host);
        CutObservation {
            outcome: format_outcome(&r, &out),
            fuel: r.fuel_spent(),
            charge: r.charged_bytes(),
            retired: r.is_retired(),
            image: (!r.is_retired()).then(|| Realm::encode_snapshot(&r.snapshot().unwrap()).bytes),
            frames: r.cut_frames().to_vec(),
        }
    };

    let gc_stress = std::env::var_os("EXACT_JS_GC_STRESS").is_some();
    let mut diffs = Vec::new();
    let mut fuel_cuts = 0usize;
    let mut ok_runs = 0usize;
    let mut max_depth = 0usize;
    let mut checked = 0usize;
    for fuel in 0..=cost + 2 {
        if gc_stress && fuel > 16 && fuel + 16 < cost && fuel % 11 != 0 {
            continue;
        }
        checked += 1;
        let safe = observe(Core::Safe, fuel, false);
        let raw = observe(Core::All, fuel, true);
        if safe.outcome.contains("limit: call_fuel") {
            fuel_cuts += 1;
            max_depth = max_depth.max(safe.frames.len());
        } else if safe.outcome.starts_with("OK:") {
            ok_runs += 1;
        }
        if raw != safe {
            diffs.push(format!(
                "fuel cut {fuel}/{cost}: raw(out={}, fuel={}, charge={}, frames={:?}) vs safe(out={}, fuel={}, charge={}, frames={:?})",
                raw.outcome, raw.fuel, raw.charge, raw.frames,
                safe.outcome, safe.fuel, safe.charge, safe.frames,
            ));
            if diffs.len() >= 4 {
                break;
            }
        }
    }
    if diffs.is_empty() {
        assert!(
            fuel_cuts >= checked / 2 && ok_runs > 0 && max_depth >= 2,
            "fuel sweep did not exercise nested cuts (cost={cost}, checked={checked}, cuts={fuel_cuts}, ok={ok_runs}, max_depth={max_depth})"
        );
    }
    diffs
}

fn sweep_heap_and_frames(
    code: &VerifiedBytecode,
    has_init: bool,
    entry: &str,
    step_bytes: usize,
    #[cfg(debug_assertions)] seed_all: Option<exact_js_vm::Seed>,
) -> (usize, Vec<String>) {
    let mut host = LocalHost;
    // Measure base charge after load (+ init) and peak charge on a generous heap.
    let mut probe = Realm::new(Limits::default(), Default::default()).with_core(Core::Safe);
    probe.load(code.clone()).unwrap();
    if has_init {
        probe.start_call("__init__", &[], &[], &Shape::Unit, &mut host);
    }
    let snap = Realm::encode_snapshot(&probe.snapshot().unwrap());
    let base_charge = probe.charged_bytes();
    let ok = probe.start_call(entry, &[], &[], &Shape::Number, &mut host);
    assert!(
        matches!(ok, CallOutcome::Settled(Ok(_))),
        "heap probe failed: {ok:?}"
    );
    let end_charge = probe.charged_bytes();
    // Sweep from base_charge to well past max stack + record growth.
    let span = (end_charge.saturating_sub(base_charge)).max(80_000) + 4096;

    let mut observe = |core: Core, heap_bytes: usize, apply_seed: bool| -> CutObservation {
        let limits = Limits {
            heap_bytes,
            ..Default::default()
        };
        let mut r = match Realm::from_checkpoint(&snap, limits) {
            Ok(r) => r.with_core(core),
            Err(e) => {
                return CutObservation {
                    outcome: format!("LOAD_ERR:{e:?}"),
                    fuel: 0,
                    charge: 0,
                    retired: true,
                    image: None,
                    frames: vec![],
                }
            }
        };
        r.enable_cut_trace();
        #[cfg(debug_assertions)]
        if apply_seed {
            if let Some(seed) = seed_all {
                r.seed(seed);
            }
        }
        #[cfg(not(debug_assertions))]
        let _ = apply_seed;
        let out = r.start_call(entry, &[], &[], &Shape::Number, &mut host);
        CutObservation {
            outcome: format_outcome(&r, &out),
            fuel: r.fuel_spent(),
            charge: r.charged_bytes(),
            retired: r.is_retired(),
            image: (!r.is_retired()).then(|| Realm::encode_snapshot(&r.snapshot().unwrap()).bytes),
            frames: r.cut_frames().to_vec(),
        }
    };

    let mut oom_hits = 0usize;
    let mut ok_hits = 0usize;
    let mut diffs = Vec::new();
    let mut limit = base_charge;
    let stop = base_charge + span;
    while limit <= stop {
        let safe = observe(Core::Safe, limit, false);
        let raw = observe(Core::All, limit, true);
        if safe.outcome.contains("limit: heap_bytes") {
            oom_hits += 1;
        } else if safe.outcome.starts_with("OK:") {
            ok_hits += 1;
        }
        if raw != safe {
            diffs.push(format!(
                "heap limit {limit} (+{}): raw ({}, fuel={}, charge={}, frames={}) vs safe ({}, fuel={}, charge={}, frames={})",
                limit - base_charge,
                raw.outcome, raw.fuel, raw.charge, raw.frames.len(),
                safe.outcome, safe.fuel, safe.charge, safe.frames.len(),
            ));
            if diffs.len() >= 4 {
                break;
            }
        }
        if oom_hits > 0 && ok_hits >= 4 {
            break;
        }
        limit += step_bytes;
    }
    if diffs.is_empty() {
        assert!(
            ok_hits > 0,
            "heap sweep never reached a passing limit (base={base_charge}, stop={stop})"
        );
    }
    (oom_hits, diffs)
}

const FUEL_CALL_CASES: &[&str] = &[
    // Case 0: 0/1/3/8 args, missing args right after 8-arg call, method with warmed SetProp, closure + cell, typeof
    r#"
export function run(round) {
    function f0() { return 1; }
    function f1(a) { return a === undefined ? 9 : a; }
    function f3(a, b, c) { return (a || 0) + (b || 0) + (c === undefined ? 7 : c); }
    function f8(a, b, c, d, e, g, h, j) { return a + d + j; }
    function mk(x) { let c = x; return (d) => { c += d; return c + x; }; }
    const cl = mk(2);
    const o = { a: 1, b: 2, c: 3, d: 4, e: 5, k: 6, m(x) { this.a = this.a + 1; return this.a + x; } };
    let s = 0;
    for (let i = 0; i < 2; i++) {
        s += f0() + f8(1, 2, 3, 4, 5, 6, 7, 8) + f3(round + i) + f1() + o.m(round + i) + cl(1);
        s += (typeof o === "object" ? 1 : 0) + (typeof cl === "function" ? 2 : 0) + (typeof round === "number" ? 4 : 0);
    }
    return String(s);
}
"#,
    // Case 1: constructors (base + derived super), try/catch/finally, multi-frame throw
    r#"
export function run(round) {
    let fin = 0;
    class A { constructor(x) { this.x = x; } }
    class B extends A { constructor(x, y) { super(x); this.y = y; } sum() { return this.x + this.y; } }
    function deep(n) { try { if (n === 0) throw "boom"; return deep(n - 1); } finally { fin += 1; } }
    function tryRet(x) { try { return x + 2; } catch (e) { return 0; } }
    let s = new B(round, 3).sum() + tryRet(round);
    try { deep(3); } catch (e) { s += e.length + fin; }
    return String(s);
}
"#,
    // Case 2: recursion + generator yield/resume inside callee + arguments/rest
    r#"
export function run(round) {
    function rec(n) { return n === 0 ? 1 : 1 + rec(n - 1); }
    function restSum(a, ...r) { let t = a; for (let i = 0; i < r.length; i++) t += r[i]; return t; }
    function* g(x) { let v = x + 1; yield v; return v + 2; }
    const it = g(round);
    return String(rec(5) + restSum(1, 2, 3) + it.next().value + it.next().value);
}
"#,
];

#[test]
fn every_fuel_cut_with_live_frames_and_registers_matches_safe() {
    for (idx, src) in FUEL_CALL_CASES.iter().enumerate() {
        let (_, code) = compile_module(src);
        let diffs = sweep_fuel_and_frames(
            &code,
            true,
            Some(1.0),
            &Shape::String,
            #[cfg(debug_assertions)]
            None,
        );
        assert!(
            diffs.is_empty(),
            "fuel cut case {idx} differed:\n{}",
            diffs.join("\n")
        );
    }
    // Also sweep every fuel cut on the 4120-register wide callee (non-zero frame fuel debit).
    let mut main = Function::new("run", 6);
    main.emit(Op::NewClosure, &[0, 1, 0, 0]);
    main.emit(Op::LoadUndef, &[1]);
    main.emit(Op::LoadInt, &[2, 7]);
    main.emit(Op::LoadInt, &[3, 9]);
    main.emit(Op::CallMethod, &[4, 0, 1, 2, 2]);
    main.emit(Op::Return, &[4]);
    let mut wide = Function::new("", 4120);
    wide.emit(Op::Add, &[3, 1, 2]);
    wide.emit_wide(Op::LoadInt, &[4110, 100]);
    wide.emit_wide(Op::Add, &[4111, 3, 4110]);
    wide.emit_wide(Op::Return, &[4111]);
    let wide_code =
        Realm::verify_bytecode(&BytecodeArtifact::new(vec![main, wide]).encode()).unwrap();
    let diffs = sweep_fuel_and_frames(
        &wide_code,
        false,
        None,
        &Shape::Number,
        #[cfg(debug_assertions)]
        None,
    );
    assert!(
        diffs.is_empty(),
        "wide callee fuel cut differed:\n{}",
        diffs.join("\n")
    );
}

#[test]
fn every_heap_limit_with_live_frames_and_registers_matches_safe() {
    // 1) Multi-frame call + recursion + constructor + closure + retained allocations
    // so live heap genuinely grows well past base_charge even after GC frees bootstrap dead data.
    let src = r#"
class Pair { constructor(a, b, tail) { this.a = a; this.b = b; this.tail = tail; this.buf = [a, b, a + b, a * b]; } }
function field(o,k){return o[k]}
function rec(n, acc) {
    const p = new Pair(n, n + 1, acc);
    if (n === 0) return p.a + p.b;
    return field(p,"b") + rec(n - 1, p);
}
export function main() { return rec(160, null); }
"#;
    let (_, code) = compile_module(src);
    let step = if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
        1024
    } else {
        256
    };
    let (ooms, diffs) = sweep_heap_and_frames(
        &code,
        true,
        "main",
        step,
        #[cfg(debug_assertions)]
        None,
    );
    assert!(
        ooms > 0,
        "expected heap limit refusals during JS call sweep"
    );
    assert!(
        diffs.is_empty(),
        "heap limit JS call sweep differed:\n{}",
        diffs.join("\n")
    );

    // 2) Wide-register callee (4120 regs -> 33,008 bytes frame charge + 1 fuel debit).
    let wide_code = build_wide_callee_module();
    let (wide_ooms, wide_diffs) = sweep_heap_and_frames(
        &wide_code,
        false,
        "main",
        if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
            512
        } else {
            128
        },
        #[cfg(debug_assertions)]
        None,
    );
    assert!(wide_ooms > 0, "expected heap limit refusals on wide callee");
    assert!(
        wide_diffs.is_empty(),
        "heap limit wide callee sweep differed:\n{}",
        wide_diffs.join("\n")
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_call_defects_are_caught_red() {
    use exact_js_vm::Seed;

    // 1) Frame's saved pc off by one -> caught by live-frame cut comparison.
    let (_, c0) = compile_module(FUEL_CALL_CASES[0]);
    let pc_diffs = sweep_fuel_and_frames(
        &c0,
        true,
        Some(1.0),
        &Shape::String,
        Some(Seed::FramePcOffByOne),
    );
    assert!(
        !pc_diffs.is_empty(),
        "instrument failed to go red on Seed::FramePcOffByOne"
    );

    // 2) Fuel charge debited after heap refusal check -> caught on wide-register heap sweep.
    let wide_code = build_wide_callee_module();
    let (_, charge_diffs) = sweep_heap_and_frames(
        &wide_code,
        false,
        "main",
        512,
        Some(Seed::ChargeAfterRefusal),
    );
    assert!(
        !charge_diffs.is_empty(),
        "instrument failed to go red on Seed::ChargeAfterRefusal"
    );

    // 3) Stale argument left from previous call -> caught when a shorter call follows an 8-arg call.
    let stale_src = r#"
export function run(round) {
    function f8(a,b,c,d,e,f,g,h) { return h; }
    function f3(a,b,c) { return c === undefined ? 1 : 99; }
    const x = f8(10, 20, 30, 40, 50, 60, 70, 80);
    const y = f3(round);
    return String(x + y);
}
"#;
    let (_, stale_code) = compile_module(stale_src);
    let stale_diffs = sweep_fuel_and_frames(
        &stale_code,
        true,
        Some(1.0),
        &Shape::String,
        Some(Seed::StaleCallArgument),
    );
    assert!(
        !stale_diffs.is_empty(),
        "instrument failed to go red on Seed::StaleCallArgument"
    );
}
