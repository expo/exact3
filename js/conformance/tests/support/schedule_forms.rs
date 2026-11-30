//! Generated programs over what fuel schedule 11 compiles differently
//! (LLP 1189): generators that delegate, with a throw and a return sent
//! through `try` and `finally`; object literals that begin with a spread,
//! over sources with getters and proxies; classes made by each route to
//! `new`; what an error's stack shows through a delegation; and, apart
//! (`dispatches`), dispatches whose reads of `prototype`, `constructor` and
//! a bound target run getters and traps that cut links and allocate. Every
//! getter, iterator method and proxy trap a program reaches notes its call,
//! and each program's answer ends with those notes in order.
#![allow(dead_code)]
use exact_js_compile::{
    compile_artifact, compile_artifact_for_schedule_11, compile_artifact_with_helpers,
};
use exact_js_conformance::LocalHost;
use exact_js_syntax::{parse, Mode};
use exact_js_vm::Realm;
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, Shape};

const PRELUDE: &str = r#"
const log = [];
const note = x => { log.push(x); };
const show = v => { try { return v && typeof v === 'object' ? JSON.stringify(v) : String(v); } catch (e) { return 'unshowable'; } };
"#;

/// `source` as the compiler of `schedule` encodes it: 12 and 11 with their register passes, 10 as
/// the helper form every earlier schedule runs.
pub fn compiled(source: &str, schedule: u32) -> Vec<u8> {
    let module = parse(source, Mode::Module, &Default::default())
        .unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    match schedule {
        12 => return compile_artifact(&module).unwrap().encode(),
        11 => return compile_artifact_for_schedule_11(&module).unwrap().encode(),
        _ => {}
    }
    let mut bytes = compile_artifact_with_helpers(&module)
        .unwrap()
        .encode_for_authoring();
    bytes[8..12].copy_from_slice(&schedule.to_le_bytes());
    bytes
}

/// A realm with `bytes` loaded.
pub fn loaded(bytes: &[u8], limits: Limits) -> Realm {
    let code = Realm::verify_bytecode(bytes).unwrap_or_else(|e| panic!("{e:?}"));
    let mut realm = Realm::new(limits, Default::default());
    realm.load(code).unwrap();
    realm
}

/// One call of `main`: its answer, or how it failed.
pub fn call(realm: &mut Realm) -> String {
    match realm.start_call("main", &[], &[], &Shape::String, &mut LocalHost) {
        CallOutcome::Settled(Ok(v)) => v.text().to_owned(),
        other => format!("{other:?}"),
    }
}

/// The answers of two calls of `main`.
pub fn answers(bytes: &[u8]) -> [String; 2] {
    let mut realm = loaded(bytes, Limits::default());
    [call(&mut realm), call(&mut realm)]
}

fn step(kind: char) -> String {
    let sent = match kind {
        'n' => "g.next({s: 1})",
        't' => "g.throw({x: 17})",
        _ => "g.return({x: 7})",
    };
    format!("try {{ out.push(show({sent})); }} catch (e) {{ out.push('T' + show(e)); }}")
}

