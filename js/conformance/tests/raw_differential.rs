#![forbid(unsafe_code)]
//! Differential suite comparing the confined unsafe core (`Core::All` and each
//! individual ablation mode `Regs`, `Fetch`, `Ptrs`, `Value`, `Object`) against
//! the safe reference interpreter (`Core::Safe`) on:
//! 1. Deterministically generated programs covering arithmetic, bitwise,
//!    branches, closures, cells, objects (inline, overflow, dictionary,
//!    prototypes, siblings, absences, getters, frozen), arrays, strings,
//!    exceptions, generators, async/promises, and TypedArray reductions.
//! 2. Exhaustive fuel-cut sweeps (`0..=total_fuel`) on representative programs.
//! 3. Snapshot, restore, and fork round-trips (byte-for-byte image equality).
//! 4. Conformance corpus modules (SDK fixtures and property/frame/compiled forms).

use exact_js_bigint::{BigIntTypedArrays, BigInts};
use exact_js_compile::compile_artifact;
use exact_js_conformance::LocalHost;
use exact_js_syntax::{parse, Mode};
use exact_js_typed_arrays::TypedArrays;
use exact_js_vm::{verify_with_units, Core, Realm, VerifiedBytecode};
use exact_js_vm_api::{BuiltinUnit, CallOutcome, JsRealm, Limits, Shape, Value};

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

fn compile_with_units(src: &str) -> (u32, VerifiedBytecode) {
    let m = parse(src, Mode::Module, &Default::default()).unwrap();
    let a = compile_artifact(&m).unwrap();
    let units = a.required_units;
    let code = verify_with_units(&a.encode(), units).unwrap();
    (units, code)
}

fn make_realm(units: u32, limits: Limits, core: Core) -> Realm {
    let has = |u: BuiltinUnit| units & u as u32 != 0;
    let inputs = Default::default();
    let mut r = match (has(BuiltinUnit::TypedArrays), has(BuiltinUnit::BigInt)) {
        (true, true) => Realm::with_builtins(limits, inputs, &BigIntTypedArrays),
        (true, false) => Realm::with_builtins(limits, inputs, &TypedArrays),
        (false, _) => Realm::new(limits, inputs),
    };
    if has(BuiltinUnit::BigInt) {
        r = r.with_bigint_provider(&BigInts);
    }
    if has(BuiltinUnit::RegExp) {
        r = r.with_regexp(&exact_js_regexp::RegExp);
    }
    r.with_core(core)
}

#[derive(Debug, PartialEq)]
struct SnapshotOutcome {
    turns: Vec<String>,
    fuel: u64,
    charge: usize,
    retired: bool,
    image: Option<Vec<u8>>,
}

fn run_lifecycle(
    units: u32,
    code: &VerifiedBytecode,
    core: Core,
    limits: Limits,
) -> SnapshotOutcome {
    let mut host = LocalHost;
    let mut r = make_realm(units, limits, core);
    r.load(code.clone()).unwrap();
    let mut turns = Vec::new();
    let init = r.start_call("__init__", &[], &[], &Shape::Unit, &mut host);
    match init {
        CallOutcome::Settled(Ok(Value::Unit)) => {
            turns.push("init:ok".into());
            for round in 0..3 {
                let res = r.start_call(
                    "run",
                    &[Value::Number(round as f64)],
                    &[Shape::Number],
                    &Shape::String,
                    &mut host,
                );
                match res {
                    CallOutcome::Settled(Ok(v)) => turns.push(format!("r{round}:{}", v.text())),
                    CallOutcome::Settled(Err(e)) => {
                        turns.push(format!("r{round}:err:{}", r.failure_message(&e)));
                        break;
                    }
                    CallOutcome::Pending(_) => {
                        turns.push(format!("r{round}:pending"));
                        break;
                    }
                }
            }
        }
        CallOutcome::Settled(Err(e)) => turns.push(format!("init:err:{}", r.failure_message(&e))),
        other => turns.push(format!("init:{other:?}")),
    }
    let image = if !r.is_retired() {
        let snapshot = r
            .snapshot()
            .unwrap_or_else(|error| panic!("snapshot after {turns:?} failed with {error:?}"));
        Some(Realm::encode_snapshot(&snapshot).bytes)
    } else {
        None
    };
    SnapshotOutcome {
        turns,
        fuel: r.fuel_spent(),
        charge: r.charged_bytes(),
        retired: r.is_retired(),
        image,
    }
}

