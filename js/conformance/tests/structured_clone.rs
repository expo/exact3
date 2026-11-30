//! `structuredClone` (LLP 1189 §6.1). Each behaviour is a case: a source, the
//! clone HTML's algorithm gives it, built by hand, and a seeded wrong clone,
//! also built by hand. One describer renders all three: the clone must
//! render as the right one, and the describer must tell the wrong one apart.
#![forbid(unsafe_code)]
use exact_js_bigint::{BigIntTypedArrays, BigInts};
use exact_js_compile::compile_artifact;
use exact_js_conformance::LocalHost;
use exact_js_structured_clone::StructuredClone;
use exact_js_syntax::{parse, Mode};
use exact_js_vm::{verify_with_units, Realm};
use exact_js_vm_api::{BuiltinUnit, CallOutcome, JsRealm, Limits, Shape};

mod support {
    pub mod clone_programs;
}
use support::clone_programs::DESCRIBE;

fn realm(source: &str, limits: Limits) -> Realm {
    let module = parse(source, Mode::Module, &Default::default()).unwrap();
    let artifact = compile_artifact(&module).unwrap();
    assert_ne!(
        artifact.required_units & BuiltinUnit::StructuredClone as u32,
        0
    );
    let code = verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
    let mut realm = Realm::with_builtins(limits, Default::default(), &BigIntTypedArrays)
        .with_bigint_provider(&BigInts)
        .with_regexp(&exact_js_regexp::REGEXP_WITH_PROPERTIES)
        .with_structured_clone(&StructuredClone);
    if artifact.required_units & BuiltinUnit::Intl as u32 != 0 {
        realm = realm.with_intl(&exact_js_intl::EN);
    }
    realm.load(code).unwrap();
    realm
}

fn answer(realm: &mut Realm) -> String {
    match realm.start_call("main", &[], &[], &Shape::String, &mut LocalHost) {
        CallOutcome::Settled(Ok(value)) => value.text().to_owned(),
        other => format!("{other:?}"),
    }
}

fn run(body: &str) -> String {
    let source = format!("{DESCRIBE}\nexport function main() {{ {body} }}");
    answer(&mut realm(&source, Limits::default()))
}

