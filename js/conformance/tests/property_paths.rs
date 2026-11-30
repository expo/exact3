//! A generated family of property accesses (LLP 1189 §12.4, the property
//! path): reads of own, overflow, inherited and absent names, computed keys,
//! `in`, `instanceof`, stores of existing and new names, deletion, and the
//! prototype, getter and `@@hasInstance` changes that must end a remembered
//! answer, over small and large literals, objects grown by stores, class
//! instances, getters and setters and a proxy on the prototype, dictionary
//! prototypes (a deletion, and a class's many symbol-keyed methods), frozen and
//! read-only properties, dictionary objects, a sparse long array,
//! `arguments`, symbol keys, a non-canonical NaN, prototypes of one shape
//! with the same and with another parent, an object a module keeps
//! across calls, and (for one setup in four) reads that recurse past the
//! frame limit. Each case runs three rounds at the same sites, changing the
//! object or its prototype between them, in a realm that takes every path
//! of this design and in one seeded to take the paths before it (names
//! compared by their bytes, every shape walked, the span answering inline
//! slots alone, a prototype entry answering only for the prototype it
//! recorded, a dictionary prototype ending what a site remembers, every
//! store taking the general path, `instanceof` looking up its handler and
//! `prototype` at every check, a computed key walked at every read); both
//! must give the same answer or error,
//! fuel and charge at the turn's end, then again in the realm the image
//! restores, in a fork at the turn boundary and in the live realm, with warm
//! caches. Under collection stress (`EXACT_JS_GC_STRESS=1`) it runs one case
//! in nine, rotating through the setups. A seed that skips a remembered
//! walk's fuel, one that skips a name's length payment, one that answers an
//! absence without its epoch, one that takes a prototype of the recorded
//! one's shape whatever its parent, one that reads a dictionary holder's slot as a
//! shaped object's, one that stores into a frozen or read-only object's
//! remembered slot, one that keeps an `instanceof` check after a prototype
//! it visited changed and one that reads a remembered computed key through
//! a prototype without its epoch are each refused.
#![cfg(debug_assertions)]
use exact_js_compile::compile_and_verify;
use exact_js_conformance::LocalHost;
use exact_js_syntax::Mode;
use exact_js_typed_arrays::TypedArrays;
use exact_js_vm::{Realm, Seed};
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, Shape};

const PRELUDE: &str = "let log = [];
class K { constructor() { this.k = 1; } }
function F() {}
const kept = {a: 1, b: 2, c: 3, d: 4, e: 5, f: 6};
const base = {t: 'bt'};
const DP = {a: 'pa', b: 'pb', c: 'pc', e: 'pe', m() { return 'm'; }};
delete DP.a;
class D { m() { return 'dm'; } get g() { return 'dg'; } }
for (let i = 0; i < 20; i++) D.prototype[Symbol('s' + i)] = i;
D.prototype.e = 'de';
class E extends D { constructor() { super(); this.a = 1; this.b = 2; } }
function show(v) {
    if (typeof v === 'symbol') return v.toString();
    if (typeof v === 'number' && v !== v) return 'NaN';
    return String(v);
}
";

