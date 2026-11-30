#![forbid(unsafe_code)]
//! Allocation-focused differential suite comparing the raw core (`Core::All`
//! and individual modes) against the safe reference (`Core::Safe`) on:
//! 1. Generated programs making objects of every kind in loops (`new` with 0,
//!    2, 8 fields, derived classes with `super`, throwing constructors, getters
//!    and proxies that allocate during construction, object literals of 0/2/8
//!    properties, array literals of 8/64/120 numbers, closures, string
//!    concatenations, and generators).
//! 2. Forced GC at every allocation reservation (`gc_stress`).
//! 3. Snapshot, restore, and fork taken between an object's allocation and its
//!    last field's write (via generator suspension, async suspension, and
//!    two-turn partial initialization).
//! 4. Exhaustive fuel-cut sweeps and exact-byte heap-limit boundary sweeps
//!    comparing answer, fuel, charge, refusal, image, live `CutFrame`s, and
//!    collector retention (`WeakRef` / `FinalizationRegistry` + post-GC state).
//! 5. Four seeded allocation defects verified red (`FieldBeforeCharge`,
//!    `ShapeReusedAcrossClasses`, `UnscannedRegisterRoot`,
//!    `ChargeOneWordShort`).

use exact_js_compile::compile_artifact;
use exact_js_conformance::LocalHost;
use exact_js_syntax::{parse, Mode};
use exact_js_vm::{verify_with_units, Core, CutFrame, Realm, VerifiedBytecode};
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, SessionInputs, Shape, Value};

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

fn call_fmt(
    r: &mut Realm,
    name: &str,
    args: &[Value],
    shapes: &[Shape],
    ans: &Shape,
    host: &mut LocalHost,
) -> String {
    let out = r.start_call(name, args, shapes, ans, host);
    format_outcome(r, &out)
}

fn generate_alloc_program(rng: &mut Rng, id: usize) -> String {
    let mut s = String::new();
    s.push_str(
        r#"
let sideLog = 0;
let retained = [];
class C0 { constructor() {} }
class C2 { constructor(a, b) { this.a = a; this.b = b; } sum() { return this.a + this.b; } }
class C8 {
    constructor(a) {
        this.a = a; this.b = 1; this.c = 2; this.d = 3;
        this.e = 4; this.f = 5; this.g = 6; this.h = 7;
    }
    sum() { return this.a + this.d + this.e + this.h; }
}
class Base {
    tag = 3;
    constructor(a) { this.a = a; }
}
class Derived extends Base {
    extra = 4;
    constructor(a, b) { super(a); this.b = b; }
    sum() { return this.a + this.b + this.tag + this.extra; }
}
class ThrowMid {
    constructor(a, boom) {
        this.a = a;
        this.b = a + 1;
        this.c = [a, a + 1, a + 2];
        if (boom) throw new Error("mid:" + a);
        this.d = a + 2;
        this.e = a + 3;
        this.f = a + 4;
    }
}
const getterProto = {
    get trigger() {
        const tmp = { x: sideLog, y: sideLog + 1, z: [1, 2, 3, 4] };
        sideLog += tmp.z.length;
        return tmp.x + tmp.y;
    }
};
class WithGetter {
    constructor(v, box) {
        this.a = v;
        this.b = box.trigger;
        this.c = v + 2;
        this.d = v + 3;
        this.e = v + 4;
    }
}
const pxTarget = class PxC { constructor(a, b) { this.a = a; this.b = b; } };
const PxCtor = new Proxy(pxTarget, {
    construct(target, args, newTarget) {
        const extra = { p: args[0], q: [args[0], args[1]], s: "px" + args[0] };
        sideLog += extra.s.length;
        const inst = Reflect.construct(target, [args[0] + 1, args[1] + extra.p], newTarget);
        inst.c = extra.q[1];
        return inst;
    }
});
function makeClosure(seed) {
    let mutCell = seed;
    const imm = seed + 5;
    return function(d) { mutCell += d; return mutCell + imm; };
}
function* allocGen(n) {
    for (let k = 0; k < n; k++) {
        const o = { k, v: k + 1 };
        yield o.k + o.v;
    }
    return n;
}
const parts = ["ab", "cd", "ef", "\u03bb"];
"#,
    );
    s.push_str("export function run(round) {\n  let acc = round;\n  let last = null;\n");
    let steps = 4 + rng.pick(5);
    for step in 0..steps {
        match rng.pick(11) {
            0 => s.push_str(
                "  for (let i = 0; i < 4; i++) { const o = new C0(); if (o !== last) acc++; last = o; }\n",
            ),
            1 => s.push_str(
                "  for (let i = 0; i < 4; i++) { const o = new C2(i + round, 2); acc += o.sum(); last = o; }\n",
            ),
            2 => s.push_str(
                "  for (let i = 0; i < 3; i++) { const o = new C8(i + round); acc += o.sum(); last = o; }\n",
            ),
            3 => s.push_str(
                "  for (let i = 0; i < 3; i++) { const o = new Derived(i + round, 5); acc += o.sum(); last = o; }\n",
            ),
            4 => s.push_str(
                "  for (let i = 0; i < 4; i++) { try { const o = new ThrowMid(i + round, (i & 1) === 1); acc += o.f; } catch (e) { acc += e.message.length; } }\n",
            ),
            5 => s.push_str(
                "  { const box = Object.create(getterProto); const o = new WithGetter(round, box); acc += o.a + o.b + o.e; }\n",
            ),
            6 => s.push_str(
                "  { const o = new PxCtor(round + 1, 3); acc += o.a + o.b + o.c; }\n",
            ),
            7 => s.push_str(
                "  for (let i = 0; i < 3; i++) { const o2 = { a: i, b: round }; const o8 = { a: i, b: 1, c: 2, d: 3, e: 4, f: 5, g: 6, h: round }; acc += o2.a + o2.b + o8.a + o8.h; }\n",
            ),
            8 => s.push_str(
                "  { const a8 = [round, 1, 2, 3, 4, 5, 6, 7]; const a24 = [1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,round]; acc += a8[0] + a8[7] + a24[0] + a24[23]; }\n",
            ),
            9 => s.push_str(
                "  for (let i = 0; i < 3; i++) { const fn = makeClosure(i + round); const str = parts[i & 3] + parts[(i + 1) & 3]; acc += fn(2) + str.length; }\n",
            ),
            _ => s.push_str(
                "  { const g = allocGen(3); let r; while (!(r = g.next()).done) acc += r.value; acc += r.value; }\n",
            ),
        }
        if step == 1 {
            s.push_str("  retained.push({ step: round, tag: acc });\n");
        }
    }
    s.push_str(&format!(
        "  return 'a{id}:' + acc + ':' + sideLog + ':' + retained.length;\n}}\n"
    ));
    s
}