/// Statements that define the source `s`, the right clone `e` and the
/// seeded wrong clone `w`; `after`, if any, runs on the clone `c` and on
/// `e` and `w` alike before they are rendered.
const CLONES: &[(&str, &str)] = &[
    (
        "primitives pass as themselves, negative zero and NaN included",
        "const s = [undefined, null, true, 1.5, -0, NaN, 't', 10n];
         const e = [undefined, null, true, 1.5, -0, NaN, 't', 10n];
         const w = [undefined, null, true, 1.5, 0, NaN, 't', 10n];",
    ),
    (
        "a plain object keeps its enumerable own string keys in order, as data, under Object.prototype",
        "class P { constructor() { this.b = 1; this.a = 2; this[1] = 'i'; } get g() { return 3; } }
         const s = new P();
         Object.defineProperty(s, 'hidden', { value: 9, enumerable: false });
         s[Symbol('q')] = 1;
         Object.defineProperty(s, 'acc', { get() { return 7; }, enumerable: true });
         s.__proto__ = P.prototype;
         const e = { 1: 'i', b: 1, a: 2, acc: 7 };
         const w = Object.assign(Object.create(P.prototype), e);",
    ),
    (
        "an own key named __proto__ is a data property of the clone",
        "const s = JSON.parse('{\"__proto__\": {\"x\": 1}, \"k\": 2}');
         const e = JSON.parse('{\"__proto__\": {\"x\": 1}, \"k\": 2}');
         const w = { k: 2 }; Object.setPrototypeOf(w, { x: 1 });",
    ),
    (
        "an array keeps its length, its holes and its other enumerable properties",
        "const s = [1, , 3]; s.extra = 'x'; s.length = 5;
         const e = [1, , 3]; e.extra = 'x'; e.length = 5;
         const w = Array.from(s); w.extra = 'x';",
    ),
    (
        "a sparse array stays sparse and an accessor element becomes its value",
        "const s = []; s[3000] = 'far'; Object.defineProperty(s, 1, { get() { return 'got'; }, enumerable: true });
         const e = []; e[1] = 'got'; e[3000] = 'far';
         const w = []; w[3000] = 'far';",
    ),
    (
        "a Date keeps its time value and nothing else",
        "const s = [new Date(86400000), new Date(NaN)]; s[0].extra = 1;
         const e = [new Date(86400000), new Date(NaN)];
         const w = [new Date(86400001), new Date(NaN)];",
    ),
    (
        "a RegExp keeps its source and flags and starts at zero",
        "const s = /a(b)+/gi; s.lastIndex = 2; s.extra = 1;
         const e = /a(b)+/gi;
         const w = /a(b)+/gi; w.lastIndex = 2;",
    ),
    (
        "a Map keeps its entries in order, its keys and values cloned as one graph",
        "const k = { id: 1 };
         const s = new Map([[k, { v: k }], ['x', k], [NaN, -0]]); s.extra = 1;
         const k2 = { id: 1 };
         const e = new Map([[k2, { v: k2 }], ['x', k2], [NaN, -0]]);
         const w = new Map([[{ id: 1 }, { v: { id: 1 } }], ['x', { id: 1 }], [NaN, -0]]);",
    ),
    (
        "a Set keeps its values in order",
        "const o = { id: 1 };
         const s = new Set([3, 'a', o, [o]]);
         const o2 = { id: 1 };
         const e = new Set([3, 'a', o2, [o2]]);
         const w = new Set(['a', 3, o2, [o2]]);",
    ),
    (
        "boxed primitives stay boxed",
        "const s = [new Number(-0), new String('ab'), new Boolean(false), Object(10n)]; s[1].extra = 1;
         const e = [new Number(-0), new String('ab'), new Boolean(false), Object(10n)];
         const w = [-0, 'ab', false, 10n];",
    ),
    (
        "an array buffer is copied once and its views share the copy",
        "const b = new ArrayBuffer(8);
         const u = new Uint8Array(b, 2, 4); u.set([1, 2, 3, 4]);
         const s = { b, u, d: new DataView(b, 1, 3), f: new Float64Array([1.5, -2]), i: new BigInt64Array([5n]), again: u };
         const b2 = new ArrayBuffer(8);
         const u2 = new Uint8Array(b2, 2, 4); u2.set([1, 2, 3, 4]);
         const e = { b: b2, u: u2, d: new DataView(b2, 1, 3), f: new Float64Array([1.5, -2]), i: new BigInt64Array([5n]), again: u2 };
         const w = { b: b2, u: new Uint8Array(u2), d: new DataView(b2, 1, 3), f: new Float64Array([1.5, -2]), i: new BigInt64Array([5n]), again: u2 };",
    ),
    (
        "a resizable buffer stays resizable and a length-tracking view keeps tracking",
        "const mk = (max) => { const b = max ? new ArrayBuffer(4, { maxByteLength: max }) : new ArrayBuffer(4); new Uint8Array(b).set([9, 8, 7, 6]); return { b, t: new Uint8Array(b), f: new Uint8Array(b, 1, 2) }; };
         const s = mk(16), e = mk(16), w = mk(0);
         const after = (x) => { if (x.b.resizable) x.b.resize(6); };",
    ),
    (
        "an error keeps its kind, its message and its stack, and drops the rest",
        "class Mine extends TypeError {}
         const named = new Error('n'); named.name = 'EvalError';
         const custom = new Error('c'); custom.name = 'Custom';
         const bare = new RangeError(); const num = new Error('x'); num.message = 5;
         const acc = new Error('gone'); Object.defineProperty(acc, 'message', { get() { return 'never'; } });
         const s = [new RangeError('r'), Object.assign(new Error('m'), { extra: 1, cause: 2 }), new Mine('x'), named, custom, bare, num, acc, new AggregateError([1], 'agg'), new URIError('u'), new SyntaxError('s'), new ReferenceError('f')];
         const e = [new RangeError('r'), new Error('m'), new TypeError('x'), new EvalError('n'), new Error('c'), new RangeError(), new Error('5'), new Error(), new Error('agg'), new URIError('u'), new SyntaxError('s'), new ReferenceError('f')];
         e.forEach((x, i) => { x.stack = s[i].stack; });
         const w = e.slice(); w[1] = Object.assign(new Error('m'), { extra: 1, cause: 2 });",
    ),
    (
        "a value reached twice or through a cycle is cloned once",
        "const o = { n: 1 };
         const s = { a: o, b: o, list: [o] }; s.self = s; s.list.push(s.list);
         const o2 = { n: 1 };
         const e = { a: o2, b: o2, list: [o2] }; e.self = e; e.list.push(e.list);
         const w = { a: { n: 1 }, b: o2, list: [o2] }; w.self = w; w.list.push(w.list);",
    ),
];

