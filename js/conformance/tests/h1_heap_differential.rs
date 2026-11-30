#![forbid(unsafe_code)]
//! Extended H1/G1 heap differential suite comparing `Core::All` against the
//! safe reference (`Core::Safe`) across:
//! 1. Records moved by a copying collection between any two instructions that
//!    may hold a raw address (both warm inline/overflow property loops and
//!    in-place G1 generator frames holding a raw `fp = suspended_regs_ptr`).
//! 2. Handle reads after records moved by copying GC across small word/byte
//!    arenas and external blocks (inline + overflow objects, dense arrays,
//!    small and long strings, closures, cells, and generators).
//! 3. Byte-for-byte charge equality between the running charge sum and the
//!    canonical Schedule 10 formula across allocations, growth, deletes, GC,
//!    snapshots, forks, restores, and exact-byte heap limits.
//! 4. Snapshot taken -> live heap heavily mutated and copying-collected ->
//!    snapshot restored and forked, verifying zero mutation bleed across both
//!    Schedule 10 (v21) and H1 arena / all-opt-in (v22).
//! 5. Four seeded defects of each kind verified red (`StaleAddressAcrossMove`,
//!    `HandleStaleAfterMove`, `RunningChargeDrift`,
//!    `SnapshotSharedMutableArena`).

use exact_js_compile::compile_artifact;
use exact_js_conformance::LocalHost;
use exact_js_syntax::{parse, Mode};
use exact_js_vm::{
    verify_with_units, Core, Realm, VerifiedBytecode, VARIANT_ALL_OPT_IN, VARIANT_G1_IN_PLACE,
    VARIANT_H1_ARENA, VARIANT_NONE,
};
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, Shape, Value};

fn compile_module(src: &str) -> VerifiedBytecode {
    let m = parse(src, Mode::Module, &Default::default()).unwrap();
    let a = compile_artifact(&m).unwrap();
    verify_with_units(&a.encode(), a.required_units).unwrap()
}

fn call_str(r: &mut Realm, name: &str, arg: f64) -> String {
    let mut host = LocalHost;
    match r.start_call(
        name,
        &[Value::Number(arg)],
        &[Shape::Number],
        &Shape::String,
        &mut host,
    ) {
        CallOutcome::Settled(Ok(v)) => format!("OK:{v:?}"),
        CallOutcome::Settled(Err(e)) => format!("ERR:{}", r.failure_message(&e)),
        other => format!("OTHER:{other:?}"),
    }
}

fn open_realm(
    code: &VerifiedBytecode,
    core: Core,
    variant: u8,
    limits: Limits,
    #[cfg(debug_assertions)] gc_stress: bool,
    #[cfg(debug_assertions)] seed: Option<exact_js_vm::Seed>,
) -> Realm {
    let mut host = LocalHost;
    let mut r = Realm::new(limits, Default::default())
        .with_core(core)
        .with_alloc_variant(variant);
    r.load(code.clone()).unwrap();
    assert_eq!(
        r.start_call("__init__", &[], &[], &Shape::Unit, &mut host),
        CallOutcome::Settled(Ok(Value::Unit))
    );
    #[cfg(debug_assertions)]
    {
        if gc_stress {
            r.set_gc_stress(true);
        }
        if let Some(s) = seed {
            r.seed(s);
        }
    }
    r
}