fn run_with_snapshot_fork_restore(units: u32, code: &VerifiedBytecode, core: Core) -> Vec<u8> {
    let mut host = LocalHost;
    let limits = Limits {
        call_fuel: 2_000_000,
        ..Default::default()
    };
    let mut r = make_realm(units, limits, core);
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
    assert!(matches!(r0, CallOutcome::Settled(Ok(_))), "{r0:?}");
    let snap = r.snapshot().unwrap();
    let encoded = Realm::encode_snapshot(&snap);
    let providers = r.providers();
    // Mutate live realm after snapshot (exercises copy-on-write on U13).
    let r1_live = r.start_call(
        "run",
        &[Value::Number(1.0)],
        &[Shape::Number],
        &Shape::String,
        &mut host,
    );
    assert!(
        matches!(r1_live, CallOutcome::Settled(Ok(_))),
        "{r1_live:?}"
    );
    // Fork from in-memory snapshot.
    let mut forked = Realm::fork(&snap).unwrap().with_core(core);
    let r1_fork = forked.start_call(
        "run",
        &[Value::Number(1.0)],
        &[Shape::Number],
        &Shape::String,
        &mut host,
    );
    // Restore from encoded checkpoint bytes.
    let mut restored = Realm::from_checkpoint_with_providers(&encoded, limits, providers)
        .unwrap()
        .with_core(core);
    let r1_rest = restored.start_call(
        "run",
        &[Value::Number(1.0)],
        &[Shape::Number],
        &Shape::String,
        &mut host,
    );
    assert_eq!(r1_fork, r1_live, "forked outcome");
    assert_eq!(r1_rest, r1_live, "restored outcome");
    let image = |realm: &Realm| {
        (!realm.is_retired()).then(|| Realm::encode_snapshot(&realm.snapshot().unwrap()).bytes)
    };
    let after = image(&r);
    for (name, other) in [("fork", &forked), ("restore", &restored)] {
        assert_eq!(other.fuel_spent(), r.fuel_spent(), "{name} fuel");
        assert_eq!(other.charged_bytes(), r.charged_bytes(), "{name} charge");
        assert!(image(other) == after, "{name} image");
    }
    let mut digest = format!(
        "{r0:?}|{r1_live:?}|f={}|c={}|",
        r.fuel_spent(),
        r.charged_bytes()
    )
    .into_bytes();
    digest.extend(encoded.bytes);
    if let Some(bytes) = after {
        digest.extend(bytes);
    }
    digest
}