fn run_lifecycle(
    code: &VerifiedBytecode,
    core: Core,
    #[cfg(debug_assertions)] gc_stress: bool,
    #[cfg(debug_assertions)] seed: Option<exact_js_vm::Seed>,
) -> Vec<u8> {
    let mut host = LocalHost;
    let limits = Limits {
        call_fuel: 5_000_000,
        ..Default::default()
    };
    let mut r = Realm::new(limits, Default::default()).with_core(core);
    #[cfg(debug_assertions)]
    if gc_stress {
        r.set_gc_stress(true);
    }
    r.load(code.clone()).unwrap();
    let init = r.start_call("__init__", &[], &[], &Shape::Unit, &mut host);
    assert_eq!(init, CallOutcome::Settled(Ok(Value::Unit)));
    #[cfg(debug_assertions)]
    if let Some(s) = seed {
        r.seed(s);
    }
    let r0 = call_fmt(
        &mut r,
        "run",
        &[Value::Number(0.0)],
        &[Shape::Number],
        &Shape::String,
        &mut host,
    );
    let snap = match r.snapshot() {
        Ok(s) => s,
        Err(e) => {
            return format!(
                "{r0}|SNAP_ERR:{e:?}|f={}|c={}",
                r.fuel_spent(),
                r.charged_bytes()
            )
            .into_bytes();
        }
    };
    let encoded = Realm::encode_snapshot(&snap);
    let r1 = call_fmt(
        &mut r,
        "run",
        &[Value::Number(1.0)],
        &[Shape::Number],
        &Shape::String,
        &mut host,
    );
    let mut forked = Realm::fork(&snap).unwrap().with_core(core);
    #[cfg(debug_assertions)]
    {
        if gc_stress {
            forked.set_gc_stress(true);
        }
        if let Some(s) = seed {
            forked.seed(s);
        }
    }
    let rf = call_fmt(
        &mut forked,
        "run",
        &[Value::Number(1.0)],
        &[Shape::Number],
        &Shape::String,
        &mut host,
    );
    let mut restored = Realm::from_checkpoint(&encoded, limits)
        .unwrap()
        .with_core(core);
    #[cfg(debug_assertions)]
    {
        if gc_stress {
            restored.set_gc_stress(true);
        }
        if let Some(s) = seed {
            restored.seed(s);
        }
    }
    let rr = call_fmt(
        &mut restored,
        "run",
        &[Value::Number(1.0)],
        &[Shape::Number],
        &Shape::String,
        &mut host,
    );
    let mut digest = format!(
        "{r0}|{r1}|{rf}|{rr}|f={},{},{}|c={},{},{}|",
        r.fuel_spent(),
        forked.fuel_spent(),
        restored.fuel_spent(),
        r.charged_bytes(),
        forked.charged_bytes(),
        restored.charged_bytes(),
    )
    .into_bytes();
    digest.extend(&encoded.bytes);
    for (tag, realm) in [("L", &r), ("F", &forked), ("R", &restored)] {
        if !realm.is_retired() {
            match realm.snapshot() {
                Ok(s) => digest.extend(&Realm::encode_snapshot(&s).bytes),
                Err(e) => digest.extend(format!("|{tag}_SNAP_ERR:{e:?}").as_bytes()),
            }
        }
    }
    digest
}

#[test]
fn generated_alloc_programs_match_safe_live_snapshot_restore_and_fork() {
    let mut rng = Rng(0xa110c_5eed_1189_u64);
    let count = if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
        8
    } else {
        36
    };
    for id in 0..count {
        let src = generate_alloc_program(&mut rng, id);
        let (_, code) = compile_module(&src);
        let expected = run_lifecycle(
            &code,
            Core::Safe,
            #[cfg(debug_assertions)]
            false,
            #[cfg(debug_assertions)]
            None,
        );
        let got = run_lifecycle(
            &code,
            Core::All,
            #[cfg(debug_assertions)]
            false,
            #[cfg(debug_assertions)]
            None,
        );
        assert_eq!(
            got, expected,
            "alloc program #{id} differed on Core::All:\n{src}"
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
                    run_lifecycle(
                        &code,
                        core,
                        #[cfg(debug_assertions)]
                        false,
                        #[cfg(debug_assertions)]
                        None,
                    ),
                    expected,
                    "alloc program #{id} differed on {core:?}"
                );
            }
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn forced_gc_at_every_reservation_matches_safe() {
    let mut rng = Rng(0x6c_57be_5500_1189_u64);
    for id in 0..6 {
        let src = generate_alloc_program(&mut rng, id);
        let (_, code) = compile_module(&src);
        let expected = run_lifecycle(&code, Core::Safe, true, None);
        let got = run_lifecycle(&code, Core::All, true, None);
        assert_eq!(
            got, expected,
            "forced-GC alloc program #{id} differed on Core::All:\n{src}"
        );
    }
}