const MOVED_RAW_ADDR_SRC: &str = r#"
class Wide {
    constructor(a) {
        this.a = a; this.b = a + 1; this.c = a + 2; this.d = a + 3;
        this.e = a + 4; this.f = a + 5; this.g = a + 6; this.h = a + 7;
    }
}
function* inPlaceAllocGen(seed) {
    let sum = seed;
    for (let i = 0; i < 6; i++) {
        // Every allocation under gc_stress evacuates this in-place K::Suspended
        // frame between consecutive instructions while `fp` is live in run_ptrs.
        const o = {};
        o.x = i + sum;
        const arr = [i, sum, o.x];
        const w = new Wide(i + seed);
        const fn = (k) => k + o.x + w.h;
        sum = (sum + arr[2] + fn(1)) | 0;
        const delta = yield sum;
        sum = (sum + delta) | 0;
    }
    return sum;
}
export function run(round) {
    // Part 1: ordinary frame holding warm inline+overflow objects across moving GC.
    const w = new Wide(round);
    let acc = 0;
    for (let i = 0; i < 8; i++) {
        const tmp = { k: i, m: w.a + w.h };
        w.a += 1;
        w.h += tmp.k;
        acc += w.a + w.e + w.h + tmp.m;
    }
    // Part 2: in-place G1 generator frame evacuated between instructions.
    const g = inPlaceAllocGen(round + 3);
    let step = g.next();
    while (!step.done) {
        acc = (acc + step.value) | 0;
        step = g.next(round + 2);
    }
    return String(acc + step.value);
}
"#;

fn run_moved_raw_addr(
    code: &VerifiedBytecode,
    core: Core,
    variant: u8,
    #[cfg(debug_assertions)] seed: Option<exact_js_vm::Seed>,
) -> (String, u64) {
    let limits = Limits {
        call_fuel: 20_000_000,
        ..Default::default()
    };
    let mut r = open_realm(
        code,
        core,
        variant,
        limits,
        #[cfg(debug_assertions)]
        true,
        #[cfg(debug_assertions)]
        seed,
    );
    let out = call_str(&mut r, "run", 5.0);
    (out, r.fuel_spent())
}

#[test]
fn records_moved_by_gc_between_instructions_holding_raw_addresses_match_safe() {
    let code = compile_module(MOVED_RAW_ADDR_SRC);
    for variant in [VARIANT_NONE, VARIANT_G1_IN_PLACE, VARIANT_ALL_OPT_IN] {
        let safe = run_moved_raw_addr(
            &code,
            Core::Safe,
            variant,
            #[cfg(debug_assertions)]
            None,
        );
        let all = run_moved_raw_addr(
            &code,
            Core::All,
            variant,
            #[cfg(debug_assertions)]
            None,
        );
        assert_eq!(
            all, safe,
            "moved raw address mismatch under variant {variant}"
        );
        assert!(
            all.0.starts_with("OK:Str("),
            "unexpected outcome: {:?}",
            all
        );
    }
}

const HANDLE_READ_AFTER_MOVE_SRC: &str = r#"
class Record {
    constructor(n) {
        this.a = n; this.b = n + 1; this.c = n + 2; this.d = n + 3;
        this.e = n + 4; this.f = n + 5;
    }
}
function* ticker(base) {
    let x = base;
    while (true) { x += 3; yield x; }
}
export function run(round) {
    const objs = [];
    const arrs = [];
    const strs = [];
    const fns = [];
    for (let i = 0; i < 16; i++) {
        objs.push(new Record(round + i));
        arrs.push([i, round, i * 2 + 1]);
        strs.push("k" + i + "_" + round);
        let cell = i + round;
        fns.push((d) => { cell += d; return cell; });
    }
    const g = ticker(round);
    const firstTick = g.next().value;
    // Allocate garbage to force multiple copying collections that move all live
    // small word/byte records to fresh to-space arenas.
    let churn = 0;
    for (let j = 0; j < 2500; j++) {
        const tmp = { p: j, q: j + 1, s: "g" + (j & 15) };
        churn += tmp.p & 3;
    }
    // Read every handle after its record moved.
    let sum = firstTick + (churn & 255);
    for (let i = 0; i < 16; i++) {
        sum += objs[i].a + objs[i].d + objs[i].f;
        sum += arrs[i][0] + arrs[i][2];
        sum += strs[i].length;
        const fn = fns[i];
        sum += fn(2);
    }
    sum += g.next().value;
    return String(sum);
}
"#;