fn generate_program(rng: &mut Rng, id: usize) -> String {
    let bin_ops = ["+", "-", "*", "&", "|", "^"];
    let cmp_ops = ["<", "<=", ">", ">=", "===", "!==", "==", "!="];
    let fields = ["a", "b", "c", "d", "e", "f", "g", "h"];
    let n_fields = 2 + rng.pick(7); // 2..=8 fields (covers both inline <=4 and overflow >4)
    let mut obj_lit = String::from("{");
    for (idx, f) in fields.iter().take(n_fields).enumerate() {
        if idx > 0 {
            obj_lit.push_str(", ");
        }
        obj_lit.push_str(&format!("{f}: {}", (idx as i32 + 1) * 3 - (id as i32 % 5)));
    }
    obj_lit.push('}');

    let mut body = String::new();
    body.push_str(&format!(
        "let gState = {};\nconst shared = {obj_lit};\n",
        (id % 17) as i32 - 4
    ));
    body.push_str("const dictProto = { p0: 1, p1: 7, p2: 13 }; delete dictProto.p0;\n");
    body.push_str("const sibBase = { root: 5 };\n");
    body.push_str("function makeClosure(seed) { let c = seed; const k = seed + 2; return (d) => { if (d) c += d; return c + k; }; }\n");
    body.push_str("const fnA = makeClosure(4);\n");
    body.push_str("function* gen(n) { let a = 1; for (let i = 0; i < n; i++) { a += i; yield a; } return a; }\n");
    body.push_str("class Rec { constructor(x) { this.a = x; this.b = x + 1; this.c = x + 2; this.d = x + 3; this.e = x + 4; this.f = x + 5; } }\n");
    body.push_str("const inst = new Rec(3);\n");
    body.push_str("const dictChild = Object.create(dictProto); dictChild.own = 2;\n");

    body.push_str("export function run(round) {\n");
    body.push_str("  let acc = round;\n");
    let loop_iters = 4 + rng.pick(8);
    body.push_str(&format!("  for (let i = 0; i < {loop_iters}; i++) {{\n"));
    for step in 0..4 {
        let op = bin_ops[rng.pick(bin_ops.len())];
        let cmp = cmp_ops[rng.pick(cmp_ops.len())];
        let f_read = fields[rng.pick(n_fields)];
        let f_write = fields[rng.pick(n_fields)];
        let shift = rng.pick(4);
        body.push_str(&format!(
            "    let v{step} = ((acc {op} (i + 1)) | 0) >> {shift};\n"
        ));
        body.push_str(&format!(
            "    if (v{step} {cmp} shared.{f_read}) {{ shared.{f_write} = (shared.{f_write} + 1) & 1023; acc += shared.{f_read}; }} else {{ acc -= 1; }}\n"
        ));
    }
    body.push_str("  }\n");

    // Mix in specialized language features based on RNG
    if rng.pick(2) == 0 {
        body.push_str("  inst.a = (inst.a + round) & 255; inst.f = (inst.f + 3) & 255; acc += inst.a + inst.e + inst.f;\n");
    }
    if rng.pick(2) == 0 {
        body.push_str("  const p = Object.create(sibBase); p.sib = 9; const ch = Object.create(p); ch.x = 1; acc += ch.sib + ch.root + (ch.absent === undefined ? 1 : 0);\n");
    }
    if rng.pick(2) == 0 {
        body.push_str("  acc += dictChild.p1 + dictChild.p2 + dictChild.own;\n");
    }
    if rng.pick(2) == 0 {
        body.push_str("  gState = (gState + fnA(round & 1)) & 4095; acc += gState;\n");
    }
    if rng.pick(3) == 0 {
        body.push_str("  const g = gen(3); let r; while (!(r = g.next()).done) acc += r.value; acc += r.value;\n");
    }
    if rng.pick(3) == 0 {
        body.push_str("  try { if (round === 1) throw new TypeError('t'); acc += 7; } catch (e) { acc += e.message.length; }\n");
    }
    if rng.pick(3) == 0 {
        body.push_str("  const bytes = new Uint8Array(32); bytes.fill(3); bytes[round & 31] = 9; let bsum = 0; for (let i = 0; i < bytes.length; i++) bsum += bytes[i]; acc += bsum;\n");
    }
    if rng.pick(3) == 0 {
        body.push_str("  const vals = [0, -0, NaN, Infinity, null, undefined, true, false, 's', {}, []]; let tc = 0; for (let j = 0; j < vals.length; j++) { if (vals[j]) tc += 1; if (vals[j] == null) tc += 2; if (vals[j] === vals[j]) tc += 4; } acc += tc;\n");
    }
    body.push_str("  const tag = 'k' + String(round);\n");
    body.push_str(
        "  return tag + ':' + String(acc) + ':' + String(shared.a) + ':' + String(gState);\n",
    );
    body.push_str("}\n");
    body
}

#[test]
fn generated_programs_match_safe_live_snapshot_restore_and_fork() {
    let mut rng = Rng(0x5eed_cafe_1189_u64);
    let count = if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
        12
    } else {
        48
    };
    for id in 0..count {
        let src = generate_program(&mut rng, id);
        let (units, code) = compile_with_units(&src);
        let expected = run_with_snapshot_fork_restore(units, &code, Core::Safe);
        let got_all = run_with_snapshot_fork_restore(units, &code, Core::All);
        assert_eq!(
            got_all, expected,
            "generated program #{id} differed on Core::All:\n{src}"
        );

        // Exercise every single individual ablation mode on 1 in 4 generated programs.
        if id % 4 == 0 {
            for core in [
                Core::Regs,
                Core::Fetch,
                Core::Ptrs,
                Core::Value,
                Core::Object,
            ] {
                let got = run_with_snapshot_fork_restore(units, &code, core);
                assert_eq!(
                    got, expected,
                    "generated program #{id} differed on {core:?}:\n{src}"
                );
            }
        }
    }
}