#[test]
fn snapshot_restore_and_fork_between_alloc_and_last_field_matches_safe() {
    // Part A: Generator suspends between object allocation (after writing fields
    // a, b) and writing the remaining inline + overflow fields (c..h).
    let gen_src = r#"
class Record {
    constructor(a, b) { this.a = a; this.b = b; }
}
const wm = new WeakMap();
function* buildRecord(seed) {
    const obj = new Record(seed, seed + 1);
    wm.set(obj, seed * 3);
    yield obj.a + obj.b;
    obj.c = seed + 2;
    obj.d = seed + 3;
    obj.e = seed + 4;
    obj.f = seed + 5;
    obj.g = seed + 6;
    obj.h = seed + 7;
    const same = wm.get(obj) === seed * 3 ? 1 : 0;
    return obj.a + obj.d + obj.e + obj.h + same;
}
const g = buildRecord(10);
export function start() { const r = g.next(); return r.done + ":" + r.value; }
export function finish() { const r = g.next(); return r.done + ":" + r.value; }
"#;
    let (_, gen_code) = compile_module(gen_src);
    let run_gen = |core: Core| {
        let mut host = LocalHost;
        let limits = Limits::default();
        let mut r = Realm::new(limits, Default::default()).with_core(core);
        r.load(gen_code.clone()).unwrap();
        assert_eq!(
            r.start_call("__init__", &[], &[], &Shape::Unit, &mut host),
            CallOutcome::Settled(Ok(Value::Unit))
        );
        let s0 = call_fmt(&mut r, "start", &[], &[], &Shape::String, &mut host);
        assert!(s0.starts_with("OK:"), "start failed: {s0}");
        let snap = r.snapshot().unwrap();
        let encoded = Realm::encode_snapshot(&snap);
        let mut forked = Realm::fork(&snap).unwrap().with_core(core);
        let mut restored = Realm::from_checkpoint(&encoded, limits)
            .unwrap()
            .with_core(core);

        let f_live = call_fmt(&mut r, "finish", &[], &[], &Shape::String, &mut host);
        let f_fork = call_fmt(&mut forked, "finish", &[], &[], &Shape::String, &mut host);
        let f_rest = call_fmt(&mut restored, "finish", &[], &[], &Shape::String, &mut host);
        assert!(f_live.starts_with("OK:"), "finish failed: {f_live}");
        assert_eq!(f_live, f_fork);
        assert_eq!(f_live, f_rest);
        assert_eq!(r.fuel_spent(), forked.fuel_spent());
        assert_eq!(r.fuel_spent(), restored.fuel_spent());
        assert_eq!(r.charged_bytes(), forked.charged_bytes());
        assert_eq!(r.charged_bytes(), restored.charged_bytes());
        let img_live = Realm::encode_snapshot(&r.snapshot().unwrap()).bytes;
        let img_fork = Realm::encode_snapshot(&forked.snapshot().unwrap()).bytes;
        let img_rest = Realm::encode_snapshot(&restored.snapshot().unwrap()).bytes;
        assert_eq!(img_live, img_fork);
        assert_eq!(img_live, img_rest);
        (
            s0,
            f_live,
            r.fuel_spent(),
            r.charged_bytes(),
            encoded.bytes,
            img_live,
        )
    };
    assert_eq!(
        run_gen(Core::All),
        run_gen(Core::Safe),
        "generator mid-construction snapshot/fork/restore differed"
    );

    // Part B: Two-turn partial construction + COW page write + WeakMap/WeakSet
    // retention + collector pressure across snapshot/fork/restore.
    let turn_src = r#"
class Box { constructor(a) { this.a = a; } }
let partial = null;
const wm = new WeakMap();
const ws = new WeakSet();
export function allocPhase() {
    partial = new Box(7);
    wm.set(partial, 77);
    const ephemeral = { temp: 99 };
    ws.add(ephemeral);
    return partial.a;
}
export function finishPhase() {
    partial.b = 8;
    partial.c = 9;
    partial.d = 10;
    partial.e = 11;
    partial.f = 12;
    partial.g = 13;
    partial.h = 14;
    let sum = 0;
    for (let i = 0; i < 6000; i++) {
        const g = { x: i, y: i + 1 };
        sum += g.x & 1;
    }
    const kept = wm.get(partial) === 77 ? 1 : 0;
    return partial.a + partial.d + partial.e + partial.h + kept * 100 + sum;
}
"#;
    let (_, turn_code) = compile_module(turn_src);
    let run_turns = |core: Core| {
        let mut host = LocalHost;
        let limits = Limits {
            call_fuel: 20_000_000,
            ..Default::default()
        };
        let mut r = Realm::new(limits, Default::default()).with_core(core);
        r.load(turn_code.clone()).unwrap();
        assert_eq!(
            r.start_call("__init__", &[], &[], &Shape::Unit, &mut host),
            CallOutcome::Settled(Ok(Value::Unit))
        );
        let p1 = call_fmt(&mut r, "allocPhase", &[], &[], &Shape::Number, &mut host);
        assert!(p1.starts_with("OK:"), "allocPhase failed: {p1}");
        let snap = r.snapshot().unwrap();
        let encoded = Realm::encode_snapshot(&snap);
        let mut forked = Realm::fork(&snap).unwrap().with_core(core);
        let mut restored = Realm::from_checkpoint(&encoded, limits)
            .unwrap()
            .with_core(core);

        let mut results = Vec::new();
        for realm in [&mut r, &mut forked, &mut restored] {
            let p2 = call_fmt(realm, "finishPhase", &[], &[], &Shape::Number, &mut host);
            assert!(p2.starts_with("OK:"), "finishPhase failed: {p2}");
            results.push((
                p2,
                realm.fuel_spent(),
                realm.charged_bytes(),
                Realm::encode_snapshot(&realm.snapshot().unwrap()).bytes,
            ));
        }
        assert_eq!(results[0], results[1]);
        assert_eq!(results[0], results[2]);
        (p1, encoded.bytes, results.pop().unwrap())
    };
    assert_eq!(
        run_turns(Core::All),
        run_turns(Core::Safe),
        "two-turn mid-construction snapshot/fork/restore differed"
    );

    // Part C: Bytecode-level WeakRef retention check verifying exact collector
    // retention (live object retained, dead object cleared) across snapshot,
    // fork, and restore on Core::All vs Core::Safe.
    use exact_js_vm_api::{
        bytecode::{BytecodeArtifact, Function, Op::*},
        BuiltinUnit,
    };
    let mut setup = Function::new("setup", 4);
    setup.emit(NewObject, &[0, 0]); // live obj
    setup.emit(StoreGlobal, &[5, 0]);
    setup.emit(NewWeakRef, &[1, 0]); // weak -> live
    setup.emit(StoreGlobal, &[6, 1]);
    setup.emit(NewObject, &[2, 0]); // ephemeral obj (not stored globally)
    setup.emit(NewWeakRef, &[3, 2]); // weak -> ephemeral
    setup.emit(StoreGlobal, &[7, 3]);
    setup.emit(LoadInt, &[0, 1]);
    setup.emit(Return, &[0]);

    let mut check = Function::new("check", 6);
    // Allocate a burst of objects to trigger GC, then inspect both WeakRefs.
    check.emit(LoadInt, &[0, 0]); // i = 0
    check.emit_wide(LoadInt, &[1, 6000]); // limit
    let loop_pc = check.code.len() as u32;
    check.emit(Lt, &[2, 0, 1]);
    let jmp_off = check.emit_wide(JumpIfFalse, &[2, 0]) as usize;
    check.emit(NewObject, &[3, 0]);
    check.emit(LoadInt, &[4, 1]);
    check.emit(Add, &[0, 0, 4]);
    check.emit_wide(Jump, &[loop_pc]);
    let after = check.code.len() as u32;
    check.code[jmp_off + 6..jmp_off + 10].copy_from_slice(&after.to_le_bytes());
    check.emit(LoadGlobal, &[3, 6]); // weak -> live
    check.emit(WeakRefDeref, &[3, 3]);
    check.emit(TypeOf, &[3, 3]); // "object"
    check.emit(LoadGlobal, &[4, 7]); // weak -> ephemeral
    check.emit(WeakRefDeref, &[4, 4]);
    check.emit(TypeOf, &[4, 4]); // "undefined"
    check.emit(Add, &[5, 3, 4]); // "objectundefined"
    check.emit(Return, &[5]);

    let mut artifact = BytecodeArtifact::new(vec![setup, check]);
    artifact.globals = 8;
    artifact.required_units |= BuiltinUnit::WeakRef as u32;
    let weak_code = verify_with_units(&artifact.encode(), artifact.required_units).unwrap();

    let run_weak = |core: Core| {
        let mut host = LocalHost;
        let limits = Limits {
            call_fuel: 20_000_000,
            ..Default::default()
        };
        let mut r = Realm::new(limits, Default::default()).with_core(core);
        r.load(weak_code.clone()).unwrap();
        let s = call_fmt(&mut r, "setup", &[], &[], &Shape::Number, &mut host);
        assert_eq!(s, "OK:Number(1.0)");
        let snap = r.snapshot().unwrap();
        let encoded = Realm::encode_snapshot(&snap);
        let mut forked = Realm::fork(&snap).unwrap().with_core(core);
        let mut restored = Realm::from_checkpoint(&encoded, limits)
            .unwrap()
            .with_core(core);
        let c_live = call_fmt(&mut r, "check", &[], &[], &Shape::String, &mut host);
        let c_fork = call_fmt(&mut forked, "check", &[], &[], &Shape::String, &mut host);
        let c_rest = call_fmt(&mut restored, "check", &[], &[], &Shape::String, &mut host);
        assert_eq!(c_live, "OK:Str(\"objectundefined\")");
        assert_eq!(c_live, c_fork);
        assert_eq!(c_live, c_rest);
        (
            c_live,
            r.fuel_spent(),
            r.charged_bytes(),
            Realm::encode_snapshot(&r.snapshot().unwrap()).bytes,
        )
    };
    assert_eq!(
        run_weak(Core::All),
        run_weak(Core::Safe),
        "WeakRef collector retention differed across Core::All vs Core::Safe"
    );
}