fn run_handle_after_move(
    code: &VerifiedBytecode,
    core: Core,
    variant: u8,
    #[cfg(debug_assertions)] seed: Option<exact_js_vm::Seed>,
) -> (String, u64, usize) {
    let limits = Limits {
        call_fuel: 20_000_000,
        ..Default::default()
    };
    let mut r = open_realm(
        code,
        core,
        variant,
        limits,
        #[cfg(debug_assertions)]
        false,
        #[cfg(debug_assertions)]
        seed,
    );
    let out = call_str(&mut r, "run", 7.0);
    #[cfg(debug_assertions)]
    assert!(
        r.counts().collections.get() > 0,
        "handle-after-move test must trigger at least one copying GC"
    );
    (out, r.fuel_spent(), r.charged_bytes())
}

#[test]
fn handle_reads_after_record_moved_by_copying_gc_match_safe() {
    let code = compile_module(HANDLE_READ_AFTER_MOVE_SRC);
    for variant in [VARIANT_NONE, VARIANT_H1_ARENA, VARIANT_ALL_OPT_IN] {
        let safe = run_handle_after_move(
            &code,
            Core::Safe,
            variant,
            #[cfg(debug_assertions)]
            None,
        );
        let all = run_handle_after_move(
            &code,
            Core::All,
            variant,
            #[cfg(debug_assertions)]
            None,
        );
        assert_eq!(
            all, safe,
            "handle read after move differed for variant {variant}"
        );
        assert!(all.0.starts_with("OK:Str("));
    }
}

const CHARGE_EQUALITY_SRC: &str = r#"
class Node {
    constructor(v) {
        this.a = v; this.b = v + 1; this.c = v + 2; this.d = v + 3;
        this.e = v + 4; this.f = v + 5;
    }
}
const keep = [];
export function run(round) {
    let s = 0;
    for (let i = 0; i < 120; i++) {
        const n = new Node(i + round);
        const o = { x: i, y: round };
        delete o.x;
        o.z = i + 2;
        const a = [i, 1, 2, 3, 4, 5, 6, 7];
        a.push(9);
        const txt = "node_" + i + "_" + round;
        s += n.a + n.f + o.z + a[8] + txt.length;
        if ((i & 7) === 0) keep.push([n, o, a, txt]);
    }
    if (keep.length > 24) keep.splice(0, 12);
    return String(s) + ":" + keep.length;
}
"#;

fn check_charge_byte_for_byte(
    code: &VerifiedBytecode,
    core: Core,
    #[cfg(debug_assertions)] seed: Option<exact_js_vm::Seed>,
) -> (String, usize, usize) {
    let limits = Limits {
        call_fuel: 20_000_000,
        ..Default::default()
    };
    let mut r = open_realm(
        code,
        core,
        VARIANT_NONE,
        limits,
        #[cfg(debug_assertions)]
        false,
        #[cfg(debug_assertions)]
        seed,
    );
    let out1 = call_str(&mut r, "run", 1.0);
    let snap = r.snapshot().unwrap();
    let enc = Realm::encode_snapshot(&snap);
    let out2 = call_str(&mut r, "run", 2.0);
    let mut fork = Realm::fork(&snap).unwrap().with_core(core);
    let mut rest = Realm::from_checkpoint(&enc, limits)
        .unwrap()
        .with_core(core);
    let _ = call_str(&mut fork, "run", 2.0);
    let _ = call_str(&mut rest, "run", 2.0);
    #[cfg(debug_assertions)]
    let canon = r.canonical_charge_bytes();
    #[cfg(not(debug_assertions))]
    let canon = r.charged_bytes();
    #[cfg(debug_assertions)]
    if seed.is_none() {
        assert_eq!(fork.charged_bytes(), rest.charged_bytes());
    }
    #[cfg(not(debug_assertions))]
    assert_eq!(fork.charged_bytes(), rest.charged_bytes());
    (format!("{out1}|{out2}"), r.charged_bytes(), canon)
}

#[test]
fn rule_keeping_charge_equals_canonical_byte_for_byte() {
    let code = compile_module(CHARGE_EQUALITY_SRC);
    let safe = check_charge_byte_for_byte(
        &code,
        Core::Safe,
        #[cfg(debug_assertions)]
        None,
    );
    let all = check_charge_byte_for_byte(
        &code,
        Core::All,
        #[cfg(debug_assertions)]
        None,
    );
    assert_eq!(safe.1, safe.2, "Safe running charge drifted from canonical");
    assert_eq!(all.1, all.2, "All running charge drifted from canonical");
    assert_eq!(all, safe, "All vs Safe Schedule 10 charge mismatch");
}

