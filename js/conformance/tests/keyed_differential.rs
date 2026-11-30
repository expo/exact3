//! A generated differential of the keyed and receiver-kind caches (LLP 1189
//! §12.4, I1.9): each program runs statement by statement in a realm that
//! takes every remembered answer and in one that refuses them all
//! (`Realm::refuse_remembered`), and after every statement both must give
//! the same answer, logged effects, fuel, charged bytes and image digest.
//!
//! What each cache assumes stays fixed, and what changes it here between
//! two reads at the same sites:
//! - a computed read or `in` on an ordinary object, by the receiver's shape
//!   and the key's value word: the receiver's shape (an added, deleted or
//!   re-added key), its prototype (`Object.setPrototypeOf`), a key added to,
//!   redefined on or deleted from any prototype (the epoch), the key's
//!   record moving (a collection, which advances the string generation), and
//!   a key no shape named given a name elsewhere;
//! - a computed store that adds a field: the same, with a setter, a
//!   read-only key or `preventExtensions` and `freeze` on the receiver;
//! - a read on an array, map or set by its kind: the kind's prototype
//!   changed (a method replaced, deleted, made a getter, a key deleted
//!   before it), the receiver given an own property or another prototype,
//!   and a collection; reads on generators, which stay on the general path,
//!   beside them (a generator's own prototype given a key or another
//!   prototype, a generator of another function);
//! - a built-in function's own slot: the slot replaced or deleted.
//!
//! Each change sits between two rounds of reads in one turn, since a turn
//! begins a string generation. The blocking pass runs `SHORT` programs; the
//! hourly pass
//! (`EXACT_JS_KEYED_DIFFERENTIAL=<programs>`, `--ignored`) runs more.
#![cfg(debug_assertions)]
use exact_js_compile::compile_and_verify;
use exact_js_conformance::LocalHost;
use exact_js_syntax::Mode;
use exact_js_typed_arrays::TypedArrays;
use exact_js_vm::Realm;
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, Shape, Value};

const PRELUDE: &str = "let log = [];
const sy = Symbol('sy'), sz = Symbol('sz');
const K = ['a', 'b', 'c', 'kq', 'zz', sy, sz];
function show(v) {
    if (typeof v === 'symbol') return v.toString();
    if (typeof v === 'function') return 'fn:' + v.name;
    if (v !== null && typeof v === 'object') return 'obj';
    return String(v);
}
function caught(e) { return 'throw ' + (e && e.constructor && e.constructor.name); }
function rk(x, k) { return x[k]; }
function hk(x, k) { return k in x; }
function sk(x, k, v) { x[k] = v; return x; }
function mk(k, v) { const o = {a: 1}; o[k] = v; return Object.keys(o).length + ':' + show(o[k]); }
function ap(a) { return a.push; }
function al(a) { return a.length; }
function mh(m) { return m.has; }
function sh(s) { return s.add; }
function gn(g) { return g.next; }
function ai(a) { return a[Symbol.iterator]; }
function ia(f) { return f.isArray; }
function* gen() { yield 1; }
function* gen2() { yield 2; }
Object.setPrototypeOf(gen2.prototype, {next: function g2next() {}});
function junk(n) { let x; for (let i = 0; i < n; i++) x = {i, b: [i, i], c: 'j' + i}; return x.i; }
const p0 = {kq: 'pq'};
let o0 = {a: 1, b: 2}, o1 = {a: 1}, o2 = Object.create(p0), arr = [1, 2, 3];
let m0 = new Map([[1, 2]]), s0 = new Set([1]), g0 = gen(), g1 = gen();
Array.prototype[sz] = 'asz';
Array.prototype.tail = 'atail';
let dk = String.fromCharCode(97);
function reads() {
    const out = [];
    for (let i = 0; i < 3; i++) {
        const fk = String.fromCharCode(97 + i);
        out.push(show(rk(o0, fk)), show(hk(o0, fk)), show(rk(o0, dk)), mk(dk, i), mk(fk, i));
        for (const k of K) {
            out.push(show(rk(o0, k)), show(rk(o2, k)), show(hk(o1, k)));
            out.push(mk(k, i));
        }
        out.push(show(rk(o1, 'a')), show(rk(o2, 'kq')), show(hk(o0, 'b')));
        out.push(show(ap(arr)), show(al(arr)), show(mh(m0)), show(sh(s0)));
        out.push(show(gn(g0)), show(gn(g1)), show(ai(arr)), show(ia(Array)));
        out.push(show(rk(arr, sz)), show(hk(arr, sz)), show(rk([], sy)));
        out.push(show(ap([])), show(mh(new Map())), show(gn(gen())), show(gn(gen2())));
    }
    return out.join(',');
}
";

