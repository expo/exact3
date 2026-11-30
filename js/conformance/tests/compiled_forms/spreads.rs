//! Object literals with spreads (LLP 1189 §12.5, stage C3): every kind of
//! source (ordinary objects with plain, numeric and symbol keys, accessors,
//! hidden and frozen properties, instances, proxies, arrays, primitives)
//! spread into every position of a literal, among named, computed, repeated
//! and accessor properties, and read every way a program can read the
//! result and tell it from its source.
use super::harness::module;

/// Expressions for the source `s`.
const SOURCES: &[&str] = &[
    "{ a: 1, b: 2 }",
    "{}",
    "{ b: 2, a: 1, 0: 'zero', 10: 'ten', 2: 'two' }",
    "{ [Symbol.for('s')]: 1, a: 2, [Symbol.iterator]: 3, b: 4 }",
    "{ get a() { log += 'ga'; return 'got'; }, b: 2 }",
    "{ a: 1, set b(v) { log += 'sb'; } }",
    "Object.defineProperty({ a: 1, b: 2 }, 'a', { enumerable: false })",
    "Object.defineProperty({ b: 2 }, 'a', { get() { log += 'G'; return 5; }, enumerable: true })",
    "Object.defineProperty({ b: 2 }, 'a', { value: 7, writable: false, enumerable: true })",
    "Object.freeze({ a: 1, b: 2 })",
    "Object.seal({ a: 1 })",
    "Object.preventExtensions({ a: 1, b: 3 })",
    "new (class { a = 1; b = 2; #p = 3; m() {} })()",
    "new (class extends (class { z = 0; }) { a = 1; })()",
    "new (class { constructor() { this.b = 1; this.a = 2; } get c() { return 3; } })()",
    "Object.create({ inherited: 1 }, { a: { value: 1, enumerable: true }, hidden: { value: 2 } })",
    "Object.create(null)",
    "(() => { const o = Object.create(null); o.a = 1; return o; })()",
    "[1, 2]",
    "'str'",
    "5",
    "null",
    "undefined",
    "true",
    "new Proxy({ a: 1, b: 2 }, { ownKeys(t) { log += 'K'; return Reflect.ownKeys(t); }, getOwnPropertyDescriptor(t, k) { log += 'D' + String(k); return Reflect.getOwnPropertyDescriptor(t, k); }, get(t, k, r) { log += 'G' + String(k); return Reflect.get(t, k, r); } })",
    "Object.assign(function () {}, { a: 1 })",
    "(() => { const o = {}; for (let i = 0; i < 70; i++) o['k' + i] = i; return o; })()",
    "(() => { const o = { a: 1, b: 2, c: 3 }; delete o.b; return o; })()",
    "{ a: 1, b: 2, c: 3, d: 4, e: 5, f: 6 }",
    "new Map([[1, 2]])",
    "(function () { return arguments; })(1, 2)",
    "{ __proto__: { p: 1 }, a: 1 }",
    "{ a: undefined, b: null, c: NaN, d: -0, e: { nested: true } }",
    "JSON.parse('{\"a\":1,\"__proto__\":{\"x\":1},\"b\":2}')",
    "(() => { const o = { a: 1 }; o.self = o; return o; })()",
    "(() => { const o = { a: 1, b: 2 }; Object.setPrototypeOf(o, { get a() { return 'proto'; } }); return o; })()",
];

/// Literals over the source `s`.
const LITERALS: &[&str] = &[
    "{ ...s }",
    "{ ...s, x: 1 }",
    "{ ...s, a: 7 }",
    "{ x: 1, ...s }",
    "{ a: 'before', ...s, b: 'after' }",
    "{ ...s, ...s }",
    "{ ...s, ...{ a: 't', c: 't' } }",
    "{ ...{ a: 't', c: 't' }, ...s }",
    "{ ...s, get a() { return 'acc'; } }",
    "{ ...s, ['c' + 'k']: 1, x: 2, y: 3 }",
    "{ __proto__: null, ...s }",
    "{ ...s, __proto__: { inherited: 1 } }",
    "{ x: (log += 'x', 1), ...s, y: (log += 'y', 2), z: (log += 'z', 3), y: 4 }",
    "{ ...s, m() { return 1; }, a: 1, a: 2 }",
    "{ ...{ ...s } }",
    "{ k0: 0, k1: 1, k2: 2, k3: 3, k4: 4, ...s }",
    "{ ...s, 0: 'own zero', b: 'own b', 1: 'own one' }",
    "{ ...s, b: 7, a: null, w: true }",
];

/// Statements that answer what a program can read of the result `o`.
const OBSERVATIONS: &[&str] = &[
    "return JSON.stringify(Object.getOwnPropertyDescriptors(o), (k, v) => typeof v === 'function' ? 'fn' : v) + Reflect.ownKeys(o).map(String).join();",
    "o.a = 'changed'; o.added = 1; delete o.b; const own = s !== null && typeof s === 'object'; return JSON.stringify([Object.keys(o), own ? Object.keys(s) : 0, own ? String(s.a) : 0, o === s]);",
    "let ks = ''; for (const k in o) ks += k + ','; return ks + (Object.getPrototypeOf(o) === Object.prototype) + Object.isFrozen(o) + Object.isExtensible(o) + JSON.stringify(Object.entries(o));",
];

pub fn cases() -> Vec<String> {
    let mut cases = Vec::new();
    for source in SOURCES {
        for literal in LITERALS {
            for observation in OBSERVATIONS {
                cases.push(module(
                    "",
                    &format!("const s = {source}; const o = {literal}; {observation}"),
                ));
            }
        }
        // The second call reads the copy the first made; in the restored
        // realm it comes out of the image.
        cases.push(module(
            "let kept = null;",
            &format!(
                "const s = null; if (kept) {{ const o = kept; kept = null; {} }} kept = {{ ...{source}, tail: 1 }}; return Object.keys(kept).join();",
                OBSERVATIONS[0]
            ),
        ));
    }
    cases
}