fn delegation(subject: &str, leaf: &str, cleanup: &str, caught: &str, steps: &str) -> String {
    let steps: Vec<String> = steps.chars().map(step).collect();
    format!(
        r#"{PRELUDE}
function* leaf() {{ try {{ yield {{v: 1}}; {leaf} yield {{v: 2}}; }} finally {{ note('lf'); {cleanup} }} return {{v: 'r'}}; }}
function* through() {{ return yield* leaf(); }}
function custom() {{ let n = 0; return {{ [Symbol.iterator]() {{ note('@@'); return this; }},
  get next() {{ note('gn'); return v => {{ note('n'); n++; return {{ get done() {{ note('d'); return n > 2; }}, get value() {{ note('v'); return {{v: n}}; }} }}; }}; }},
  get return() {{ note('gr'); return v => {{ note('r'); return {{ done: true, value: v }}; }}; }},
  get throw() {{ note('gt'); return v => {{ note('t'); throw {{x: v.x + 1}}; }}; }} }}; }}
function bare() {{ return {{ [Symbol.iterator]() {{ return this; }}, next() {{ note('n'); return {{done: false, value: {{v: 0}}}}; }} }}; }}
function unread() {{ return Object.defineProperty([{{v: 1}}, {{v: 2}}], Symbol.iterator, {{ get() {{ note('si'); return undefined; }} }}); }}
function proxied() {{ return new Proxy(leaf(), {{ get(t, k) {{ note('pg ' + String(k)); const v = Reflect.get(t, k, t); return typeof v === 'function' ? v.bind(t) : v; }} }}); }}
function* mid() {{ try {{ const r = yield* {subject}; note('m ' + show(r)); return r; }} catch (e) {{ note('mc ' + show(e)); {caught} }} finally {{ note('mf'); }} }}
function* outer() {{ try {{ const r = yield* mid(); note('o ' + show(r)); return {{w: r}}; }} catch (e) {{ note('oc ' + show(e)); return {{c: e}}; }} finally {{ note('of'); }} }}
let g;
export function main() {{
  const out = [];
  if (!g) {{ g = outer(); {} {} }} else {{ {} {} }}
  return out.join(';') + '|' + log.splice(0).join(',');
}}"#,
        step('n'),
        steps[0],
        steps[1],
        steps[2]
    )
}

fn delegations(out: &mut Vec<String>) {
    let caught = [
        "return {m: e};",
        "throw {x: 31};",
        "yield {v: 'c'}; return {m: 1};",
    ];
    let steps = ["nnn", "tnn", "rnn", "ntn", "nrr", "ttn"];
    for subject in ["leaf()", "through()", "proxied()"] {
        for leaf in ["", "throw {x: 17};", "return {v: 'early'};"] {
            for cleanup in ["", "yield {v: 'fin'};", "throw {x: 23};"] {
                for caught in caught {
                    for steps in steps {
                        out.push(delegation(subject, leaf, cleanup, caught, steps));
                    }
                }
            }
        }
    }
    for subject in ["[{v: 1}, {v: 2}]", "custom()", "bare()", "unread()"] {
        for caught in caught {
            for steps in steps {
                out.push(delegation(subject, "", "", caught, steps));
            }
        }
    }
}

fn literals(out: &mut Vec<String>) {
    let sources = [
        "{a: 1, b: {n: 2}}",
        "{a: 1, get b() { note('gb'); return {n: 2}; }, c: 3}",
        "{a: 1, get b() { note('gb'); throw {x: 5}; }}",
        "new Proxy({a: 1, b: 2}, { ownKeys(t) { note('ok'); return Reflect.ownKeys(t); }, getOwnPropertyDescriptor(t, p) { note('gd ' + String(p)); return Reflect.getOwnPropertyDescriptor(t, p); }, get(t, p, r) { note('g ' + String(p)); return Reflect.get(t, p, r); } })",
        "[{n: 1}, {n: 2}]",
        "'pq'",
        "null",
        "Object.assign(Object.create({inherited: 1}), {a: 1, [Symbol.for('s')]: 2})",
        "(() => { const o = {a: 1, b: 2, c: 3}; delete o.b; return o; })()",
        "Object.defineProperty({a: 1}, 'hidden', {value: 2, enumerable: false})",
        "Object.freeze({a: 1, b: 2})",
        "{a: 1, b: 1, c: 1, d: 1, e: 1, f: 1, g: 1, h: 1}",
        "new (class { x = {n: 1}; y = 2; })()",
        "{}",
        "Object.create({inherited: 1})",
    ];
    let long = "k".repeat(257);
    let (sixteen, longest) = ("s".repeat(16), "l".repeat(256));
    let literals = [
        "{ S }".to_owned(),
        "{ S, a: 7 }".to_owned(),
        format!("{{ S, {sixteen}: 7 }}"),
        format!("{{ S, {longest}: 7, a: 1 }}"),
        "{ S, z: 9, a: null, y: true, w: undefined }".to_owned(),
        "{ S, tail: 'text' }".to_owned(),
        "{ S, z: 1, tail: 'text', q: 2 }".to_owned(),
        format!("{{ S, '{long}': 2 }}"),
        "{ S, z: {n: 9} }".to_owned(),
        "{ S, [k]: 1, z: 2 }".to_owned(),
        "{ S, z: 1, ...source() }".to_owned(),
        "{ z: 1, S, a: 2 }".to_owned(),
        "{ S, get z() { return 1; } }".to_owned(),
        "{ S, a: 1, b: 2, a: 3 }".to_owned(),
        "{ S, 0: 'i', 1: 'j' }".to_owned(),
        "{ S, __proto__: null, z: 1 }".to_owned(),
    ];
    for source in sources {
        for literal in &literals {
            let literal = literal.replace('S', "...source()");
            out.push(format!(
                r#"{PRELUDE}
const k = 'dyn';
function source() {{ return ({source}); }}
function make() {{ return ({literal}); }}
export function main() {{
  let out;
  try {{ const o = make(); out = show(o) + '/' + Reflect.ownKeys(o).map(String).join() + '/' + (Object.getPrototypeOf(o) === Object.prototype); }}
  catch (e) {{ out = 'T' + show(e); }}
  return out + '|' + log.splice(0).join(',');
}}"#
            ));
        }
    }
}