#[test]
fn fuel_cut_sweep_matches_safe_on_every_step() {
    let programs = [
        // Tight loop + bitwise + comparisons + branches + globals + turn strings
        r#"
let g = 5;
export function run(round) {
    let s = 0;
    for (let i = 0; i < 6; i++) {
        let x = (i + round) & 3;
        if (x === 2 || !x) s += g;
        else if (x == null) s += 99;
        else s += i * 2;
    }
    g += 1;
    return "t" + String(s + g);
}
"#,
        // Inline + overflow slots, prototype + sibling + dictionary prototype + absence + store hit
        r#"
const DP = { k0: 1, k1: 2, k2: 3 };
delete DP.k0;
const P = { p: 10 };
const o = { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6 };
const d = Object.create(DP);
export function run(round) {
    o.a = o.a + round;
    o.f = o.f + 1;
    const sp = Object.create(P);
    sp.q = 4;
    const c = Object.create(sp);
    return String(o.a + o.e + o.f + d.k1 + c.p + c.q + (c.none === undefined ? 1 : 0));
}
"#,
        // Closures, cells, upvalues, try/catch unwind, generator suspension
        r#"
function mk() {
    let c = 1;
    const v = 3;
    const inc = () => { c += 1; };
    return (x) => { inc(); return c + v + x; };
}
const f = mk();
function* g() { yield 10; yield 20; return 30; }
export function run(round) {
    let total = f(round);
    const it = g();
    total += it.next().value + it.next().value + it.next().value;
    try {
        if (round === 0) throw "e";
    } catch (err) {
        total += err.length;
    }
    return String(total);
}
"#,
        r#"
const symbol=Symbol('x'), obj={x:3,[symbol]:5};
function read(o,k){return o[k]}
export function run(round){
    let n=0;
    for(let i=0;i<3;i++)n+=read(obj,'x')+read(obj,symbol);
    obj.x=round;
    return String(n);
}
"#,
    ];

    for (idx, src) in programs.iter().enumerate() {
        let (units, code) = compile_with_units(src);
        let (c0, c1, cost) = {
            let mut host = LocalHost;
            let mut r = make_realm(units, Limits::default(), Core::Safe);
            r.load(code.clone()).unwrap();
            r.start_call("__init__", &[], &[], &Shape::Unit, &mut host);
            let c0 = r.fuel_spent();
            r.start_call(
                "run",
                &[Value::Number(0.0)],
                &[Shape::Number],
                &Shape::String,
                &mut host,
            );
            let c1 = r.fuel_spent() - c0;
            let full = r.start_call(
                "run",
                &[Value::Number(1.0)],
                &[Shape::Number],
                &Shape::String,
                &mut host,
            );
            assert!(
                matches!(full, CallOutcome::Settled(Ok(_))),
                "case {idx}: {full:?}"
            );
            (c0, c1, r.fuel_spent() - c0 - c1)
        };
        let warm_total = c0 + c1;
        let min_call = c0.max(c1);

        let warm_snap = |core: Core| {
            let mut host = LocalHost;
            let limits = Limits {
                call_fuel: min_call,
                task_fuel: warm_total,
                ..Default::default()
            };
            let mut r = make_realm(units, limits, core);
            r.load(code.clone()).unwrap();
            r.start_call("__init__", &[], &[], &Shape::Unit, &mut host);
            r.start_call(
                "run",
                &[Value::Number(0.0)],
                &[Shape::Number],
                &Shape::String,
                &mut host,
            );
            let snap = Realm::encode_snapshot(&r.snapshot().unwrap());
            (snap, r.fuel_spent())
        };
        let (snap_safe, spent_safe) = warm_snap(Core::Safe);
        let (snap_all, spent_all) = warm_snap(Core::All);
        assert_eq!(
            snap_all.bytes, snap_safe.bytes,
            "warm snapshot differed on case {idx}"
        );
        assert_eq!(
            spent_all, spent_safe,
            "warm fuel cost differed on case {idx}"
        );

        let run_cut = |core: Core, fuel: u64| {
            let mut host = LocalHost;
            let limits = Limits {
                call_fuel: fuel,
                task_fuel: warm_total + fuel,
                ..Default::default()
            };
            let mut r = make_realm(units, limits, core)
                .restore_in_session(&snap_safe, limits, Some(Default::default()))
                .unwrap()
                .with_core(core);
            r.enable_cut_trace();
            let out = r.start_call(
                "run",
                &[Value::Number(1.0)],
                &[Shape::Number],
                &Shape::String,
                &mut host,
            );
            let msg = match &out {
                CallOutcome::Settled(Ok(v)) => format!("OK:{}", v.text()),
                CallOutcome::Settled(Err(e)) => format!("ERR:{}", r.failure_message(e)),
                CallOutcome::Pending(_) => "PENDING".into(),
            };
            (
                msg,
                r.fuel_spent(),
                r.charged_bytes(),
                r.is_retired(),
                r.cut_frames().to_vec(),
                (!r.is_retired()).then(|| Realm::encode_snapshot(&r.snapshot().unwrap()).bytes),
            )
        };

        for fuel in 0..=cost + 2 {
            let expected = run_cut(Core::Safe, fuel);
            assert_eq!(
                expected.3,
                fuel < cost,
                "case {idx} refusal at {fuel}/{cost}"
            );
            assert_eq!(
                run_cut(Core::All, fuel),
                expected,
                "case {idx} fuel cut {fuel} differed on Core::All"
            );
            // Also sweep all five individual modes on every 7th cut and near boundaries.
            if fuel <= 5 || fuel + 5 >= cost || fuel % 7 == 0 {
                for core in [
                    Core::Regs,
                    Core::Fetch,
                    Core::Ptrs,
                    Core::Value,
                    Core::Object,
                ] {
                    assert_eq!(
                        run_cut(core, fuel),
                        expected,
                        "case {idx} fuel cut {fuel} differed on {core:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn conformance_scenarios_match_safe_and_seed_safe_core() {
    let scenarios = [
        // Object model, getters, frozen, proxies, symbols, NaN, arrays, arguments
        r#"
const s = Symbol("k");
const frozen = Object.freeze({ a: 1, b: 2, c: 3, d: 4, e: 5, f: 6 });
const withGetter = { a: 1, get b() { return this.a * 10; } };
const px = new Proxy({ a: 2 }, { get(t, k) { return k === "a" ? t.a + 5 : 0; } });
function sumArgs() { let t = 0; for (let i = 0; i < arguments.length; i++) t += arguments[i]; return t; }
export function run(round) {
    const o = { a: 1, [s]: 2, c: 3, d: 4, e: 5, f: 6 };
    o.a += round;
    o.f += round;
    let frozenErr = 0;
    try { frozen.a = 9; } catch (_) { frozenErr = 1; }
    const dv = new DataView(new ArrayBuffer(8));
    dv.setUint32(0, 0x7ff80000);
    dv.setUint32(4, 0x12345);
    const nanVal = dv.getFloat64(0);
    return [
        o.a, o[s], o.f, frozen.f, frozenErr, withGetter.b, px.a,
        sumArgs(1, 2, 3, round), Number.isNaN(nanVal),
    ].join(",");
}
"#,
        // Deep recursion, windowed calls, rest args, Map/Set/JSON
        r#"
function fib(n) { return n <= 1 ? n : fib(n - 1) + fib(n - 2); }
function restSum(a, ...rest) { let s = a; for (const x of rest) s += x; return s; }
const m = new Map([["a", 1], ["b", 2]]);
const st = new Set([1, 2, 3]);
export function run(round) {
    m.set("r" + round, round * 3);
    st.add(round + 10);
    const parsed = JSON.parse(JSON.stringify({ x: fib(8), y: restSum(1, 2, 3, 4, round) }));
    return [parsed.x, parsed.y, m.size, st.size].join(",");
}
"#,
        // Heap limit refusal + fuel limit refusal parity
        r#"
export function run(round) {
    const out = [];
    for (let i = 0; i < 50; i++) out.push({ a: i, b: i + 1, c: i + 2, d: i + 3, e: i + 4, f: i + 5 });
    return String(out.length + round);
}
"#,
    ];

    for (idx, src) in scenarios.iter().enumerate() {
        let (units, code) = compile_with_units(src);
        let limits = Limits {
            call_fuel: 500_000,
            heap_bytes: if idx == 2 { 160 << 10 } else { 4 << 20 },
            ..Default::default()
        };
        let expected = run_lifecycle(units, &code, Core::Safe, limits);
        let got = run_lifecycle(units, &code, Core::All, limits);
        assert_eq!(got, expected, "conformance scenario #{idx} differed");
        #[cfg(debug_assertions)]
        {
            let mut host = LocalHost;
            let mut r = make_realm(units, limits, Core::All);
            r.seed(exact_js_vm::Seed::SafeCore);
            assert_eq!(r.core(), Core::Safe);
            r.load(code.clone()).unwrap();
            let _ = r.start_call("__init__", &[], &[], &Shape::Unit, &mut host);
        }
    }
}

/// All accesses of a kind use the same bytecode site, including the first one
/// after a receiver, descriptor, prototype, array length or callee changes.
#[test]
fn changing_sites_match_safe_across_checkpoints() {
    for shapes in [1, 2, 4, 5, 9] {
        let objects = (0..shapes)
            .map(|n| format!("{{p{n}:0,x:{n},f:add}}"))
            .collect::<Vec<_>>()
            .join(",");
        let source = r#"
function add(a){return this.x+a}
function sub(a){return this.x-a}
const os=[OBJECTS], vals=[undefined,null,false,true,0,-0,2147483647,
  2147483648,1.5,NaN,Infinity,'a',Symbol('x'),1n,{},[],add];
function read(o){return o.x}
function write(o,v){o.x=v}
function method(o,v){return o.f(v)}
function element(a,k){return a[k]}
function store(a,k,v){a[k]=v}
export function run(round){
  let sum=0;
  for(let i=0;i<os.length*3;i++){
    const o=os[i%os.length];
    write(o,i+1); sum+=read(o);
    if(i===os.length) o.f=sub;
    sum+=method(o,2);
  }
  const p={x:3}, q={x:7}, o=Object.create(p);
  for(let i=0;i<8;i++){
    if(i===2) Object.setPrototypeOf(o,q);
    if(i===3) write(o,9);
    if(i===4) delete o.x;
    if(i===5) Object.defineProperty(o,'x',{get(){return 11},configurable:true});
    if(i===6) Object.defineProperty(o,'x',{value:13,writable:false});
    const x=read(o); if(x!==[3,3,7,9,7,11,13,13][i]) throw i;
    sum+=x;
  }
  class Base{f(v){return v+1}}
  const left=new Base(),right=new Base();
  for(let i=0;i<12;i++){
    if(i===3)Base.prototype.f=function(v){return v+2};
    if(i===5)left.f=function(v){return v+4};
    if(i===7)delete left.f;
    if(i===9)Object.setPrototypeOf(right,{f(v){return v+8}});
    sum+=method(i&1?left:right,3);
  }
  const arr=[],map=new Map();
  function has(m){return m.has(1)}
  function push(a){return a.push(3)}
  function isArray(a){return Array.isArray(a)}
  for(let i=0;i<5;i++){sum+=push(arr)+(has(map)?1:0)+(isArray(arr)?1:0)}
  const original=Map.prototype.has;
  Map.prototype.has=function(){return true}; sum+=has(map)?8:0;
  Map.prototype.has=original;
  Object.setPrototypeOf(arr,{push(){return 11}});sum+=push(arr);
  Object.defineProperty(map,'has',{get(){return ()=>false}});sum+=has(map)?0:4;
  const sym=Symbol('slot'),other=Symbol('slot'),aKey='k'.repeat(257);
  const keyed={x:2,[sym]:3,[other]:4,[aKey]:5}, inherited={x:9};
  for(let i=0;i<10;i++){
    if(i===4){delete keyed.x;Object.setPrototypeOf(keyed,inherited)}
    if(i===6)Object.defineProperty(keyed,sym,{get(){return 8}});
    for(const k of ['x',sym,other,aKey]){
      sum+=element(keyed,k);
      sum+=k in keyed?4:1;
    }
  }
  for(const key of ['+1','01','1x','-0','００','4294967296']){
    if('abc'[key]!==undefined)throw key;
  }
  if('abc'['0']!=='a'||'abc'['1']!=='b'||'abc'['2']!=='c')throw 9;
  const ctor=function(){}, rhs=function(){}, child=new ctor();
  for(let i=0;i<4;i++){
    const yes=child instanceof ctor, no=child instanceof rhs;
    if(!yes||no)throw i;
  }
  Object.setPrototypeOf(child,rhs.prototype);
  if(child instanceof ctor||!(child instanceof rhs))throw 8;
  Object.defineProperty(rhs,Symbol.hasInstance,{configurable:true,value(v){return v===7}});
  if(child instanceof rhs||!(7 instanceof rhs))throw 9;
  Object.defineProperty(rhs,Symbol.hasInstance,{configurable:true,get(){return v=>v===8}});
  if(7 instanceof rhs||!(8 instanceof rhs))throw 10;
  delete rhs[Symbol.hasInstance];
  if(!(child instanceof rhs)||7 instanceof rhs)throw 11;
  const a=[1,2,3], t=new Uint8Array(3);
  for(const k of [-1,-0,0,1,2,3,4,0.5,NaN,4294967295]){
    store(t,k,257); sum+=element(t,k)===1?3:1;
    sum+=element(a,k)===undefined?1:2;
  }
  const buf=new ArrayBuffer(4,{maxByteLength:8});
  const fixed=new Uint8Array(buf,1,2), tracking=new Uint8Array(buf);
  for(let i=0;i<4;i++){store(fixed,i&1,65+i);sum+=element(tracking,1+(i&1))}
  if(element(fixed,0)!==67)throw 2;
  buf.resize(1);
  if(element(fixed,0)!==undefined||element(tracking,1)!==undefined)throw 3;
  store(fixed,0,9);buf.resize(4);
  if(element(fixed,0)!==0||element(tracking,1)!==0)throw 4;
  store(tracking,1,7);if(element(fixed,0)!==7)throw 5;
  const moved=buf.transfer();
  if(element(fixed,0)!==undefined||element(tracking,1)!==undefined)throw 6;
  if(element(new Uint8Array(moved),1)!==7)throw 7;
  for(let i=0;i<vals.length;i++){
    const v=vals[i]; store(a,1,v); write(os[0],v);
    if(!Object.is(element(a,1),v)||!Object.is(read(os[0]),v)) throw i;
    if(typeof v==="number" && v===1.5 && v+2!==3.5)throw i;
    sum+=(v===v?1:2)+(v?4:8);
  }
  a.length=1; if(element(a,1)!==undefined)throw 1;
  delete a[0]; if(element(a,0)!==undefined)throw 2;
  function lengthOf(x){return x.length}
  const sparse=[]; sparse[1000000]=3;
  for(const x of [a,t,sparse,{length:4},'abc']){
    sum+=lengthOf(x);
    if(Array.isArray(x)){x.length=0;sum+=lengthOf(x)}
  }
  return String(sum+round);
}"#
        .replace("OBJECTS", &objects);
        let (units, code) = compile_with_units(&source);
        let reference = run_lifecycle(units, &code, Core::Safe, Limits::default());
        assert_eq!(reference.turns.len(), 4, "{:?}", reference.turns);
        assert!(reference.turns.iter().all(|turn| !turn.contains(":err:")));
        assert_eq!(
            run_lifecycle(units, &code, Core::All, Limits::default()),
            reference,
            "{shapes} receiver shapes"
        );
        assert_eq!(
            run_with_snapshot_fork_restore(units, &code, Core::All),
            run_with_snapshot_fork_restore(units, &code, Core::Safe),
            "{shapes} receiver shapes across checkpoints"
        );
    }
}

#[test]
fn operands_keep_their_kind_through_computation_and_calls() {
    let identity_ops = [
        "x",
        "cell(x)",
        "rethrow(x)",
        "rest(0,x)",
        "field(x).v",
        "new C(x).x",
        "pass(x)",
        "box.x=x",
        "array[0]=x",
        "(box[key]=x,box[key])",
        "globalValue(x)",
        "new Derived(x).fromBase()",
        "recursiveValue(x)",
        "yielded(x)",
        "firstValue(x)",
        "[,,x][2]",
    ];
    let ops = [
        "!x",
        "typeof x",
        "+x",
        "-x",
        "~x",
        "x + 1",
        "x - 1",
        "x * 2",
        "x / 2",
        "x % 2",
        "x < 1",
        "x >= 1",
        "x === y",
        "x == y",
        "x & 7",
        "x | 1",
        "x ^ 3",
        "x << 2",
        "x >>> 1",
        "x >> 1",
        "x <= y",
        "x > y",
        "++x",
        "--x",
        "x instanceof C",
        "'x' in x",
        "delete box[key]",
        "[x,...[y]][0]",
        "({...x}).x",
        "wmap(x)",
        "(bytes[0]=x,bytes[0])",
        "String(x).charCodeAt(0)",
        "x ? y : x",
        "x.x",
        "x[0]",
        "x(y)",
        "pass.call(x,y)",
        "x + 2n",
        "/xy/.test(x)",
        "new TypeError(x).message",
        "String(x).slice(0,2)",
        "view.setFloat64(0,x)",
        "view.getFloat64(0)",
        "new C(y) instanceof x",
    ];
    let functions = identity_ops
        .iter()
        .chain(&ops)
        .map(|op| format!("(x,y)=>({op})"))
        .collect::<Vec<_>>()
        .join(",");
    let source = r#"
const key=Symbol('field'), box={}, array=[0];
function pass(x){return x}
function rest(...args){return args[1]}
function cell(value){let x;const read=()=>x;x=value;return read()}
function rethrow(value){try{throw value}catch(e){return e}}
function field(value){return {get v(){return value}}}
const map=new WeakMap(),bytes=new Uint8Array(1);
function wmap(value){map.set(value,1);return map.get(value)}
async function* asyncSequence(){yield 1}
function* sequence(){yield 1}
let stored;
function globalValue(x){stored=x;return stored}
function recursiveValue(x){
  const read=function again(n){return n?again(n-1):x};
  return read(1);
}
function* single(x){yield x}
function yielded(x){return single(x).next().value}
function firstValue(x){for(const box of new Set([{x}]))return box.x}
const view=new DataView(new ArrayBuffer(8));
class C{constructor(x){this.x=x}get field(){return this.x}}
class Derived extends C{constructor(x){super(x)}fromBase(){return super.field}}
const vals=[undefined,null,false,true,-0,0,2147483647,-2147483648,
  1.5,2**32,NaN,Infinity,-Infinity,'xy',key,1n,pass,{},[1],new C(),
  new Map(),new Set(),new WeakMap(),new Uint8Array([7]),new ArrayBuffer(3),
  new Date(0),new Error('e'),sequence(),Object.create(null),new Proxy({x:2},{}),
  C,pass.bind(null),Object(3),new WeakSet(),Promise.resolve(2),[1].values(),
  asyncSequence(),new DataView(new ArrayBuffer(8)),Array.isArray,
  new Uint16Array([257]),Symbol.iterator,/xy/];
const ops=[OPS];
export function run(round){
  let sum=0;
  // Warm the same sites before the checkpoint. Each continuation runs the matrix.
  const stride=round===0?8:1;
  for(let i=0;i<vals.length;i+=stride){
    const x=vals[i];let next=i+round;
    for(let j=0;j<ops.length;j++){
      const y=vals[next++%vals.length],op=ops[j];
      let code,v,returned=false;
      try{v=op(x,y);returned=true;code=(v===x?1:2)+(Object.is(v,-0)?4:0)+(v?8:0);
        if(typeof v==='number')code+=(v|0)&255;
        if(typeof v==='string')code+=v.length;
      }catch(e){code=e.name==='TypeError'?32:64}
      if(j<IDENTITIES && (!returned||!Object.is(v,x)))throw "identity "+j+"/"+i;
      sum=(sum*31+code)|0;
    }
  }
  return String(sum);
}"#
    .replace("OPS", &functions)
    .replace("IDENTITIES", &identity_ops.len().to_string());
    let (units, code) = compile_with_units(&source);
    assert_eq!(
        run_with_snapshot_fork_restore(units, &code, Core::All),
        run_with_snapshot_fork_restore(units, &code, Core::Safe)
    );
}