#[test]
fn seeded_each_kind_clones_as_the_algorithm_says_and_a_wrong_clone_is_told_apart() {
    for (name, case) in CLONES {
        let body = format!(
            "{case}
             const c = structuredClone(s);
             if (typeof after === 'function') {{ after(c); after(e); after(w); }}
             return [c === s, describe(c), describe(e), describe(w)].join('\\n');"
        )
        .replace("const after", "var after");
        let body = if body.contains("var after") {
            body
        } else {
            format!("var after;\n{body}")
        };
        let out = run(&body);
        let lines: Vec<&str> = out.split('\n').collect();
        assert_eq!(lines.len(), 4, "{name}: {out}");
        assert_eq!(lines[0], "false", "{name}: the clone is the source");
        assert_eq!(lines[1], lines[2], "{name}");
        assert_ne!(lines[3], lines[2], "{name}: the seed is not told apart");
    }
}

/// A body that returns what happened, the right answer, and the answer a
/// seeded wrong walk would give.
const ORDERS: &[(&str, &str, &str, &str)] = &[
    (
        "getters run depth first in key order, each once",
        "const log = [];
         const s = { get a() { log.push('a'); return { get x() { log.push('a.x'); return 1; } }; },
                     get b() { log.push('b'); return [{ get y() { log.push('b.0.y'); return 2; } }]; },
                     m: new Map([[{ get k() { log.push('k'); return 0; } }, { get v() { log.push('v'); return 0; } }]]),
                     get c() { log.push('c'); return 3; } };
         structuredClone(s); return log.join();",
        "a,a.x,b,b.0.y,k,v,c",
        "a,b,c,a.x,b.0.y,k,v",
    ),
    (
        "a key a getter deletes is skipped, one it adds is not visited, one it hides is still read",
        "const log = [];
         const s = { get a() { delete s.b; s.z = 1; Object.defineProperty(s, 'c', { enumerable: false }); return 1; },
                     get b() { log.push('b'); return 2; }, get c() { log.push('c'); return 3; } };
         const c = structuredClone(s); return log.join() + '|' + Object.keys(c).join();",
        "c|a,c",
        "b,c|a,b,c,z",
    ),
    (
        "a map's entries are listed before any is cloned",
        "const m = new Map(); const o = { get g() { m.set('late', 1); m.delete('gone'); return 1; } };
         m.set('first', o); m.set('gone', 2);
         const c = structuredClone(m); return [...c.keys()].join() + '|' + [...m.keys()].join();",
        "first,gone|first,late",
        "first,late|first,late",
    ),
    (
        "an array's length is the one it had when it was visited",
        "const s = [{ get g() { s.length = 1; s.push('new'); return 0; } }, 'old', , 'last'];
         const c = structuredClone(s); return c.length + ':' + c[1] + ':' + (3 in c);",
        "4:new:false",
        "2:new:false",
    ),
    (
        "an error's name is read, then its message converted, before anything after it",
        "const log = []; const e = new Error('m');
         Object.defineProperty(e, 'name', { get() { log.push('name'); return 'TypeError'; } });
         e.message = { toString() { log.push('message'); return 'text'; } };
         const c = structuredClone({ e, get after() { log.push('after'); return 1; } });
         return log.join() + '|' + (Object.getPrototypeOf(c.e) === TypeError.prototype) + ':' + c.e.message;",
        "name,message,after|true:text",
        "after,name,message|true:text",
    ),
    (
        "what cannot be cloned throws where serialization meets it, after the getters before it",
        "const log = [];
         try { structuredClone({ get a() { log.push('a'); return 1; }, f() {}, get b() { log.push('b'); return 2; } }); }
         catch (e) { return [log.join(), e.name, e.code, e instanceof Error, e.message].join(); }",
        "a,DataCloneError,25,true,a function could not be cloned",
        "a,b,DataCloneError,25,true,a function could not be cloned",
    ),
    (
        "the transfer option is read and iterated before the value is visited",
        "const log = []; const b = new ArrayBuffer(2);
         const options = { get transfer() { log.push('transfer'); return { [Symbol.iterator]() { log.push('iterate'); return [b][Symbol.iterator](); } }; } };
         structuredClone({ get v() { log.push('value:' + b.byteLength); return b; } }, options);
         return log.join() + '|' + b.byteLength + ':' + b.detached;",
        "transfer,iterate,value:2|0:true",
        "value:2,transfer,iterate|0:true",
    ),
];