/// Setups: each defines `o` in the round's function.
const SETUPS: &[(&str, &str)] = &[
    ("small", "const o = {a: 1, b: 'x'};"),
    (
        "overflow",
        "const o = {a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8};",
    ),
    (
        "grown",
        "const o = {}; o.a = 1; o.b = 2; o.c = 3; o.d = 4; o.e = 5; o.f = 6;",
    ),
    (
        "class",
        "class C extends K { constructor() { super(); this.a = 1; this.b = 2; this.c = 3; \
         this.d = 4; this.e = 5; } m() { return this.e; } get g() { return this.a + 100; } } \
         const o = new C();",
    ),
    (
        "accessors",
        "const P = { get a() { return 'ga'; }, set zz(v) { log.push('sz' + v); }, e: 'pe', \
         get t() { throw new Error('getter'); } }; const o = Object.create(P); o.b = 2;",
    ),
    (
        "proxy",
        "const P = new Proxy({e: 'pe'}, { get(t, k, r) { return typeof k === 'string' ? 'px' + k \
         : undefined; }, has(t, k) { return k === 'e'; }, set(t, k, v, r) { log.push('ps' + \
         String(k)); return true; } }); const o = Object.create(P); o.a = 1;",
    ),
    (
        "frozen",
        "const o = Object.freeze({a: 1, b: 2, c: 3, d: 4, e: 5, f: 6});",
    ),
    (
        "readonly",
        "const o = {a: 1, b: 2, c: 3, d: 4, e: 5}; Object.defineProperty(o, 'e', {value: 'ro', \
         writable: false, configurable: true}); Object.defineProperty(o, 'b', {get() { return \
         'gb'; }, configurable: true});",
    ),
    (
        "deleted",
        "const o = {a: 1, b: 2, c: 3, d: 4, e: 5, f: 6}; delete o.c;",
    ),
    (
        "many",
        "const o = {}; for (let i = 0; i < 70; i++) o['k' + i] = i; o.a = 1; o.e = 5;",
    ),
    (
        "array",
        "const o = [1, 2, 3]; o[100000] = 4; o.a = 1; o.e = 5;",
    ),
    (
        "arguments",
        "const o = (function () { return arguments; })(1, 'a', 3);",
    ),
    (
        "symbols",
        "const s = Symbol('s'); const o = {a: 1, [s]: 2, e: 5}; o[Symbol.iterator] = 1;",
    ),
    (
        "nan",
        "const dv = new DataView(new ArrayBuffer(8)); dv.setUint32(0, 0x7ff80000); \
         dv.setUint32(4, 0x12345); const o = {a: dv.getFloat64(0), b: 2, c: 3, d: 4, e: \
         dv.getFloat64(0)};",
    ),
    ("kept", "const o = kept;"),
    (
        "instance",
        "const o = new K(); o.a = 1; o.b = 2; o.c = 3; o.d = 4; o.e = 5;",
    ),
    ("dictproto", "const o = Object.create(DP); o.x = 1;"),
    ("symbolproto", "const o = new E();"),
    (
        "siblings",
        "const P = Object.create(round === 2 ? {zz: 'b2', e: 'be'} : base); P.e = 'pe'; P.b = \
         'pb'; const o = Object.create(P); o.a = 1;",
    ),
];