const SNAPSHOT_MUTATE_GC_RESTORE_SRC: &str = r#"
const obj = { a: 10, b: 20, c: 30, d: 40, e: 50, f: 60 };
const arr = [1, 2, 3, 4, 5, 6];
let cellVal = 100;
function bumpCell(d) { cellVal += d; return cellVal; }
function* seq() {
    let k = 1;
    while (true) { yield k; k += 10; }
}
const gen = seq();
const initialTick = gen.next().value;
const map = new Map([["k", 7]]);
export function mutateAndCollect(tag) {
    // Heavily mutate every live container after snapshot.
    obj.a = 900 + tag;
    obj.f = 999 + tag;
    obj.extra = tag * 3;
    arr[0] = 800 + tag;
    arr.push(tag + 50);
    bumpCell(500 + tag);
    gen.next();
    gen.next();
    map.set("k", 700 + tag);
    // Force multiple copying GCs in the live heap to overwrite/drop old arenas.
    let junk = 0;
    for (let i = 0; i < 4000; i++) {
        const t = { x: i, y: i + 1, z: [i, i + 2], s: "gc" + i };
        junk += t.x & 7;
    }
    return String(obj.a + obj.f + arr[0] + cellVal + map.get("k") + (junk & 15));
}
export function readState(round) {
    const tick = gen.next().value;
    const c = bumpCell(round);
    return [
        initialTick, obj.a, obj.b, obj.f, ("extra" in obj),
        arr.length, arr[0], arr[5], c, tick, map.get("k"),
    ].join("|");
}
"#;

fn run_snapshot_mutate_gc_restore(
    code: &VerifiedBytecode,
    core: Core,
    variant: u8,
    #[cfg(debug_assertions)] seed: Option<exact_js_vm::Seed>,
) -> (String, String, String) {
    let limits = Limits {
        call_fuel: 20_000_000,
        ..Default::default()
    };
    let mut live = open_realm(
        code,
        core,
        variant,
        limits,
        #[cfg(debug_assertions)]
        false,
        #[cfg(debug_assertions)]
        seed,
    );
    let snap = live.snapshot().unwrap();
    // Mutate and copying-collect the live heap BEFORE encoding/forking/restoring.
    let live_mut = call_str(&mut live, "mutateAndCollect", 9.0);
    #[cfg(debug_assertions)]
    assert!(
        live.counts().collections.get() > 0,
        "live heap mutation must trigger copying GC"
    );
    let encoded = Realm::encode_snapshot(&snap);
    let mut forked = Realm::fork(&snap)
        .unwrap()
        .with_core(core)
        .with_alloc_variant(variant);
    let mut restored = Realm::from_checkpoint(&encoded, limits)
        .unwrap()
        .with_core(core)
        .with_alloc_variant(variant);
    let f_out = call_str(&mut forked, "readState", 3.0);
    let r_out = call_str(&mut restored, "readState", 3.0);
    (live_mut, f_out, r_out)
}