/// Changes between reads: shapes, prototypes, kinds' prototypes, accessors,
/// integrity, and collections that move every record.
const CHANGES: &[&str] = &[
    "o0.n = 1;",
    "delete o0.a;",
    "o0.a = 5;",
    "delete o1.a; o1.a = 2;",
    "o1.c = 3;",
    "p0.zz = 'pz';",
    "delete p0.kq;",
    "p0[sy] = 'psy';",
    "Object.setPrototypeOf(o2, {kq: 'other', c: 'oc'});",
    "Object.setPrototypeOf(o1, p0);",
    "Object.setPrototypeOf(o0, null);",
    "Object.defineProperty(Object.prototype, 'c', {set(v) { log.push('set' + v); }, configurable: true});",
    "Object.defineProperty(Object.prototype, 'b', {value: 'ob', writable: false, configurable: true});",
    "Object.defineProperty(Object.prototype, sz, {get() { log.push('gsz'); return 'gz'; }, configurable: true});",
    "delete Object.prototype.c; delete Object.prototype.b; delete Object.prototype[sz];",
    "Object.prototype.zz = 'opz';",
    "delete Object.prototype.zz;",
    "Object.preventExtensions(o1);",
    "Object.freeze(o0);",
    "Array.prototype.push = function mine() { return 'custom'; };",
    "delete Array.prototype.push;",
    "Object.defineProperty(Array.prototype, 'push', {get() { log.push('gp'); return function got() {}; }, configurable: true});",
    "Map.prototype.has = function mhas() { return 'mh'; };",
    "delete Map.prototype.has;",
    "Set.prototype.add = function sadd() {};",
    "Object.setPrototypeOf(arr, {push: function own() {}});",
    "arr.extra = 1;",
    "arr.length = 1;",
    "arr = [9, 8];",
    "Array.prototype[Symbol.iterator] = function* it() { yield 'x'; };",
    "delete Array.prototype[Symbol.iterator];",
    "delete Array.prototype.pop; delete Array.prototype.map;",
    "delete Array.prototype[sz];",
    "Array.prototype[sy] = 'asy';",
    "Object.getPrototypeOf(g0).next = function gnext() {};",
    "Object.setPrototypeOf(g1, {next: function other() {}});",
    "Object.getPrototypeOf(Object.getPrototypeOf(g0)).next = function deep() {};",
    "Object.setPrototypeOf(Object.getPrototypeOf(g0), {next: function swapped() {}});",
    "Object.getPrototypeOf(g0).other = 1;",
    "delete Object.getPrototypeOf(Object.getPrototypeOf(g0)).next;",
    "Array.isArray = function isa() {};",
    "delete Array.isArray;",
    "m0 = new Map(); s0 = new Set();",
    "const t = {}; t.zz = 1; t.kq = 2; t[sz] = 3; log.push(t.zz);",
    "junk(40000);",
    "junk(40000); o0 = {a: 1, b: 2};",
    "dk = String.fromCharCode(97 + (dk.charCodeAt(0) - 96) % 3); junk(40000);",
];

#[derive(Clone, Debug)]
struct Program {
    statements: Vec<String>,
}

impl Program {
    fn source(&self) -> String {
        let mut out = String::from(PRELUDE);
        out.push_str("const S = [\n() => reads(),\n");
        // Each change sits between two rounds of reads in one turn, so the
        // second meets what the first remembered.
        for statement in &self.statements {
            out.push_str("() => { const before = reads(); ");
            out.push_str(statement);
            out.push_str(" return before + '|' + reads(); },\n");
        }
        out.push_str(
            "];\nexport function main(i) { const f = S[i]; let a; \
             try { a = f(); } catch (e) { a = caught(e); } \
             return a + '#' + log.splice(0).join(','); }\n",
        );
        out
    }
}

/// The answer, fuel, charge and image digest after a statement: every
/// turn ends in a realm that takes a snapshot.
type Reading = (String, u64, usize, Result<[u8; 32], String>);