/// Accesses: each reads or changes `o` in round `round`.
const ACCESSES: &[(&str, &str)] = &[
    (
        "own",
        "return show(o.a) + ',' + show(o.e) + ',' + show(o.b);",
    ),
    ("absent", "return show(o.zz) + show(o.yy) + show(o.e);"),
    (
        "method",
        "return typeof o.toString + typeof o.hasOwnProperty + typeof o.m;",
    ),
    (
        "computed",
        "const k = round === 1 ? 'e' : 'a'; return show(o[k]) + show(o['z' + round]) + \
         show(o[round]);",
    ),
    (
        "in",
        "return ('a' in o) + ',' + ('zz' in o) + ',' + ('e' in o) + ',' + (0 in o);",
    ),
    (
        "instanceof",
        "if (round === 1) Object.defineProperty(K, Symbol.hasInstance, {value: () => true, \
         configurable: true}); if (round === 2) delete K[Symbol.hasInstance]; return (o \
         instanceof Object) + ',' + (o instanceof Array) + ',' + (o instanceof K) + ',' + (o \
         instanceof F);",
    ),
    (
        "keyed",
        "const p = Object.getPrototypeOf(o); const b = String.fromCharCode(98); const sy = \
         Symbol.iterator; if (round === 1 && p) { const v = p.b; delete p.b; p.b = v === \
         undefined ? 'nb' : v; } return show(o[b]) + show(o['e' + '']) + show(typeof o[sy]) + \
         show(o[String.fromCharCode(122, 122)]) + show(o[Symbol.toPrimitive]);",
    ),
    (
        "construct",
        "const z = new F(); new K(); if (round === 1) { F.zz = round; K.yy = round; } if \
         (round === 2) F.prototype = {fresh: round}; const a = new F(); const b = new K(); \
         return show(Object.getPrototypeOf(a) === F.prototype) + ',' + show(z instanceof F) + \
         ',' + show(b instanceof K) + ',' + show(b.k);",
    ),
    (
        "constructors",
        "if (round === 1) F.prototype = {fresh: 1}; if (round === 2) delete \
         Function.prototype.apply; const B = F.bind(null); const t = (c) => { try { return o \
         instanceof c; } catch (e) { return e.constructor.name; } }; return t(F) + ',' + t(B) + \
         ',' + (Object.create(F.prototype) instanceof F) + ',' + t({}) + ',' + (1 instanceof F) \
         + ',' + t(new Proxy(F, {})) + ',' + t(K) + ',' + (new K() instanceof K) + ',' + \
         t(Date) + t(Map) + t(Object) + (round === 1 ? (Map.extra = 1) : 0) + t(Map);",
    ),
    (
        "store",
        "o.a = round; o.e = 'w' + round; return show(o.a) + show(o.e);",
    ),
    (
        "add",
        "o['n' + (round % 2)] = round; o.zz = round; return show(o.zz) + ',' + \
         Object.keys(o).length;",
    ),
    (
        "delete",
        "delete o.b; return show(o.b) + ',' + ('b' in o) + ',' + show(o.e);",
    ),
    (
        "prototype",
        "const p = Object.getPrototypeOf(o); if (round === 1) p.zz = 'pz'; if (round === 2) \
         delete p.zz; return show(o.zz) + show(o.e);",
    ),
    (
        "reparent",
        "if (round === 1) Object.setPrototypeOf(o, {zz: 'np', e: 'npe'}); return show(o.zz) + \
         show(o.e) + show(o.a);",
    ),
    (
        "getter",
        "if (round === 1) Object.defineProperty(o, 'e', {get() { return 'ge'; }, configurable: \
         true}); if (round === 2) Object.defineProperty(o, 'e', {value: 'de', writable: true, \
         configurable: true}); return show(o.e);",
    ),
    (
        "keys",
        "return Object.keys(o).length + ':' + Object.keys(o).slice(0, 8).join();",
    ),
    (
        "throws",
        "try { return show(o.zz.q); } catch (e) { return e.constructor.name + ':' + \
         String(e.stack).length; } finally { log.push('f'); }",
    ),
    ("thrower", "return show(o.t) + show(o.e);"),
    (
        "depth",
        "const r = (n) => (n ? (o.a === undefined ? 1 : 2) + r(n - 1) : 0); let d = r(50); \
         try { d += r(20000); } catch (e) { d += ':' + e.constructor.name + ':' + \
         String(e.stack).length; } return d;",
    ),
    (
        "alias",
        "const AP = [].constructor.prototype; const OP = ({}).constructor.prototype; if (round \
         === 1) { AP.e = 'ae'; OP.zz = 'oz'; } if (round === 2) { delete AP.e; delete OP.zz; } \
         return show(o.e) + show(o.zz);",
    ),
];

fn module(setup: &str, access: &str) -> String {
    format!(
        "{PRELUDE}
function round(round) {{ {setup} {access} }}
export function main() {{
    log = [];
    const out = [];
    for (let i = 0; i < 3; i++) {{
        try {{ out.push(round(i)); }} catch (e) {{ out.push('throw ' + e.constructor.name + ':' + e.message); }}
    }}
    return out.join('|') + '#' + log.join();
}}"
    )
}

type Reading = (String, u64, usize);

/// The answer, fuel and turn-end charge of `main` in a realm with `seeds`,
/// then of `main` again in the realm its image restores, in its fork and in
/// itself, with warm caches.
fn readings(code: &exact_js_vm::VerifiedBytecode, seeds: &[Seed]) -> [Reading; 4] {
    let limits = Limits {
        call_fuel: 50_000_000,
        ..Limits::default()
    };
    let seed = |realm: &mut Realm| {
        for &seed in seeds {
            realm.seed(seed);
        }
    };
    let mut realm = Realm::with_builtins(limits, Default::default(), &TypedArrays);
    seed(&mut realm);
    realm.load(code.clone()).unwrap();
    let run = |realm: &mut Realm| {
        let before = realm.fuel_spent();
        let answer = match realm.start_call("main", &[], &[], &Shape::String, &mut LocalHost) {
            CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
            other => format!("{other:?}"),
        };
        (answer, realm.fuel_spent() - before, realm.charged_bytes())
    };
    let live = run(&mut realm);
    let snapshot = realm.snapshot().unwrap();
    let image = Realm::encode_snapshot(&snapshot);
    let mut restored = realm.restore_in_session(&image, limits, None).unwrap();
    seed(&mut restored);
    let mut fork = Realm::fork(&snapshot).unwrap();
    seed(&mut fork);
    let again = run(&mut restored);
    let forked = run(&mut fork);
    let warm = run(&mut realm);
    [live, again, forked, warm]
}