#[test]
fn seeded_getters_run_as_serialization_runs_them_and_in_its_order() {
    for (name, body, right, wrong) in ORDERS {
        assert_ne!(right, wrong, "{name}");
        assert_eq!(run(body), *right, "{name}");
    }
}

/// What each expression throws: `DataCloneError` unless the case says
/// `TypeError`, which the conversion of the arguments throws.
const REFUSED: &[(&str, &str)] = &[
    ("structuredClone(() => 1)", "DataCloneError"),
    ("structuredClone(class {})", "DataCloneError"),
    ("structuredClone(Math.max)", "DataCloneError"),
    ("structuredClone(Symbol('s'))", "DataCloneError"),
    ("structuredClone(Object(Symbol('s')))", "DataCloneError"),
    ("structuredClone(new WeakMap())", "DataCloneError"),
    ("structuredClone(new WeakSet())", "DataCloneError"),
    ("structuredClone(new Intl.NumberFormat('en'))", "DataCloneError"),
    ("structuredClone({ held: new Intl.Collator('en') })", "DataCloneError"),
    ("structuredClone(Promise.resolve(1))", "DataCloneError"),
    ("structuredClone(new Proxy({}, {}))", "DataCloneError"),
    ("structuredClone((function* () {})())", "DataCloneError"),
    ("structuredClone([1][Symbol.iterator]())", "DataCloneError"),
    ("structuredClone((function () { return arguments; })(1))", "DataCloneError"),
    ("structuredClone({ deep: [new Map([[1, new Set([() => 1])]])] })", "DataCloneError"),
    ("const b = new ArrayBuffer(4); b.transfer(); structuredClone(b)", "DataCloneError"),
    ("const b = new ArrayBuffer(4); b.transfer(); structuredClone(new Uint8Array(4), { transfer: [b] })", "DataCloneError"),
    ("const b = new ArrayBuffer(8, { maxByteLength: 8 }); const v = new Uint8Array(b, 4, 4); b.resize(2); structuredClone(v)", "DataCloneError"),
    ("structuredClone(new SharedArrayBuffer(4))", "DataCloneError"),
    ("structuredClone(1, { transfer: [new SharedArrayBuffer(4)] })", "DataCloneError"),
    ("const b = new ArrayBuffer(4); structuredClone(b, { transfer: [b, b] })", "DataCloneError"),
    ("structuredClone(1, { transfer: [{}] })", "DataCloneError"),
    ("structuredClone(1, { transfer: [new Uint8Array(1)] })", "DataCloneError"),
    ("structuredClone(1, { transfer: [1] })", "TypeError"),
    ("structuredClone(1, { transfer: 5 })", "TypeError"),
    ("structuredClone(1, 5)", "TypeError"),
    ("structuredClone()", "TypeError"),
];