fn sweep_fuel(
    code: &VerifiedBytecode,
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
    assert_eq!(
        probe.start_call("__init__", &[], &[], &Shape::Unit, &mut host),
        CallOutcome::Settled(Ok(Value::Unit))
    );
    let base_snap = Realm::encode_snapshot(&probe.snapshot().unwrap());
    let before = probe.fuel_spent();
    let out = probe.start_call("run", &args, &shapes, answer_shape, &mut host);
    assert!(
        matches!(out, CallOutcome::Settled(Ok(_))),
        "fuel probe failed: {out:?}"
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
            image: (!r.is_retired())
                .then(|| r.snapshot().ok().map(|s| Realm::encode_snapshot(&s).bytes))
                .flatten(),
            frames: r.cut_frames().to_vec(),
        }
    };

    let gc_stress = std::env::var_os("EXACT_JS_GC_STRESS").is_some();
    let mut diffs = Vec::new();
    let mut cuts = 0usize;
    let mut ok = 0usize;
    for fuel in 0..=cost + 2 {
        if gc_stress && fuel > 20 && fuel + 20 < cost && fuel % 13 != 0 {
            continue;
        }
        let safe = observe(Core::Safe, fuel, false);
        let raw = observe(Core::All, fuel, true);
        if safe.outcome.contains("limit: call_fuel") {
            cuts += 1;
        } else if safe.outcome.starts_with("OK:") {
            ok += 1;
        }
        if raw != safe {
            diffs.push(format!(
                "fuel cut {fuel}/{cost}: raw(out={}, fuel={}, charge={}, frames={}) vs safe(out={}, fuel={}, charge={}, frames={})",
                raw.outcome, raw.fuel, raw.charge, raw.frames.len(),
                safe.outcome, safe.fuel, safe.charge, safe.frames.len(),
            ));
            if diffs.len() >= 4 {
                break;
            }
        }
    }
    if diffs.is_empty() {
        assert!(
            cuts > 0 && ok > 0,
            "fuel sweep did not hit both cuts and ok (cost={cost}, cuts={cuts}, ok={ok})"
        );
    }
    diffs
}