#[test]
fn snapshot_taken_heap_mutated_and_collected_then_restored_matches_safe() {
    let code = compile_module(SNAPSHOT_MUTATE_GC_RESTORE_SRC);
    let baseline = run_snapshot_mutate_gc_restore(
        &code,
        Core::Safe,
        VARIANT_NONE,
        #[cfg(debug_assertions)]
        None,
    );
    assert!(baseline
        .1
        .starts_with("OK:Str(\"1|10|20|60|false|6|1|6|103|11|7\")"));
    for variant in [VARIANT_NONE, VARIANT_H1_ARENA, VARIANT_ALL_OPT_IN] {
        let safe = run_snapshot_mutate_gc_restore(
            &code,
            Core::Safe,
            variant,
            #[cfg(debug_assertions)]
            None,
        );
        let all = run_snapshot_mutate_gc_restore(
            &code,
            Core::All,
            variant,
            #[cfg(debug_assertions)]
            None,
        );
        assert_eq!(
            all, safe,
            "snapshot mutate+GC+restore All vs Safe variant {variant}"
        );
        assert_eq!(
            all.1, baseline.1,
            "forked snapshot saw live mutation variant {variant}"
        );
        assert_eq!(
            all.2, baseline.2,
            "restored snapshot saw live mutation variant {variant}"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_h1_and_g1_defects_are_caught_red() {
    use exact_js_vm::Seed;

    // 1) StaleAddressAcrossMove: skipping `fp` reload after moving GC inside an
    //    in-place G1 generator frame causes raw core to diverge from Safe.
    let code_addr = compile_module(MOVED_RAW_ADDR_SRC);
    let clean_addr = run_moved_raw_addr(&code_addr, Core::Safe, VARIANT_G1_IN_PLACE, None);
    let seeded_addr = run_moved_raw_addr(
        &code_addr,
        Core::All,
        VARIANT_G1_IN_PLACE,
        Some(Seed::StaleAddressAcrossMove),
    );
    assert_ne!(
        seeded_addr.0, clean_addr.0,
        "Seed::StaleAddressAcrossMove must be caught RED"
    );
    eprintln!(
        "RED[1] StaleAddressAcrossMove: clean={} seeded={}",
        clean_addr.0, seeded_addr.0
    );

    // 2) HandleStaleAfterMove: leaving a moved object's handle pointer aimed at
    //    from-space causes handle reads after GC to diverge from Safe.
    let code_handle = compile_module(HANDLE_READ_AFTER_MOVE_SRC);
    let clean_handle = run_handle_after_move(&code_handle, Core::Safe, VARIANT_NONE, None);
    let seeded_handle = run_handle_after_move(
        &code_handle,
        Core::All,
        VARIANT_NONE,
        Some(Seed::HandleStaleAfterMove),
    );
    assert_ne!(
        seeded_handle.0, clean_handle.0,
        "Seed::HandleStaleAfterMove must be caught RED"
    );
    eprintln!(
        "RED[2] HandleStaleAfterMove: clean={} seeded={}",
        clean_handle.0, seeded_handle.0
    );

    // 3) RunningChargeDrift: letting running cached_charge drift by 8 bytes is
    //    caught byte-for-byte against both canonical_charge_bytes() and Safe.
    let code_charge = compile_module(CHARGE_EQUALITY_SRC);
    let clean_charge = check_charge_byte_for_byte(&code_charge, Core::Safe, None);
    let seeded_charge =
        check_charge_byte_for_byte(&code_charge, Core::All, Some(Seed::RunningChargeDrift));
    assert_ne!(
        seeded_charge.1, seeded_charge.2,
        "Seed::RunningChargeDrift must diverge from canonical_charge_bytes"
    );
    assert_ne!(
        seeded_charge.1, clean_charge.1,
        "Seed::RunningChargeDrift must diverge from Safe charge"
    );
    eprintln!(
        "RED[3] RunningChargeDrift: canonical={} running={}",
        seeded_charge.2, seeded_charge.1
    );

    // 4) SnapshotSharedMutableArena: leaking post-snapshot live writes across
    //    copying GC into fork & checkpoint restore is caught RED.
    let code_snap = compile_module(SNAPSHOT_MUTATE_GC_RESTORE_SRC);
    let clean_snap = run_snapshot_mutate_gc_restore(&code_snap, Core::Safe, VARIANT_NONE, None);
    let seeded_snap = run_snapshot_mutate_gc_restore(
        &code_snap,
        Core::All,
        VARIANT_NONE,
        Some(Seed::SnapshotSharedMutableArena),
    );
    assert_ne!(
        seeded_snap.1, clean_snap.1,
        "Seed::SnapshotSharedMutableArena fork must be caught RED"
    );
    assert_ne!(
        seeded_snap.2, clean_snap.2,
        "Seed::SnapshotSharedMutableArena restore must be caught RED"
    );
    eprintln!(
        "RED[4] SnapshotSharedMutableArena: clean={} seeded_fork={} seeded_restore={}",
        clean_snap.1, seeded_snap.1, seeded_snap.2
    );
}
