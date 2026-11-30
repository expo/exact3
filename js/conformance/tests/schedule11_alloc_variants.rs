//! Differential and invalidation tests for the opt-in Schedule 11 allocation
//! variants beside Schedule 10 (V1 final-shape `new`, V2 template/tail array
//! literals, V3 in-place generator `K::Suspended` frame reuse).

use exact_js_compile::compile_and_verify;
use exact_js_conformance::LocalHost;
use exact_js_syntax::Mode;
use exact_js_vm::{
    Core, Realm, VerifiedBytecode, VARIANT_ALL_OPT_IN, VARIANT_FINAL_NEW, VARIANT_G1_IN_PLACE,
    VARIANT_H1_ARENA, VARIANT_H1_BATCH_CHARGE, VARIANT_NONE, VARIANT_REUSE_SUSPENDED,
    VARIANT_SCHEDULE_11, VARIANT_TEMPLATE_ARRAY,
};
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, SessionInputs, Shape, Value};

fn compile_module(src: &str) -> VerifiedBytecode {
    compile_and_verify::<Realm>(src, Mode::Module, &Default::default())
        .expect("module compiles")
        .1
}

fn call_str(realm: &mut Realm, name: &str, arg: f64) -> String {
    let mut host = LocalHost;
    match realm.start_call(
        name,
        &[Value::Number(arg)],
        &[Shape::Number],
        &Shape::String,
        &mut host,
    ) {
        CallOutcome::Settled(Ok(v)) => format!("OK:{v:?}"),
        CallOutcome::Settled(Err(e)) => format!("ERR:{e:?}"),
        other => format!("OTHER:{other:?}"),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct LifecycleObs {
    live1: String,
    live2: String,
    fork2: String,
    rest2: String,
    fuel: u64,
    charge: usize,
    image: Vec<u8>,
}

fn run_lifecycle(code: &VerifiedBytecode, core: Core, variant: u8) -> LifecycleObs {
    let limits = Limits {
        call_fuel: 20_000_000,
        ..Default::default()
    };
    let mut host = LocalHost;
    let mut r = Realm::new(limits, SessionInputs::default())
        .with_core(core)
        .with_alloc_variant(variant);
    r.load(code.clone()).unwrap();
    assert_eq!(
        r.start_call("__init__", &[], &[], &Shape::Unit, &mut host),
        CallOutcome::Settled(Ok(Value::Unit))
    );
    let live1 = call_str(&mut r, "run", 1.0);
    let snap = r.snapshot().unwrap();
    let encoded = Realm::encode_snapshot(&snap);
    let mut forked = Realm::fork(&snap)
        .unwrap()
        .with_core(core)
        .with_alloc_variant(variant);
    let mut restored = Realm::from_checkpoint(&encoded, limits)
        .unwrap()
        .with_core(core)
        .with_alloc_variant(variant);
    let live2 = call_str(&mut r, "run", 2.0);
    let fork2 = call_str(&mut forked, "run", 2.0);
    let rest2 = call_str(&mut restored, "run", 2.0);
    assert_eq!(live2, fork2, "fork diverged under variant {variant}");
    assert_eq!(live2, rest2, "restore diverged under variant {variant}");
    assert_eq!(
        r.fuel_spent(),
        forked.fuel_spent(),
        "fork fuel diverged core={core:?} variant={variant}"
    );
    assert_eq!(
        r.fuel_spent(),
        restored.fuel_spent(),
        "restore fuel diverged core={core:?} variant={variant}"
    );
    if variant & VARIANT_H1_ARENA == 0 {
        assert_eq!(
            r.charged_bytes(),
            forked.charged_bytes(),
            "fork charge diverged core={core:?} variant={variant}"
        );
        assert_eq!(
            r.charged_bytes(),
            restored.charged_bytes(),
            "restore charge diverged core={core:?} variant={variant}"
        );
    } else {
        // In H1 arena mode, `snapshot()` and v22 compact out unreclaimed dead
        // arena bytes from prior turns, so `forked` and `restored` agree
        // byte-for-byte while `r` retains its unreclaimed dead bytes until GC.
        assert_eq!(
            forked.charged_bytes(),
            restored.charged_bytes(),
            "arena fork/restore charge diverged core={core:?} variant={variant}"
        );
        assert!(r.charged_bytes() >= forked.charged_bytes());
    }
    let final_img = Realm::encode_snapshot(&r.snapshot().unwrap()).bytes;
    assert_eq!(
        final_img,
        Realm::encode_snapshot(&forked.snapshot().unwrap()).bytes
    );
    assert_eq!(
        final_img,
        Realm::encode_snapshot(&restored.snapshot().unwrap()).bytes
    );
    LifecycleObs {
        live1,
        live2,
        fork2,
        rest2,
        fuel: r.fuel_spent(),
        charge: r.charged_bytes(),
        image: final_img,
    }
}

#[test]
fn schedule11_variants_match_safe_and_preserve_answers() {
    let src = r#"
class C0 { constructor() {} }
class C1 { constructor(x) { this.x = x; } }
class C2 { constructor(a, b) { this.a = a; this.b = b; } }
class C8 { constructor(a) { this.a=a; this.b=1; this.c=2; this.d=3; this.e=4; this.f=5; this.g=6; this.h=7; } }
function Plain(a, b) { this.a = a; this.b = b; }
function* counter(start) {
    let n = start;
    while (true) {
        const d = yield n;
        n += d;
    }
}
const g = counter(10);
g.next();
const keep = [];
export function run(round) {
    let s = 0;
    for (let i = 0; i < 20; i++) {
        const o0 = new C0();
        const o1 = new C1(i + round);
        const o2 = new C2(i, round);
        const o8 = new C8(i);
        const op = new Plain(i, 3);
        const aConst = [0, 1, 2, 3, 4, 5, 6, 7];
        const aTail = [i & 1, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
            16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34];
        const aDyn = [o1.x, o2.a, o8.h];
        const aHole = [1, , 3, , 5];
        s += (o0 instanceof C0 ? 1 : 0) + o1.x + o2.a + o2.b + o8.a + o8.h + op.a + op.b;
        s += aConst[7] + aTail[0] + aTail[34] + aDyn[0] + aDyn[2] + (1 in aHole ? 0 : aHole[4]);
        s += g.next(round).value;
        if (i === 19) keep.push([o8, aTail, aHole]);
    }
    return String(s) + ":" + keep.length;
}
"#;
    let code = compile_module(src);
    let base10 = run_lifecycle(&code, Core::Safe, VARIANT_NONE);
    assert_eq!(
        run_lifecycle(&code, Core::All, VARIANT_NONE),
        base10,
        "Schedule 10 All vs Safe"
    );
    for variant in [
        VARIANT_FINAL_NEW,
        VARIANT_TEMPLATE_ARRAY,
        VARIANT_REUSE_SUSPENDED,
        VARIANT_SCHEDULE_11,
    ] {
        let safe = run_lifecycle(&code, Core::Safe, variant);
        let all = run_lifecycle(&code, Core::All, variant);
        assert_eq!(all, safe, "Schedule 11 variant {variant} All vs Safe");
        assert_eq!(
            all.live1, base10.live1,
            "variant {variant} answer1 differed"
        );
        assert_eq!(
            all.live2, base10.live2,
            "variant {variant} answer2 differed"
        );
    }
    // Verify V1, V2, and V3 each activate and alter Schedule 11 vs Schedule 10.
    let v1 = run_lifecycle(&code, Core::All, VARIANT_FINAL_NEW);
    let v2 = run_lifecycle(&code, Core::All, VARIANT_TEMPLATE_ARRAY);
    let v3 = run_lifecycle(&code, Core::All, VARIANT_REUSE_SUSPENDED);
    let s11 = run_lifecycle(&code, Core::All, VARIANT_SCHEDULE_11);
    assert!(
        v1.fuel + 5_000 < base10.fuel,
        "V1 should reduce multi-field constructor fuel (v1={} base10={})",
        v1.fuel,
        base10.fuel
    );
    assert!(
        v2.fuel + 5_000 < base10.fuel,
        "V2 should reduce array literal fuel (v2={} base10={})",
        v2.fuel,
        base10.fuel
    );
    assert_ne!(
        v3.image, base10.image,
        "V3 should reuse K::Suspended handles and alter the snapshot image"
    );
    assert!(s11.fuel < v1.fuel && s11.fuel < v2.fuel);
}

#[test]
fn v1_final_new_invalidations_match_safe_and_schedule10() {
    let cases: &[(&str, &str)] = &[
        (
            "proto_setter",
            r#"
class C { constructor(x) { this.x = x; this.y = 2; } }
export function run(round) {
    let s = 0;
    for (let i = 0; i < 6; i++) s += new C(i).x;
    const log = [];
    Object.defineProperty(C.prototype, "x", {
        set(v) { log.push(v); },
        configurable: true,
    });
    const o = new C(round + 10);
    delete C.prototype.x;
    const o2 = new C(round + 20);
    return s + ":" + log.join(",") + ":" + ("x" in o) + ":" + o.y + ":" + o2.x;
}
"#,
        ),
        (
            "proto_readonly",
            r#"
class C { constructor(x) { this.x = x; } }
export function run(round) {
    let s = 0;
    for (let i = 0; i < 6; i++) s += new C(i).x;
    Object.defineProperty(C.prototype, "x", { value: 9, writable: false, configurable: true });
    let threw = false;
    try { new C(round); } catch (e) { threw = e instanceof TypeError; }
    delete C.prototype.x;
    return s + ":" + threw + ":" + new C(round).x;
}
"#,
        ),
        (
            "set_prototype_of_parent_setter",
            r#"
class C { constructor(a) { this.a = a; } }
export function run(round) {
    let s = 0;
    for (let i = 0; i < 6; i++) s += new C(i).a;
    const log = [];
    const orig = Object.getPrototypeOf(C.prototype);
    const parent = {};
    Object.defineProperty(parent, "a", { set(v) { log.push(v); } });
    Object.setPrototypeOf(C.prototype, parent);
    const o = new C(round + 5);
    Object.setPrototypeOf(C.prototype, orig);
    return s + ":" + log.join(",") + ":" + Object.keys(o).length;
}
"#,
        ),
        (
            "fn_proto_replace_and_primitive",
            r#"
function F(a, b) { this.a = a; this.b = b; }
export function run(round) {
    let s = 0;
    for (let i = 0; i < 6; i++) s += new F(i, 1).a;
    const p2 = { tag: 77 };
    F.prototype = p2;
    const o1 = new F(round, 2);
    F.prototype = 42;
    const o2 = new F(round, 3);
    F.prototype = {};
    return s + ":" + o1.tag + ":" + (Object.getPrototypeOf(o2) === Object.prototype) + ":" + o2.b;
}
"#,
        ),
        (
            "proto_key_not_optimized",
            r#"
class P { constructor(p) { this.__proto__ = p; this.x = 1; } }
export function run(round) {
    const base = { k: round + 5 };
    const o = new P(base);
    return o.k + ":" + o.x;
}
"#,
        ),
    ];
    for &(name, src) in cases {
        let code = compile_module(src);
        let base10 = run_lifecycle(&code, Core::Safe, VARIANT_NONE);
        let v1_safe = run_lifecycle(&code, Core::Safe, VARIANT_FINAL_NEW);
        let v1_all = run_lifecycle(&code, Core::All, VARIANT_FINAL_NEW);
        assert_eq!(v1_all, v1_safe, "V1 invalidation '{name}' All vs Safe");
        assert_eq!(
            v1_all.live1, base10.live1,
            "V1 invalidation '{name}' answer1"
        );
        assert_eq!(
            v1_all.live2, base10.live2,
            "V1 invalidation '{name}' answer2"
        );
    }
}

#[test]
fn v3_reused_suspended_fork_isolation_matches_safe() {
    let src = r#"
function* gen(x) {
    let a = x;
    let b = 1;
    while (true) {
        const step = yield (a + b);
        a += step;
        b += 2;
    }
}
const it = gen(100);
it.next();
export function run(round) {
    let s = 0;
    for (let i = 0; i < 15; i++) s += it.next(round + i).value;
    return String(s);
}
"#;
    let code = compile_module(src);
    let mut host = LocalHost;
    let limits = Limits {
        call_fuel: 20_000_000,
        ..Default::default()
    };
    let mut r = Realm::new(limits, SessionInputs::default())
        .with_core(Core::All)
        .with_alloc_variant(VARIANT_REUSE_SUSPENDED);
    r.load(code.clone()).unwrap();
    r.start_call("__init__", &[], &[], &Shape::Unit, &mut host);
    let _ = call_str(&mut r, "run", 1.0);
    // Snapshot mid-generator lifetime, then drive live and fork with DIFFERENT inputs!
    let snap = r.snapshot().unwrap();
    let mut fork_a = Realm::fork(&snap)
        .unwrap()
        .with_core(Core::All)
        .with_alloc_variant(VARIANT_REUSE_SUSPENDED);
    let mut fork_b = Realm::fork(&snap)
        .unwrap()
        .with_core(Core::Safe)
        .with_alloc_variant(VARIANT_REUSE_SUSPENDED);
    let live_out = call_str(&mut r, "run", 10.0);
    let fork_a_out = call_str(&mut fork_a, "run", 1.0);
    let fork_b_out = call_str(&mut fork_b, "run", 1.0);
    assert_ne!(
        live_out, fork_a_out,
        "live and fork must diverge on distinct inputs"
    );
    assert_eq!(fork_a_out, fork_b_out, "fork All vs Safe must match");
    assert_eq!(fork_a.fuel_spent(), fork_b.fuel_spent());
    assert_eq!(fork_a.charged_bytes(), fork_b.charged_bytes());
}

#[test]
fn h1_arena_and_batch_variants_match_safe_and_roundtrip_v22() {
    let src = r#"
class Box { constructor(a, b) { this.a = a; this.b = b; } }
let ring = [];
let sum = 0;
export function run(round) {
    for (let i = 0; i < 400; i++) {
        const o = { a: i, b: i + round, c: "k" + (i & 7), d: [i, i + 1, i + 2] };
        const bx = new Box(o.a, o.b);
        sum += bx.a + bx.b + o.d[2] + o.c.length;
        if (i % 13 === 0) ring.push(o);
        if (ring.length > 40) ring.shift();
    }
    return sum + ":" + ring.length + ":" + ring[ring.length - 1].b;
}
export function blowup(_round) {
    const keep = [];
    for (let i = 0; i < 100000; i++) {
        keep.push({ a: i, b: i + 1, c: i + 2, d: i + 3 });
    }
    return String(keep.length);
}
"#;
    let code = compile_module(src);
    let limits = Limits {
        call_fuel: 20_000_000,
        heap_bytes: 2 * 1024 * 1024,
        ..Default::default()
    };
    let mut host = LocalHost;
    let mut base = Realm::new(limits, SessionInputs::default());
    base.load(code.clone()).unwrap();
    base.start_call("__init__", &[], &[], &Shape::Unit, &mut host);
    let base1 = call_str(&mut base, "run", 1.0);
    let base2 = call_str(&mut base, "run", 2.0);

    for variant in [
        VARIANT_H1_ARENA,
        VARIANT_H1_ARENA | VARIANT_H1_BATCH_CHARGE,
        VARIANT_H1_ARENA | VARIANT_H1_BATCH_CHARGE | VARIANT_SCHEDULE_11,
    ] {
        let mut r_all = Realm::new(limits, SessionInputs::default())
            .with_core(Core::All)
            .with_alloc_variant(variant);
        let mut r_safe = Realm::new(limits, SessionInputs::default())
            .with_core(Core::Safe)
            .with_alloc_variant(variant);
        r_all.load(code.clone()).unwrap();
        r_safe.load(code.clone()).unwrap();
        r_all.start_call("__init__", &[], &[], &Shape::Unit, &mut host);
        r_safe.start_call("__init__", &[], &[], &Shape::Unit, &mut host);

        let a1 = call_str(&mut r_all, "run", 1.0);
        let s1 = call_str(&mut r_safe, "run", 1.0);
        assert_eq!(a1, base1, "variant {variant} answer1 vs Schedule 10");
        assert_eq!(a1, s1, "variant {variant} All vs Safe answer1");
        assert_eq!(r_all.fuel_spent(), r_safe.fuel_spent());
        assert_eq!(r_all.charged_bytes(), r_safe.charged_bytes());

        // Encode v22 snapshot, verify header (version=22, abi=3), mutate & collect live,
        // then restore & fork and verify full isolation and identical continuation.
        let snap = r_all.snapshot().unwrap();
        let encoded = Realm::encode_snapshot(&snap);
        assert_eq!(&encoded.bytes[0..4], b"EXSN");
        assert_eq!(
            u32::from_le_bytes(encoded.bytes[4..8].try_into().unwrap()),
            22
        );
        assert_eq!(
            u32::from_le_bytes(encoded.bytes[8..12].try_into().unwrap()),
            3
        );

        let mut forked = Realm::fork(&snap)
            .unwrap()
            .with_core(Core::All)
            .with_alloc_variant(variant);
        let mut restored = Realm::from_checkpoint(&encoded, limits)
            .unwrap()
            .with_core(Core::All)
            .with_alloc_variant(variant);

        // Mutate live realm heavily (triggering copying GC) before stepping fork/restored.
        let live_other = call_str(&mut r_all, "run", 99.0);
        let fork2 = call_str(&mut forked, "run", 2.0);
        let rest2 = call_str(&mut restored, "run", 2.0);
        assert_ne!(live_other, fork2);
        assert_eq!(fork2, base2, "variant {variant} fork answer2");
        assert_eq!(rest2, base2, "variant {variant} v22 restore answer2");
        assert_eq!(forked.charged_bytes(), restored.charged_bytes());
        assert_eq!(
            Realm::encode_snapshot(&forked.snapshot().unwrap()).bytes,
            Realm::encode_snapshot(&restored.snapshot().unwrap()).bytes
        );

        // Verify tight heap limit stops with Limit(Heap) and retires the realm cleanly.
        let tight = Limits {
            call_fuel: 20_000_000,
            heap_bytes: 512 * 1024,
            ..Default::default()
        };
        let mut capped = Realm::new(tight, SessionInputs::default())
            .with_core(Core::All)
            .with_alloc_variant(variant);
        capped.load(code.clone()).unwrap();
        capped.start_call("__init__", &[], &[], &Shape::Unit, &mut host);
        let out = call_str(&mut capped, "blowup", 1.0);
        assert!(
            out.contains("Limit(Heap)"),
            "expected Limit(Heap) under variant {variant}, got {out}"
        );
        assert!(capped.is_retired());
    }
}

#[test]
fn g1_in_place_generators_match_safe_across_yield_star_gc_and_snapshot() {
    let src = r#"
class Pair {
    constructor(a, b) {
        this.a = a;
        this.b = b;
    }
}
function* inner(x) {
    const p = new Pair(x, x + 1);
    const k = yield p.a + p.b;
    return k * 2 + p.a;
}
function makeClosure(bias) {
    return (n) => n + bias;
}
function* pipeline(rounds) {
    let acc = 0;
    const add3 = makeClosure(3);
    for (let i = 0; i < rounds; i++) {
        // Trigger allocations inside nested calls while this generator frame stays in place.
        const junk = [];
        for (let j = 0; j < 20; j++) junk.push(new Pair(i, j));
        const got = yield* inner(add3(acc + i));
        acc = (got + junk[19].b) | 0;
    }
    return acc;
}
function* withFinally() {
    const log = [];
    try {
        log.push(yield 10);
        log.push(yield 20);
    } catch (e) {
        log.push("catch:" + e);
        yield 99;
    } finally {
        log.push("fin");
    }
    return log.join(",");
}
function* counter(start) {
    let n = start;
    while (true) {
        const d = yield n;
        n += d;
    }
}
const persistent = counter(5);
persistent.next();
export function run(round) {
    const g = pipeline(12);
    let step = g.next();
    let sum = 0;
    while (!step.done) {
        sum += step.value;
        step = g.next(round + 1);
    }
    sum += step.value;
    // Test .return() and .throw() + try/finally
    const f1 = withFinally();
    const r1 = f1.next().value;
    const r2 = f1.return(777);
    const f2 = withFinally();
    f2.next();
    const t1 = f2.throw("boom").value;
    const t2 = f2.next().value;
    // Test persistent generator across snapshot/fork/restore
    let p = 0;
    for (let i = 0; i < 8; i++) p += persistent.next(round + i).value;
    // Test re-entrant .next() error
    let reentrant = false;
    function* bad() {
        yield 1;
    }
    const bg = bad();
    function* calling() {
        try { cg.next(); } catch (e) { reentrant = e instanceof TypeError; }
        yield 42;
    }
    const cg = calling();
    const c1 = cg.next().value + bg.next().value;
    return [sum, r1, r2.value, r2.done, t1, t2, p, reentrant, c1].join("|");
}
"#;
    let code = compile_module(src);
    let base_s10 = run_lifecycle(&code, Core::Safe, VARIANT_NONE);
    assert_eq!(
        run_lifecycle(&code, Core::All, VARIANT_NONE),
        base_s10,
        "Schedule 10 All vs Safe"
    );
    for variant in [
        VARIANT_G1_IN_PLACE,
        VARIANT_G1_IN_PLACE | VARIANT_H1_ARENA,
        VARIANT_ALL_OPT_IN,
    ] {
        let safe = run_lifecycle(&code, Core::Safe, variant);
        let all = run_lifecycle(&code, Core::All, variant);
        if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
            assert_eq!(
                all.live1, safe.live1,
                "G1 variant {variant} All vs Safe live1"
            );
            assert_eq!(
                all.live2, safe.live2,
                "G1 variant {variant} All vs Safe live2"
            );
            assert_eq!(
                all.fork2, safe.fork2,
                "G1 variant {variant} All vs Safe fork2"
            );
            assert_eq!(
                all.rest2, safe.rest2,
                "G1 variant {variant} All vs Safe rest2"
            );
            assert_eq!(all.fuel, safe.fuel, "G1 variant {variant} All vs Safe fuel");
            assert_eq!(
                all.charge, safe.charge,
                "G1 variant {variant} All vs Safe charge"
            );
        } else {
            assert_eq!(all, safe, "G1 variant {variant} All vs Safe");
        }
        assert_eq!(all.live1, base_s10.live1, "G1 variant {variant} answer1");
        assert_eq!(all.live2, base_s10.live2, "G1 variant {variant} answer2");
        assert!(
            all.fuel < base_s10.fuel,
            "G1 variant {variant} should spend less fuel than Schedule 10 copy ({} vs {})",
            all.fuel,
            base_s10.fuel
        );
    }
}

#[test]
fn gen_next_cache_invalidations_match_safe() {
    let src = r#"
function* gen() {
    let i = 0;
    while (true) yield i++;
}
export function run(round) {
    const g = gen();
    let s = 0;
    for (let i = 0; i < 5; i++) s += g.next().value;
    // 1. Own property override on the generator instance
    let ownHit = 0;
    g.next = function() { ownHit++; return { value: 100 + round, done: false }; };
    s += g.next().value;
    delete g.next;
    s += g.next().value;
    // 2. Prototype getter override on gen.prototype
    const proto = Object.getPrototypeOf(g);
    let protoGet = 0;
    Object.defineProperty(proto, "next", {
        get() { protoGet++; return () => ({ value: 200, done: false }); },
        configurable: true,
    });
    s += g.next().value;
    delete proto.next;
    s += g.next().value;
    // 3. Replace Generator.prototype.next
    const genProto = Object.getPrototypeOf(proto);
    const origNext = genProto.next;
    genProto.next = function() { return { value: 300, done: false }; };
    s += g.next().value;
    genProto.next = origNext;
    s += g.next().value;
    return [s, ownHit, protoGet].join(":");
}
"#;
    let code = compile_module(src);
    let base = run_lifecycle(&code, Core::Safe, VARIANT_NONE);
    assert_eq!(run_lifecycle(&code, Core::All, VARIANT_NONE), base);
    let g1_safe = run_lifecycle(&code, Core::Safe, VARIANT_G1_IN_PLACE);
    let g1_all = run_lifecycle(&code, Core::All, VARIANT_G1_IN_PLACE);
    assert_eq!(g1_all, g1_safe);
    assert_eq!(g1_all.live1, base.live1);
    assert_eq!(g1_all.live2, base.live2);
}