fn classes(out: &mut Vec<String>) {
    let constructors = [
        "",
        "constructor(a, b) { note('dc0'); super(a, b); note('dc1'); }",
        "constructor(a) { note('dc0'); super(...arguments); return undefined; }",
        "constructor() { return {alien: 1}; }",
        "constructor() { note('dc'); }",
    ];
    let routes = [
        "new Derived()",
        "new Derived({n: 1})",
        "new Derived({n: 1}, 2, 3)",
        "Reflect.construct(Derived, [{n: 1}])",
        "Reflect.construct(Base, [1], Derived)",
        "new (Derived.bind(null, {n: 1}))(2)",
        "new (new Proxy(Derived, { construct(t, a, nt) { note('pc ' + a.length); return Reflect.construct(t, a, nt); } }))({n: 1})",
        "new Base({n: 1})",
        "(() => { const C = Derived; return new C(...[{n: 1}, {n: 2}]); })()",
    ];
    for body in ["", "return {other: 1};", "throw {x: 9};"] {
        for constructor in constructors {
            for route in routes {
                out.push(format!(
                    r#"{PRELUDE}
class Base {{
  x = note('bx') || {{n: 1}}; #p = 2; static s = 5;
  constructor(...v) {{ note('bc ' + v.length + ' ' + (new.target === Base)); this.args = v; {body} }}
  get p() {{ return this.#p; }}
  static has(o) {{ return #p in o; }}
}}
class Derived extends Base {{
  y = note('dy') || [this.x]; #q = {{n: 3}};
  {constructor}
  q() {{ return this.#q; }}
  setq(v) {{ this.#q = v; return this; }}
}}
function build() {{ return {route}; }}
export function main() {{
  let out;
  try {{
    const o = build();
    out = [show(o), o instanceof Derived, o instanceof Base, Base.has(o), Base.has(o) ? o.p : 'nop',
           typeof o.q === 'function' && o instanceof Derived && 'y' in o ? show(o.setq({{n: 4}}).q()) : 'noq'].join('/');
  }} catch (e) {{ out = 'T' + show(e) + (e instanceof Error ? e.constructor.name : ''); }}
  return out + '|' + log.splice(0).join(',');
}}"#
                ));
            }
        }
    }
}

/// What an error's stack shows: the lines of a stack taken in a generator
/// reached through delegations, less those of one taken in it alone.
fn stacks(out: &mut Vec<String>) {
    for leaf in [
        "yield lines(); yield lines();",
        "try { yield lines(); } finally { yield lines(); }",
        "yield* [lines()]; yield lines();",
    ] {
        out.push(format!(
            r#"{PRELUDE}
const lines = () => Error().stack.split('\n').length;
function* leaf() {{ {leaf} }}
function* outer() {{ yield* leaf(); }}
function* outermost() {{ yield* outer(); }}
function depth(g) {{ const first = g.next().value; return [first, g.next().value]; }}
export function main() {{
  const [a, b] = depth(leaf());
  const [c, d] = depth(outer());
  const [e, f] = depth(outermost());
  return [c - a, d - b, e - a, f - b].join();
}}"#
        ));
    }
}

/// Programs in which a dispatch reads `prototype`, `constructor` or a bound
/// target while a getter or a proxy trap run by that read cuts the links
/// what it holds hangs from and allocates (LLP 1189). Whatever a cut frees
/// is linked by a helper, so no register of a caller holds it.
pub fn dispatches() -> Vec<String> {
    const HAZARD: &str = r#"
let Sub;
const kept = {};
function churn() { const filler = [{}, [1, 2], 'ab'.repeat(3)]; return filler.length; }
function cut(v) { note('cut'); Object.setPrototypeOf(Sub, null); for (const k in kept) delete kept[k]; churn(); return v; }
"#;
    let mut out = Vec::new();
    // `new`, `Reflect.construct` and `super` reading a new target's
    // `prototype`: what the walk through bound functions and derived
    // classes reached hangs from `Sub`'s parent link, which the read cuts.
    let leaves = [
        "class { constructor(x, y) { note('leaf'); return {got: x && x.secret, more: y}; } }",
        "class { f = note('field') || 1; constructor(x) { this.got = x && x.secret; } }",
        "class { f = 2; }",
        "function (x) { this.got = x && x.secret; }",
        "Array",
        "Object",
    ];
    let links = [
        "LEAF",
        "(LEAF).bind(null, {secret: 42})",
        "(LEAF).bind(null, {secret: 42}).bind(null, {more: 1})",
        "class extends (LEAF) {}",
        "(class extends (LEAF) {}).bind(null, {secret: 42})",
        "new Proxy(LEAF, {})",
    ];
    let targets = [
        "new Proxy(function () {}, { get(t, k) { return k === 'prototype' ? cut(Object.prototype) : t[k]; } })",
        "(() => { const b = (function () {}).bind(null); Object.defineProperty(b, 'prototype', { get() { return cut(Array.prototype); } }); return b; })()",
        "new Proxy(Sub, { get(t, k) { return k === 'prototype' ? cut(t.prototype) : t[k]; } })",
    ];
    let routes = [
        "Reflect.construct(Sub, [], NT)",
        "Reflect.construct(Sub, [{secret: 7}, 2], NT)",
        "new NT({secret: 8})",
        "Reflect.construct(Sub.bind(null, {secret: 9}), [], NT)",
        "Reflect.construct(class extends Sub { constructor(...a) { note('explicit'); super(...a); } }, [{secret: 6}], NT)",
    ];
    for leaf in leaves {
        for link in links {
            let link = link.replace("LEAF", leaf);
            for (t, target) in targets.iter().enumerate() {
                for (r, route) in routes.iter().enumerate() {
                    // Each target and route with each link; the product is
                    // thinned to the pairs that differ in kind.
                    if (t + r) % 3 != 0 && r != 0 {
                        continue;
                    }
                    out.push(format!(
                        r#"{PRELUDE}{HAZARD}
class A {{}}
function link() {{ Object.setPrototypeOf(Sub, {link}); }}
function target() {{ return {target}; }}
export function main() {{
  Sub = class extends A {{}};
  link();
  const NT = target();
  let out;
  try {{ const o = {route}; out = show(o) + '/' + Array.isArray(o); }}
  catch (e) {{ out = 'T' + show(e) + (e instanceof Error ? e.constructor.name : ''); }}
  return out + '|' + log.splice(0).join(',');
}}"#
                    ));
                }
            }
        }
    }
    // A species lookup reading `constructor`, own, inherited and through a
    // proxy: the constructor a getter answers is made there and held by
    // nothing else.
    let species = [
        ("const a = [1, 2, 3]; Object.defineProperty(a, 'constructor', { get() { note('ctor'); churn(); return fresh(); } });", "a"),
        ("class S extends Array {} Object.defineProperty(S.prototype, 'constructor', { get() { note('inherited'); churn(); return fresh(); } }); const a = S.from([1, 2, 3]);", "a"),
        ("const a = new Proxy([1, 2, 3], { get(t, k) { if (k === 'constructor') { note('trap'); churn(); return fresh(); } return t[k]; } });", "a"),
    ];
    let uses = [
        "Array.prototype.map.call(SUBJECT, x => x * 2)",
        "Array.prototype.filter.call(SUBJECT, x => x > 1)",
        "Array.prototype.slice.call(SUBJECT, 1)",
        "Array.prototype.concat.call(SUBJECT, [4])",
        "Array.prototype.splice.call(SUBJECT, 0, 1)",
        "Array.prototype.flatMap.call(SUBJECT, x => [x, x])",
    ];
    for (setup, subject) in species {
        for used in uses {
            let used = used.replace("SUBJECT", subject);
            out.push(format!(
                r#"{PRELUDE}{HAZARD}
function fresh() {{ return class extends Array {{ constructor(n) {{ note('made ' + n); churn(); super(n); }} }}; }}
export function main() {{
  let out;
  try {{ {setup} const o = {used}; out = show(Array.from(o)) + '/' + o.length + '/' + (o.constructor !== Array); }}
  catch (e) {{ out = 'T' + show(e) + (e instanceof Error ? e.constructor.name : ''); }}
  return out + '|' + log.splice(0).join(',');
}}"#
            ));
        }
    }
    for used in [
        "p.then(v => v)",
        "p.catch(v => v)",
        "p.finally(() => 1)",
        "Promise.resolve.call(fresh(), p)",
    ] {
        out.push(format!(
            r#"{PRELUDE}{HAZARD}
function fresh() {{ return class extends Promise {{ constructor(run) {{ note('made'); churn(); super(run); }} }}; }}
export function main() {{
  let out;
  try {{
    const p = Promise.resolve(1);
    Object.defineProperty(p, 'constructor', {{ get() {{ note('ctor'); churn(); return fresh(); }} }});
    const o = {used};
    out = String(o instanceof Promise) + '/' + (o.constructor !== Promise);
  }} catch (e) {{ out = 'T' + show(e) + (e instanceof Error ? e.constructor.name : ''); }}
  return out + '|' + log.splice(0).join(',');
}}"#
        ));
    }
    // `instanceof` and a call reading a bound target: the function bound is
    // a proxy whose traps cut what holds the chain and answer what they
    // make there.
    let traps = [
        "get(t, k) { if (k === 'prototype') { note('proto'); return cut(made()); } return t[k]; }",
        "get(t, k) { if (k === Symbol.hasInstance) { note('has'); cut(0); return undefined; } return t[k]; }",
        "apply(t, r, a) { note('apply ' + a.length); cut(0); return {got: a[0] && a[0].secret}; }",
        "construct(t, a, nt) { note('construct ' + a.length); cut(0); return {got: a[0] && a[0].secret}; }",
    ];
    let subjects = [
        "new Proxy({}, { getPrototypeOf() { note('walk'); churn(); return null; } })",
        "Object.create(Object.create({}))",
    ];
    let bound_uses = [
        "SUBJECT instanceof kept.b",
        "kept.b({secret: 3})",
        "new kept.b({secret: 4})",
        "Reflect.apply(kept.b, null, [{secret: 5}])",
    ];
    for trap in traps {
        for subject in subjects {
            for used in bound_uses {
                let used = used.replace("SUBJECT", subject);
                out.push(format!(
                    r#"{PRELUDE}{HAZARD}
function made() {{ return {{made: 1}}; }}
function bind() {{ kept.b = new Proxy(function () {{ return {{plain: 1}}; }}, {{ {trap} }}).bind(null, {{secret: 1}}).bind(null); }}
export function main() {{
  Sub = class {{}};
  bind();
  let out;
  try {{ out = show({used}); }}
  catch (e) {{ out = 'T' + show(e) + (e instanceof Error ? e.constructor.name : ''); }}
  return out + '|' + log.splice(0).join(',');
}}"#
                ));
            }
        }
    }
    out
}

/// Every generated program.
pub fn programs() -> Vec<String> {
    let mut out = Vec::new();
    delegations(&mut out);
    literals(&mut out);
    classes(&mut out);
    stacks(&mut out);
    out
}