const BEFORE: &[Seed] = &[
    Seed::NameBytes,
    Seed::ShapeWalk,
    Seed::SpanReads,
    Seed::PrototypeIdentity,
    Seed::DictionaryPrototypes,
    Seed::GeneralStores,
    Seed::InstanceLookups,
    Seed::KeyedWalk,
];

/// Each case's module and its readings in the realm seeded to take the
/// paths before this design's.
fn cases() -> Vec<(String, exact_js_vm::VerifiedBytecode, [Reading; 4])> {
    let stride = if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
        9
    } else {
        1
    };
    let mut out = vec![];
    let mut per_setup = vec![0; SETUPS.len()];
    for (s, (setup_name, setup)) in SETUPS.iter().enumerate() {
        for (a, (access_name, access)) in ACCESSES.iter().enumerate() {
            // Recursion to the frame limit runs for one setup in four.
            let deep = *access_name == "depth" && s % 4 != 0;
            if deep || (s + a) % stride != 0 {
                continue;
            }
            per_setup[s] += 1;
            let source = module(setup, access);
            let (_, code) =
                compile_and_verify::<Realm>(&source, Mode::Module, &Default::default()).unwrap();
            let before = readings(&code, BEFORE);
            assert!(
                before[1] == before[2] && before[1] == before[3],
                "{setup_name} {access_name}: restored, forked and live differ: {before:?}"
            );
            out.push((format!("{setup_name} {access_name}"), code, before));
        }
    }
    assert!(per_setup.iter().all(|&n| n > 0), "setups run {per_setup:?}");
    out
}

/// The cases whose rounds include an error, and those whose readings under
/// `seeds` differ from the paths before.
fn family(
    cases: &[(String, exact_js_vm::VerifiedBytecode, [Reading; 4])],
    seeds: &[Seed],
) -> (usize, Vec<String>) {
    let (mut errors, mut differ) = (0, vec![]);
    for (name, code, before) in cases {
        let now = readings(code, seeds);
        errors += usize::from(now[0].0.contains("throw ") || now[0].0.contains("Error:"));
        if now != *before {
            differ.push(format!("{name}: {now:?} against {before:?}"));
        }
    }
    (errors, differ)
}

#[test]
fn seeded_property_paths_match_the_paths_before() {
    let cases = cases();
    let (errors, differ) = family(&cases, &[]);
    eprintln!(
        "{} cases, {errors} with an error, {} differ",
        cases.len(),
        differ.len()
    );
    assert!(differ.is_empty(), "{}", differ.join("\n"));
    if std::env::var_os("EXACT_JS_GC_STRESS").is_some() {
        assert!(
            cases.len() >= 25 && errors > 0,
            "{errors} of {}",
            cases.len()
        );
        return;
    }
    assert!(
        cases.len() + SETUPS.len() * 3 / 4 == SETUPS.len() * ACCESSES.len()
            && errors >= 20
            && errors + 100 <= cases.len(),
        "{errors} of {}",
        cases.len()
    );
    for seed in [
        Seed::WalkUnpaid,
        Seed::NameUnpaid,
        Seed::SpanAbsenceUnguarded,
        Seed::SiblingParent,
        Seed::DictionarySlotShaped,
        Seed::StoreUnchecked,
        Seed::InstanceChainUnchecked,
        Seed::PrototypeReadUnchecked,
        Seed::KeyedUnguarded,
    ] {
        let (_, differ) = family(&cases, &[seed]);
        eprintln!(
            "{seed:?}: {} differ, first {:?}",
            differ.len(),
            differ.first()
        );
        assert!(!differ.is_empty(), "{seed:?} is not refused");
    }
}