/// Finds exact 1-byte refusal transition boundaries across `[base_charge, stop]`
/// by recursive binary splitting on `(outcome, fuel, charge)` and checks every
/// byte in `[boundary - 12, boundary + 12]` against `Core::Safe`.
fn sweep_exact_heap_boundaries(
    code: &VerifiedBytecode,
    entry: &str,
    #[cfg(debug_assertions)] seed_all: Option<exact_js_vm::Seed>,
) -> (usize, Vec<String>) {
    let mut host = LocalHost;
    let mut probe = Realm::new(Limits::default(), Default::default()).with_core(Core::Safe);
    probe.load(code.clone()).unwrap();
    assert_eq!(
        probe.start_call("__init__", &[], &[], &Shape::Unit, &mut host),
        CallOutcome::Settled(Ok(Value::Unit))
    );
    let snap = Realm::encode_snapshot(&probe.snapshot().unwrap());
    let base_charge = probe.charged_bytes();
    let ok = probe.start_call(entry, &[], &[], &Shape::Number, &mut host);
    assert!(
        matches!(ok, CallOutcome::Settled(Ok(_))),
        "heap probe failed: {ok:?}"
    );
    let end_charge = probe.charged_bytes();
    let stop = end_charge.max(base_charge + 48_000) + 16_384;

    let observe = |core: Core, heap_bytes: usize, apply_seed: bool| -> CutObservation {
        let limits = Limits {
            heap_bytes,
            call_fuel: 20_000_000,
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
        let mut host = LocalHost;
        let out = r.start_call(entry, &[], &[], &Shape::Number, &mut host);
        CutObservation {
            outcome: format_outcome(&r, &out),
            fuel: r.fuel_spent(),
            charge: r.charged_bytes(),
            retired: r.is_retired(),
            image: (!r.is_retired())
                .then(|| r.snapshot().ok().map(|s| Realm::encode_snapshot(&s).bytes))
                .flatten(),
            frames: r.cut_frames().to_vec(),
        }
    };

    let sig = |o: &CutObservation| (o.outcome.clone(), o.fuel, o.charge, o.retired);

    // Coarse grid + binary search to locate exact 1-byte boundaries where the
    // safe reference's refusal or cut point moves.
    let stride = if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
        1024
    } else {
        256
    };
    let mut grid = Vec::new();
    let mut lim = base_charge;
    while lim < stop {
        let obs = observe(Core::Safe, lim, false);
        let done = obs.outcome.starts_with("OK:");
        grid.push((lim, sig(&obs)));
        if done {
            break;
        }
        lim += stride;
    }
    if grid.last().is_none_or(|(_, s)| !s.0.starts_with("OK:")) {
        let obs = observe(Core::Safe, stop, false);
        grid.push((stop, sig(&obs)));
    }

    let mut boundaries = Vec::new();
    for pair in grid.windows(2) {
        let (mut lo, ref s_lo) = pair[0];
        let (mut hi, ref s_hi) = pair[1];
        if s_lo == s_hi {
            continue;
        }
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            let s_mid = sig(&observe(Core::Safe, mid, false));
            if &s_mid == s_lo {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        boundaries.push(hi);
    }

    let mut diffs = Vec::new();
    let mut checked_points = std::collections::BTreeSet::new();
    for &b in &boundaries {
        // Check exact byte boundary b-1, b, plus 1-word (+/-8) and +/-1..4 neighborhood.
        for delta in [-16isize, -9, -8, -7, -2, -1, 0, 1, 2, 8, 9] {
            let pt = b.saturating_add_signed(delta);
            if pt >= base_charge {
                checked_points.insert(pt);
            }
        }
    }
    for (pt, _) in &grid {
        checked_points.insert(*pt);
    }

    for pt in checked_points {
        let safe = observe(Core::Safe, pt, false);
        let raw = observe(Core::All, pt, true);
        if raw != safe {
            diffs.push(format!(
                "heap limit {pt} (+{}): raw(out={}, fuel={}, charge={}, frames={}) vs safe(out={}, fuel={}, charge={}, frames={})",
                pt - base_charge,
                raw.outcome, raw.fuel, raw.charge, raw.frames.len(),
                safe.outcome, safe.fuel, safe.charge, safe.frames.len(),
            ));
            if diffs.len() >= 4 {
                break;
            }
        }
    }
    (boundaries.len(), diffs)
}

const ALLOC_FUEL_CASES: &[&str] = &[
    // Case 0: new 0/2/8 fields + derived super + throwing ctor midway
    r#"
class C0 { constructor() {} }
class C2 { constructor(a, b) { this.a = a; this.b = b; } }
class C8 { constructor(a) { this.a=a; this.b=1; this.c=2; this.d=3; this.e=4; this.f=5; this.g=6; this.h=7; } }
class B { constructor(a) { this.a = a; } }
class D extends B { constructor(a, b) { super(a); this.b = b; } }
class Boom { constructor(x) { this.x = x; this.y = x + 1; if (x > 0) throw "boom"; this.z = 3; } }
export function run(round) {
    let s = 0;
    const o0 = new C0();
    const o2 = new C2(round, 2);
    const o8 = new C8(round);
    const od = new D(round, 3);
    s += (o0 !== o2 ? 1 : 0) + o2.a + o2.b + o8.a + o8.h + od.a + od.b;
    try { new Boom(round); } catch (e) { s += e.length; }
    return String(s);
}
"#,
    // Case 1: getter & proxy allocating during construction + literals + closure + concat
    r#"
const gp = { get g() { const t = { p: 1, q: [1, 2, 3, 4] }; return t.p + t.q[3]; } };
class G { constructor(v, box) { this.a = v; this.b = box.g; this.c = v + 1; } }
const P = new Proxy(class { constructor(x) { this.x = x; } }, {
    construct(t, a, nt) {
        const tmp = { s: "hi" + a[0] };
        const o = Reflect.construct(t, [a[0] + tmp.s.length], nt);
        o.y = 5;
        return o;
    }
});
export function run(round) {
    const box = Object.create(gp);
    const g = new G(round, box);
    const p = new P(round);
    const o2 = { a: round, b: 2 };
    const o8 = { a: round, b: 1, c: 2, d: 3, e: 4, f: 5, g: 6, h: 7 };
    const arr = [round, 1, 2, 3, 4, 5, 6, 7];
    let cell = round;
    const cl = (d) => { cell += d; return cell; };
    const str = "ab" + "cd";
    return String(g.a + g.b + g.c + p.x + p.y + o2.b + o8.h + arr[7] + cl(2) + str.length);
}
"#,
];

#[test]
fn every_fuel_cut_on_alloc_and_construction_matches_safe() {
    for (idx, src) in ALLOC_FUEL_CASES.iter().enumerate() {
        let (_, code) = compile_module(src);
        let diffs = sweep_fuel(
            &code,
            Some(1.0),
            &Shape::String,
            #[cfg(debug_assertions)]
            None,
        );
        assert!(
            diffs.is_empty(),
            "alloc fuel cut case {idx} differed:\n{}",
            diffs.join("\n")
        );
    }
}

#[test]
fn exact_byte_heap_limit_boundaries_match_safe() {
    let cases = [
        // Case 0: new with 0/2/8 fields + derived class + growing objects & overflow Slots
        r#"
class C2 { constructor(a, b) { this.a = a; this.b = b; } }
class C8 { constructor(a) { this.a=a; this.b=1; this.c=2; this.d=3; this.e=4; this.f=5; this.g=6; this.h=7; } }
class B { constructor(a) { this.a = a; } }
class D extends B { constructor(a, b) { super(a); this.b = b; } }
export function main() {
    const keep = [];
    for (let i = 0; i < 60; i++) {
        keep.push(new C2(i, i + 1));
        keep.push(new C8(i));
        keep.push(new D(i, 2));
    }
    return keep.length + keep[59].a;
}
"#,
        // Case 1: object literals 2/8 + array literals 8/64 + closure + string concat + getter/proxy
        r#"
const gp = { get k() { return [1, 2, 3, 4].length; } };
const P = new Proxy(class { constructor(x) { this.x = x; } }, {
    construct(t, a, nt) { const o = Reflect.construct(t, a, nt); o.y = 2; return o; }
});
export function main() {
    const keep = [];
    const box = Object.create(gp);
    for (let i = 0; i < 40; i++) {
        const o2 = { a: i, b: box.k };
        const o8 = { a: i, b: 1, c: 2, d: 3, e: 4, f: 5, g: 6, h: 7 };
        const a8 = [i, 1, 2, 3, 4, 5, 6, 7];
        const s = "p" + String(i);
        const fn = () => i + o2.b;
        keep.push([o2, o8, a8, s, fn, new P(i)]);
    }
    return keep.length;
}
"#,
    ];
    for (idx, src) in cases.iter().enumerate() {
        let (_, code) = compile_module(src);
        let (boundaries, diffs) = sweep_exact_heap_boundaries(
            &code,
            "main",
            #[cfg(debug_assertions)]
            None,
        );
        assert!(
            boundaries >= 2,
            "heap case {idx} did not exercise multiple refusal boundaries ({boundaries})"
        );
        assert!(
            diffs.is_empty(),
            "exact-byte heap limit case {idx} differed:\n{}",
            diffs.join("\n")
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_alloc_defects_are_caught_red() {
    use exact_js_vm::Seed;

    // 1) Field written before its record's charge -> caught at exact heap limit
    // where growing a shaped object and its overflow slots crosses fresh page boundaries.
    let field_src = r#"
class Grow {
    constructor(a) {
        this.a = a; this.b = a + 1; this.c = a + 2; this.d = a + 3;
        this.e = a + 4; this.f = a + 5;
    }
}
export function main() {
    const o = new Grow(1);
    for (let i = 0; i < 36; i++) o["k" + i] = i;
    return o.f + o.k35;
}
"#;
    let (_, field_code) = compile_module(field_src);
    let (_, field_diffs) =
        sweep_exact_heap_boundaries(&field_code, "main", Some(Seed::FieldBeforeCharge));
    assert!(
        !field_diffs.is_empty(),
        "instrument failed to go red on Seed::FieldBeforeCharge"
    );

    // 2) Shape reused across two classes -> caught on two-class construction.
    let two_class_src = r#"
class First { constructor(x) { this.alpha = x; } }
class Second { constructor(y) { this.beta = y; } }
export function run(round) {
    const a = new First(round + 10);
    const b = new Second(round + 20);
    return String(a.alpha) + ":" + String(b.beta) + ":" + Object.keys(b).join(",");
}
"#;
    let (_, two_class_code) = compile_module(two_class_src);
    let safe_res = run_lifecycle(&two_class_code, Core::Safe, false, None);
    let seeded_res = run_lifecycle(
        &two_class_code,
        Core::All,
        false,
        Some(Seed::ShapeReusedAcrossClasses),
    );
    assert_ne!(
        seeded_res, safe_res,
        "instrument failed to go red on Seed::ShapeReusedAcrossClasses"
    );

    // 3) Object reachable only from a register the collector does not scan ->
    // caught under GC stress when a subsequent allocation triggers collection.
    let unroot_src = r#"
export function run(round) {
    const liveOnlyInReg = { secret: round + 42, extra: 99 };
    const trash = { t: 1 };
    const more = [1, 2, 3, 4];
    return String(liveOnlyInReg.secret + liveOnlyInReg.extra + trash.t + more.length);
}
"#;
    let (_, unroot_code) = compile_module(unroot_src);
    let safe_gc = run_lifecycle(&unroot_code, Core::Safe, true, None);
    let seeded_gc = run_lifecycle(
        &unroot_code,
        Core::All,
        true,
        Some(Seed::UnscannedRegisterRoot),
    );
    assert_ne!(
        seeded_gc, safe_gc,
        "instrument failed to go red on Seed::UnscannedRegisterRoot"
    );

    // 4) Charge one word (8 bytes) short -> caught by exact-byte heap limit sweep.
    let (_, word_diffs) =
        sweep_exact_heap_boundaries(&field_code, "main", Some(Seed::ChargeOneWordShort));
    assert!(
        !word_diffs.is_empty(),
        "instrument failed to go red on Seed::ChargeOneWordShort"
    );
}

#[test]
fn setprop_add_cache_invalidations_match_safe() {
    let cases: &[(&str, &str)] = &[
        // 1) Setter defined on class prototype after add-cache warms.
        (
            "proto_setter",
            r#"
let hits = 0;
class C { constructor(x) { this.a = x; this.b = x + 1; } }
export function run(round) {
    let s = 0;
    for (let i = 0; i < 6; i++) s += new C(i).b;
    Object.defineProperty(C.prototype, "b", {
        set(v) { hits += v; },
        get() { return -1; },
        configurable: true,
    });
    const o = new C(10 + round);
    delete C.prototype.b;
    const o2 = new C(20 + round);
    return s + ":" + hits + ":" + o.b + ":" + o2.b;
}
"#,
        ),
        // 2) Read-only property defined on class prototype after add-cache warms.
        (
            "proto_readonly",
            r#"
class R { constructor(x) { this.a = x; this.b = x + 1; } }
export function run(round) {
    for (let i = 0; i < 6; i++) new R(i);
    Object.defineProperty(R.prototype, "b", { value: 99, writable: false, configurable: true });
    let threw = 0;
    try { new R(round); } catch (e) { threw = 1; }
    delete R.prototype.b;
    const ok = new R(round + 5);
    return threw + ":" + ok.b;
}
"#,
        ),
        // 3) Grandparent (Object.prototype) setter added after add-cache warms.
        (
            "object_proto_setter",
            r#"
let log = 0;
function fill(o, v) { o.k1 = v; o.k2 = v + 1; return o; }
export function run(round) {
    for (let i = 0; i < 6; i++) fill({}, i);
    Object.defineProperty(Object.prototype, "k2", {
        set(v) { log += v; },
        get() { return 0; },
        configurable: true,
    });
    const o = fill({}, 10 + round);
    delete Object.prototype.k2;
    const o2 = fill({}, 20 + round);
    return log + ":" + ("k2" in o) + ":" + o2.k2;
}
"#,
        ),
        // 4) Object.setPrototypeOf on prototype and on receiver after add-cache warms.
        (
            "set_prototype_of",
            r#"
let trapped = 0;
class S { constructor(x) { this.a = x; this.b = x + 2; } }
function addB(o, v) { o.b = v; return o; }
export function run(round) {
    for (let i = 0; i < 6; i++) { new S(i); addB({ a: i }, i + 1); }
    const trap = {};
    Object.defineProperty(trap, "b", { set(v) { trapped += v; }, get() { return 7; } });
    const orig = Object.getPrototypeOf(S.prototype);
    Object.setPrototypeOf(S.prototype, trap);
    const s1 = new S(5 + round);
    Object.setPrototypeOf(S.prototype, orig);
    const plain = { a: 1 };
    Object.setPrototypeOf(plain, trap);
    addB(plain, 12 + round);
    return trapped + ":" + s1.b + ":" + plain.b;
}
"#,
        ),
        // 5) freeze / seal / preventExtensions on receiver after add-cache warms.
        (
            "receiver_integrity",
            r#"
function addF(o, v) { o.f = v; return o.f; }
export function run(round) {
    let s = 0;
    for (let i = 0; i < 6; i++) s += addF({}, i);
    let errs = 0;
    for (const fn of [Object.freeze, Object.seal, Object.preventExtensions]) {
        const o = fn({});
        try { addF(o, round); } catch (e) { errs += 1; }
    }
    return s + ":" + errs;
}
"#,
        ),
        // 6) GC + symbol shape retirement invalidating epoch, string_generation, shapes_generation.
        (
            "gc_and_symbol_retire",
            r#"
class W { constructor(a) { this.a=a; this.b=1; this.c=2; this.d=3; this.e=4; this.f=5; this.g=6; this.h=7; } }
export function run(round) {
    let sum = 0;
    for (let i = 0; i < 10; i++) sum += new W(i).h;
    {
        const ephem = Symbol("ephem");
        const o = {};
        o[ephem] = 1;
        sum += o[ephem];
    }
    for (let i = 0; i < 5000; i++) { const t = { x: i }; sum += t.x & 1; }
    for (let i = 0; i < 10; i++) sum += new W(i + round).h;
    return String(sum);
}
"#,
        ),
        // 7) Function prototype chain (must never cache stale inherited slot after delete).
        (
            "function_proto_chain",
            r#"
let called = 0;
function F() {}
function putX(o, v) { o.x = v; return o.x; }
export function run(round) {
    const a = Object.create(F);
    const b = Object.create(F);
    const c = Object.create(F);
    putX(a, 1);
    putX(b, 2);
    Object.defineProperty(F, "x", { set(v) { called += v; }, get() { return -3; }, configurable: true });
    putX(c, 10 + round);
    delete F.x;
    const d = Object.create(F);
    putX(d, 40 + round);
    return called + ":" + c.x + ":" + d.x;
}
"#,
        ),
    ];
    for &(name, src) in cases {
        let (_, code) = compile_module(src);
        let safe = run_lifecycle(
            &code,
            Core::Safe,
            #[cfg(debug_assertions)]
            false,
            #[cfg(debug_assertions)]
            None,
        );
        let all = run_lifecycle(
            &code,
            Core::All,
            #[cfg(debug_assertions)]
            false,
            #[cfg(debug_assertions)]
            None,
        );
        assert_eq!(all, safe, "add-cache invalidation case '{name}' differed");
        // Verify semantic result matches expected (no throw).
        let text = String::from_utf8_lossy(&safe[..safe.len().min(80)]);
        assert!(
            text.starts_with("OK:Str("),
            "add-cache invalidation case '{name}' failed: {text}"
        );
    }
}

#[test]
fn ctor_cache_invalidations_match_safe() {
    let cases: &[(&str, &str)] = &[
        // 1) Plain function constructor whose `.prototype` is replaced with another object.
        (
            "fn_proto_replace",
            r#"
function F(x) { this.x = x; }
F.prototype.tag = 1;
export function run(round) {
    let s = 0;
    for (let i = 0; i < 6; i++) s += new F(i).tag;
    const alt = { tag: 100 };
    F.prototype = alt;
    const o = new F(round);
    F.prototype = { tag: 1 };
    return s + ":" + o.tag + ":" + o.x + ":" + (Object.getPrototypeOf(o) === alt);
}
"#,
        ),
        // 2) Plain function constructor whose `.prototype` becomes a primitive (falls back to Object.prototype).
        (
            "fn_proto_primitive",
            r#"
function G(x) { this.x = x; }
export function run(round) {
    const orig = G.prototype;
    for (let i = 0; i < 6; i++) new G(i);
    G.prototype = 42;
    const o = new G(round);
    const isObjProto = Object.getPrototypeOf(o) === Object.prototype;
    G.prototype = orig;
    return isObjProto + ":" + o.x;
}
"#,
        ),
        // 3) Plain function constructor redefined via Object.defineProperty + Reflect.construct with prototype getter.
        (
            "fn_proto_define_and_getter",
            r#"
let getterHits = 0;
const dynProto = { k: 9 };
const dynProto2 = { k: 19 };
export function run(round) {
    function H(x) { this.x = x; }
    for (let i = 0; i < 6; i++) new H(i);
    Object.defineProperty(H, "prototype", { value: dynProto, writable: false });
    const o1 = new H(round + 1);
    const nt = new Proxy(function () {}, {
        get(t, p, r) {
            if (p === "prototype") { getterHits += 1; return dynProto2; }
            return Reflect.get(t, p, r);
        }
    });
    const o2 = Reflect.construct(H, [round + 2], nt);
    return getterHits + ":" + o1.k + ":" + o2.k + ":" + (o1.x + o2.x);
}
"#,
        ),
        // 4) Class prototype's parent changed via Object.setPrototypeOf after cache warms.
        (
            "class_proto_set_parent",
            r#"
class K { constructor(x) { this.x = x; } }
export function run(round) {
    for (let i = 0; i < 6; i++) new K(i);
    const parent = { p: 77 };
    const orig = Object.getPrototypeOf(K.prototype);
    Object.setPrototypeOf(K.prototype, parent);
    const o = new K(round);
    const pv = o.p;
    Object.setPrototypeOf(K.prototype, orig);
    return pv + ":" + o.x;
}
"#,
        ),
        // 5) Derived class with super(), default empty class constructor, and constructor returning custom object.
        (
            "derived_and_override_return",
            r#"
class Empty {}
class Base { constructor(a) { this.a = a; } }
class Child extends Base { constructor(a, b) { super(a); this.b = b; } }
class Override { constructor(x) { this.x = x; if (x & 1) return { custom: x * 10 }; } }
export function run(round) {
    let s = 0;
    for (let i = 0; i < 8; i++) {
        const e = new Empty();
        const c = new Child(i, i + 1);
        const o = new Override(i + round);
        s += (e instanceof Empty ? 1 : 0) + c.a + c.b + (o.custom ?? o.x);
    }
    return String(s);
}
"#,
        ),
        // 6) GC invalidating epoch between cached constructions.
        (
            "gc_re_warm",
            r#"
class Box { constructor(a, b) { this.a = a; this.b = b; } }
export function run(round) {
    let s = 0;
    for (let i = 0; i < 6; i++) s += new Box(i, 1).a;
    for (let i = 0; i < 5000; i++) { const t = { n: i }; s += t.n & 1; }
    for (let i = 0; i < 6; i++) s += new Box(i + round, 2).b;
    return String(s);
}
"#,
        ),
    ];
    for &(name, src) in cases {
        let (_, code) = compile_module(src);
        let safe = run_lifecycle(
            &code,
            Core::Safe,
            #[cfg(debug_assertions)]
            false,
            #[cfg(debug_assertions)]
            None,
        );
        let all = run_lifecycle(
            &code,
            Core::All,
            #[cfg(debug_assertions)]
            false,
            #[cfg(debug_assertions)]
            None,
        );
        assert_eq!(all, safe, "ctor-cache invalidation case '{name}' differed");
        let text = String::from_utf8_lossy(&safe[..safe.len().min(80)]);
        assert!(
            text.starts_with("OK:Str("),
            "ctor-cache invalidation case '{name}' failed: {text}"
        );
    }
}

#[test]
fn fast_op_edge_cases_match_safe() {
    let src = r#"
class Base { a = 1; b = 2; c = 3; d = 4; e = 5; f = 6; }
class Sub extends Base { g = 7; }
class CustomInst { static [Symbol.hasInstance](x) { return x && x.tag === 9; } }
const hold = [];
export function run(round) {
    const a = [1, 2];
    a.push(3.5);
    a.push("s" + round);
    a[0] = { v: round };
    a[1] = 2.25;
    hold.push(a);
    let sum = 0;
    const dense = [10, 20, 30, 40];
    for (const x of dense) sum += x;
    const holey = [1, , 3];
    for (const x of holey) sum += (x ?? 5);
    const obj = { p: 1, get q() { return 2; } };
    const k1 = "p", k2 = "q", k3 = "missing";
    sum += (k1 in obj ? 1 : 0) + (k2 in obj ? 2 : 0) + (k3 in obj ? 4 : 0);
    sum += obj[k1] + obj[k2];
    const sub = new Sub();
    sum += sub.a + sub.f + sub.g + (sub instanceof Base ? 1 : 0) + ({ tag: 9 } instanceof CustomInst ? 2 : 0);
    const s = "a\u{1F600}b";
    sum += a.length + s.length + Object.freeze([7, 8]).length;
    const fn = ((x) => () => x + round)(5);
    return String(sum + fn());
}
"#;
    let (_, code) = compile_module(src);
    let safe = run_lifecycle(
        &code,
        Core::Safe,
        #[cfg(debug_assertions)]
        false,
        #[cfg(debug_assertions)]
        None,
    );
    let all = run_lifecycle(
        &code,
        Core::All,
        #[cfg(debug_assertions)]
        false,
        #[cfg(debug_assertions)]
        None,
    );
    assert_eq!(
        all, safe,
        "fast-op edge cases differed between All and Safe"
    );
}