fn run(code: &exact_js_vm::VerifiedBytecode, statements: usize, refuse: bool) -> Vec<Reading> {
    let limits = Limits {
        call_fuel: 400_000_000,
        ..Limits::default()
    };
    let mut realm = Realm::with_builtins(limits, Default::default(), &TypedArrays);
    if refuse {
        realm.refuse_remembered();
    }
    realm.load(code.clone()).unwrap();
    let mut readings = vec![];
    for i in 0..=statements {
        let fuel = realm.fuel_spent();
        let args = [Value::Number(i as f64)];
        let answer = match realm.start_call(
            "main",
            &args,
            &[Shape::Number],
            &Shape::String,
            &mut LocalHost,
        ) {
            CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
            other => format!("{other:?}"),
        };
        let fuel = realm.fuel_spent() - fuel;
        let digest = realm
            .snapshot()
            .map(|snapshot| Realm::encode_snapshot(&snapshot).digest)
            .map_err(|e| format!("{e:?}"));
        readings.push((answer, fuel, realm.charged_bytes(), digest));
        if realm.is_retired() {
            break;
        }
    }
    readings
}

fn failure(program: &Program) -> Option<String> {
    let source = program.source();
    let code = match compile_and_verify::<Realm>(&source, Mode::Module, &Default::default()) {
        Ok((_, code)) => code,
        Err(e) => panic!("{e:?}\n{source}"),
    };
    let on = run(&code, program.statements.len(), false);
    let off = run(&code, program.statements.len(), true);
    // Every statement and the first round run, each to a snapshot.
    let readings = program.statements.len() + 1;
    for (side, run) in [("remembered", &on), ("refused", &off)] {
        if run.len() != readings {
            return Some(format!("{side}: {} readings of {readings}", run.len()));
        }
        if let Some((i, (.., Err(e)))) = run.iter().enumerate().find(|(_, r)| r.3.is_err()) {
            return Some(format!("{side}: statement {i} left no snapshot: {e}"));
        }
    }
    for (i, (a, b)) in on.iter().zip(&off).enumerate() {
        if a != b {
            return Some(format!(
                "statement {i}: remembered ({:?}, fuel {}, charge {}) against refused ({:?}, \
                 fuel {}, charge {}), digests equal: {}",
                a.0,
                a.1,
                a.2,
                b.0,
                b.1,
                b.2,
                a.3 == b.3
            ));
        }
    }
    None
}

/// splitmix64.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

fn generate(rng: &mut Rng, length: usize) -> Program {
    let statements = (0..length)
        .map(|_| CHANGES[(rng.next() % CHANGES.len() as u64) as usize].to_owned())
        .collect();
    Program { statements }
}

const SHORT: usize = 12;

fn generated(seed: u64, programs: usize) -> Vec<String> {
    let mut rng = Rng(seed);
    let mut failures = vec![];
    for n in 0..programs {
        let program = generate(&mut rng, 8);
        if let Some(failure) = failure(&program) {
            failures.push(format!(
                "program {n} of seed {seed}: {failure}\n{}",
                program.statements.join("\n")
            ));
        }
    }
    failures
}

/// Every change, alone, between two rounds of reads.
#[test]
fn each_change_between_two_reads_matches_the_refused_realm() {
    let failures: Vec<String> = CHANGES
        .iter()
        .filter_map(|change| {
            let program = Program {
                statements: vec![change.to_string(), "junk(10);".to_owned()],
            };
            failure(&program).map(|failure| format!("{change}: {failure}"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Seeded: two realms that retire on the same statement give equally
/// short readings, alike in every one they have; the check refuses them.
#[test]
fn seeded_two_realms_retiring_alike_are_refused() {
    let program = Program {
        statements: vec![
            "const big = []; for (;;) big.push('x'.repeat(1 << 22) + big.length);".to_owned(),
            "junk(10);".to_owned(),
        ],
    };
    let found = failure(&program).unwrap_or_default();
    assert!(found.contains("readings of 3"), "{found}");
}

#[test]
fn generated_changes_match_the_refused_realm() {
    let failures = generated(1, SHORT);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
#[ignore = "the hourly pass"]
fn many_generated_changes_match_the_refused_realm() {
    let programs = std::env::var("EXACT_JS_KEYED_DIFFERENTIAL")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(500);
    let failures = generated(2, programs);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