#[test]
fn seeded_what_cannot_be_cloned_throws_data_clone_error() {
    for (expression, name) in REFUSED {
        let body = format!(
            "try {{ {expression}; }} catch (e) {{ return e.name + ':' + (e instanceof Error) + ':' + (e.name === 'DataCloneError' ? e.code : 0); }} return 'returned';"
        );
        let code = if *name == "DataCloneError" { 25 } else { 0 };
        assert_eq!(run(&body), format!("{name}:true:{code}"), "{expression}");
    }
    // The seed: the same harness reports a value that clones as returned.
    assert_eq!(
        run("try { structuredClone({}); } catch (e) { return e.name; } return 'returned';"),
        "returned"
    );
}

#[test]
fn seeded_transfer_moves_a_buffer_and_detaches_its_source() {
    let body = |transfer: &str| {
        format!(
            "const b = new ArrayBuffer(4, {{ maxByteLength: 8 }}); new Uint8Array(b).set([7, 6, 5, 4]);
             const u = new Uint8Array(b, 1, 2); const plain = new ArrayBuffer(2);
             const c = structuredClone({{ b, u, plain }}, {transfer});
             return [b.byteLength, b.detached, u.length, plain.detached, c.b.byteLength, c.b.resizable, c.b.maxByteLength,
                     [...new Uint8Array(c.b)].join('.'), c.u.buffer === c.b, c.u.byteOffset, c.u.length, c.u[0], c.plain.byteLength].join();"
        )
    };
    assert_eq!(
        run(&body("{ transfer: [b, plain] }")),
        "0,true,0,true,4,true,8,7.6.5.4,true,1,2,6,2"
    );
    // The seed: without the option the source keeps its bytes.
    assert_eq!(
        run(&body("{}")),
        "4,false,2,false,4,true,8,7.6.5.4,true,1,2,6,2"
    );
}

#[test]
fn the_global_is_a_function_of_one_parameter_and_absent_without_the_unit() {
    assert_eq!(
        run("return [typeof structuredClone, structuredClone.length, structuredClone.name, Object.keys(globalThis).includes('structuredClone')].join();"),
        "function,1,structuredClone,false"
    );
    // A supplied provider installs nothing the verified mask omits.
    let module = parse(
        "export function main() { return typeof structuredClone; }",
        Mode::Module,
        &Default::default(),
    )
    .unwrap();
    for (unit, answered) in [
        (0, "undefined"),
        (BuiltinUnit::StructuredClone as u32, "function"),
    ] {
        let mut artifact = compile_artifact(&module).unwrap();
        artifact.required_units =
            artifact.required_units & !(BuiltinUnit::StructuredClone as u32) | unit;
        let code = verify_with_units(&artifact.encode(), u32::MAX).unwrap();
        let mut realm = Realm::new(Limits::default(), Default::default())
            .with_structured_clone(&StructuredClone);
        realm.load(code).unwrap();
        assert_eq!(answer(&mut realm), answered);
    }
    // A program that calls it does not load without the provider.
    let module = parse(
        "export function main() { return structuredClone(1); }",
        Mode::Module,
        &Default::default(),
    )
    .unwrap();
    let artifact = compile_artifact(&module).unwrap();
    let code = verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
    let refusal = Realm::new(Limits::default(), Default::default())
        .load(code)
        .unwrap_err();
    assert!(
        matches!(&refusal, exact_js_vm_api::Failure::Refused(e) if e.code == "builtin.unlinked" && e.message == "StructuredClone"),
        "{refusal:?}"
    );
}
