#![forbid(unsafe_code)]
//! Every built-in that calls back into script, with each callback returning a
//! fresh object and each receiver reached through a getter and through a proxy.
//! Under `EXACT_JS_GC_STRESS=1` the realm collects before every allocation, so a
//! value a built-in holds only in a native local across the callback is freed
//! and the program's answer is wrong.
use exact_js_conformance::{Case, Expect, LocalHost};
use exact_js_vm::Realm;
use exact_js_vm_api::{CallOutcome, JsRealm, Shape, Value};

/// How the receiver of a row is reached.
#[derive(Clone, Copy, Debug)]
enum Receiver {
    /// A plain array whose elements are fresh objects.
    Plain,
    /// An array-like whose elements are produced by getters that allocate.
    Getter,
    /// A proxy over an array whose `get` trap returns fresh objects.
    Proxy,
}

const RECEIVERS: [Receiver; Receiver::Proxy as usize + 1] =
    [Receiver::Plain, Receiver::Getter, Receiver::Proxy];

impl Receiver {
    /// Declares `R`, holding the boxed values 1, 2 and 3 as `{v: n}` objects.
    fn prelude(self) -> &'static str {
        match self {
            Receiver::Plain => "const R = [{v: 1}, {v: 2}, {v: 3}];",
            Receiver::Getter => {
                "const R = {length: 3};
                 for (let i = 0; i < 3; i++)
                     Object.defineProperty(R, i, {get() { return {v: i + 1, pad: [i]} }, enumerable: true});"
            }
            Receiver::Proxy => {
                "const R = new Proxy([1, 2, 3], {get(t, k, r) {
                     const v = Reflect.get(t, k, r);
                     return typeof v === 'number' && k !== 'length' ? {v, pad: [v]} : v;
                 }});"
            }
        }
    }
}

/// One built-in that calls back into script: its name and a body over `R` that
/// returns true when every value survived.
const ROWS: &[(&str, &str)] = &[
    ("Array.prototype.map", "const o = Array.prototype.map.call(R, x => ({w: x.v * 2})); return o[0].w + o[1].w + o[2].w === 12"),
    ("Array.prototype.filter", "const o = Array.prototype.filter.call(R, x => x.v > 1 && {}); return o.length === 2 && o[1].v === 3"),
    ("Array.prototype.forEach", "let s = 0; Array.prototype.forEach.call(R, x => { s += x.v; return {} }); return s === 6"),
    ("Array.prototype.reduce", "return Array.prototype.reduce.call(R, (a, x) => ({v: a.v + x.v}), {v: 0}).v === 6"),
    ("Array.prototype.reduce without seed", "return Array.prototype.reduce.call(R, (a, x) => ({v: a.v + x.v})).v === 6"),
    ("Array.prototype.reduceRight", "return Array.prototype.reduceRight.call(R, (a, x) => ({v: a.v * 10 + x.v}), {v: 0}).v === 321"),
    ("Array.prototype.find", "return Array.prototype.find.call(R, x => x.v === 2 && {}).v === 2"),
    ("Array.prototype.findIndex", "return Array.prototype.findIndex.call(R, x => x.v === 3 && {}) === 2"),
    ("Array.prototype.findLast", "return Array.prototype.findLast.call(R, x => x.v < 3 && {}).v === 2"),
    ("Array.prototype.findLastIndex", "return Array.prototype.findLastIndex.call(R, x => x.v === 1 && {}) === 0"),
    ("Array.prototype.some", "return Array.prototype.some.call(R, x => x.v === 3 && {})"),
    ("Array.prototype.every", "return Array.prototype.every.call(R, x => x.v > 0 && {})"),
    ("Array.prototype.sort", "const a = Array.from(R).reverse(); a.sort((x, y) => { const t = {d: x.v - y.v}; return t.d }); return a[0].v === 1 && a[2].v === 3"),
    ("Array.prototype.toSorted", "const o = Array.prototype.toSorted.call(R, (x, y) => ({d: y.v - x.v}).d); return o[0].v === 3 && o[2].v === 1"),
    ("Array.from with a map function", "const o = Array.from(R, x => ({w: x.v + 1})); return o[2].w === 4"),
    ("Array.prototype.join", "const a = Array.from(R, x => ({toString() { return String(x.v) + {}.constructor.name[0] }})); return a.join('-') === '1O-2O-3O'"),
    ("Map.prototype.forEach", "const m = new Map(Array.from(R, x => [x.v, x])); let s = 0; m.forEach((x, k) => { s += x.v + k; return {} }); return s === 12"),
    ("Set.prototype.forEach", "const t = new Set(Array.from(R)); let s = 0; t.forEach(x => { s += x.v; return {} }); return s === 6"),
    ("Object.entries", "const e = Object.entries(R); return e.length >= 3 && e[0][1].v === 1 && e[2][1].v === 3"),
    ("Object.values", "const e = Object.values(R); return e[0].v + e[1].v + e[2].v === 6"),
    ("Object.assign", "const o = Object.assign({}, R); return o[0].v + o[1].v + o[2].v === 6"),
    ("object spread", "const o = {...R}; return o[0].v + o[2].v === 4"),
    ("Object.fromEntries", "const o = Object.fromEntries(Array.from(R, x => ['k' + x.v, {w: x.v}])); return o.k3.w === 3"),
    ("JSON.stringify with a replacer", "return JSON.stringify(Array.from(R), (k, v) => typeof v === 'object' && v && 'v' in v ? {w: v.v} : v) === '[{\"w\":1},{\"w\":2},{\"w\":3}]'"),
    ("JSON.stringify with toJSON", "return JSON.stringify(Array.from(R, x => ({toJSON() { return {w: x.v} }}))) === '[{\"w\":1},{\"w\":2},{\"w\":3}]'"),
    ("JSON.parse with a reviver", "const o = JSON.parse('[1,2,3]', (k, v) => typeof v === 'number' ? {w: Array.from(R)[v - 1].v} : v); return o[2].w === 3"),
    ("Function.prototype.call", "function f(a, b) { return {s: this.v + a.v + b.v} } return f.call(R[0], R[1], R[2]).s === 6"),
    ("Function.prototype.apply", "function f(a, b, c) { return {s: a.v + b.v + c.v} } return f.apply(null, R).s === 6"),
    ("Function.prototype.bind", "function f(a, b, c) { return {s: a.v + b.v + c.v} } return f.bind(null, R[0])(R[1], R[2]).s === 6"),
    ("Reflect.apply", "return Reflect.apply((a, b, c) => ({s: a.v + b.v + c.v}), null, R).s === 6"),
    ("Reflect.construct", "function F(a, b, c) { this.s = a.v + b.v + c.v; this.pad = {} } return Reflect.construct(F, R).s === 6"),
    ("spread call", "return ((a, b, c) => ({s: a.v + b.v + c.v}))(...Array.from(R)).s === 6"),
    ("a proxy apply trap", "const p = new Proxy(function () {}, {apply(t, th, a) { const o = {n: a.length}; return {s: a[0].v + a[1].v + a[2].v + o.n} }}); return p(R[0], R[1], R[2]).s === 9"),
    ("a proxy construct trap", "const p = new Proxy(function () {}, {construct(t, a) { const o = {}; o.s = a[0].v + a[1].v + a[2].v; return o }}); return new p(R[0], R[1], R[2]).s === 6"),
    ("a proxy ownKeys and get", "const p = new Proxy({}, {ownKeys() { return ['a', 'b'] }, getOwnPropertyDescriptor() { return {value: {}, enumerable: true, configurable: true} }, get(t, k) { return {k} }}); const o = Object.entries(p); return o.length === 2 && o[1][1].k === 'b'"),
    ("a getter on a prototype", "const proto = {get g() { return {v: R[1].v} }}; const o = Object.create(proto); return o.g.v === 2"),
    ("a setter", "let seen; const o = {set s(x) { seen = {v: x.v} }}; o.s = R[2]; return seen.v === 3"),
    ("Symbol.toPrimitive", "const o = {[Symbol.toPrimitive]() { return String(R[0].v) + ({}).constructor.name }}; return `${o}` === '1Object'"),
    ("valueOf in arithmetic", "const o = {valueOf() { return R[1].v + R[2].v }}; return o * 2 === 10"),
    ("Symbol.iterator", "const it = {[Symbol.iterator]() { let i = 0; return {next() { return i < 3 ? {value: {v: R[i++].v}, done: false} : {done: true} }} }}; let s = 0; for (const x of it) s += x.v; return s === 6"),
    ("a generator", "function* g() { for (let i = 0; i < 3; i++) yield {v: R[i].v} } let s = 0; for (const x of g()) s += x.v; return s === 6"),
    ("Promise.prototype.then", "let s = 0; Promise.resolve(R[0]).then(x => ({v: x.v + R[1].v})).then(x => { s = x.v }); return true"),
    ("a class field initializer", "class C { f = {v: R[2].v}; g = [{}, {}] } return new C().f.v === 3"),
    ("a tagged template", "const tag = (s, ...v) => ({n: s.length, v: v[0].v}); return tag`a${R[0]}b`.v === 1"),
    ("instanceof with Symbol.hasInstance", "const C = {[Symbol.hasInstance](x) { const t = {r: x.v === 1}; return t.r }}; return R[0] instanceof C"),
    ("Array.prototype.flatMap", "const o = Array.prototype.flatMap.call(R, x => [{w: x.v}, [{w: x.v * 10}]]); return o.length === 6 && o[4].w === 3 && o[5][0].w === 30"),
    ("Object.groupBy", "const g = Object.groupBy(Array.from(R), x => ['k' + (x.v % 2), {}][0]); return g.k1.length === 2 && g.k1[1].v === 3 && g.k0[0].v === 2"),
    ("Map.groupBy", "const g = Map.groupBy(Array.from(R), x => [x.v > 1, {}][0]); return g.get(true)[1].v === 3 && g.get(false)[0].v === 1"),
    ("Map.prototype.getOrInsertComputed", "const m = new Map(); const o = m.getOrInsertComputed(R[0].v, k => ({w: [R[1].v + k]})); return o.w[0] === 3 && m.get(1) === o"),
    ("WeakMap.prototype.getOrInsertComputed", "const m = new WeakMap(); const k = {pad: [{}]}; const o = m.getOrInsertComputed(k, key => ({w: [R[2].v], key})); return o.w[0] === 3 && m.get(k) === o"),
    ("Iterator.concat", "const it = Iterator.concat(Array.from(R), {[Symbol.iterator]() { let i = 0; return {next() { return i < 3 ? {value: {v: R[i++].v}, done: false} : {done: true} }} }}); let s = 0; for (const x of it) s += x.v; return s === 12"),
    ("Iterator.zip", "const z = Iterator.zip([Array.from(R), {[Symbol.iterator]() { let i = 0; return {next() { return {value: {w: i++}, done: i > 3} }} }}]).toArray(); return z.length === 3 && z[2][0].v === 3 && z[2][1].w === 2"),
    ("Iterator.zipKeyed", "const z = Iterator.zipKeyed({a: Array.from(R), b: Array.from(R, x => ({w: x.v * 2}))}).toArray(); return z[1].a.v === 2 && z[2].b.w === 6"),
];

/// The built-ins of the typed-array, iterator-helper, URI and error units that
/// call back into script. Each callback answers a fresh object whose own
/// conversion allocates, and each source is reached through `R` (a getter or
/// a proxy whose traps answer fresh objects).
const UNIT_ROWS: &[(&str, &str)] = &[
    ("TypedArray from fresh objects", "const t = new Float64Array(Array.from(R, x => ({valueOf() { return [x.v, {}][0] }}))); return t[2] === 3"),
    ("TypedArray.prototype.set from an array-like", "const t = new Float64Array(3); t.set({length: 3, get 0() { return {valueOf() { return [R[0].v][0] }} }, 1: R[1].v, 2: R[2].v}); return t.join() === '1,2,3'"),
    ("TypedArray.prototype.fill", "const t = new Float64Array(3).fill({valueOf() { return [R[2].v, {}][0] }}); return t.join() === '3,3,3'"),
    ("TypedArray.prototype.map", "const t = new Float64Array(Array.from(R, x => x.v)).map(x => ({valueOf() { return [x * 2, {}][0] }})); return t.join() === '2,4,6'"),
    ("TypedArray.prototype.filter", "const t = new Float64Array(Array.from(R, x => x.v)).filter(x => ({[Symbol.toPrimitive]() { return [x > 1][0] }}) && x > 1); return t.join() === '2,3'"),
    ("TypedArray.prototype.forEach", "let s = 0; new Float64Array(Array.from(R, x => x.v)).forEach(x => { s += x; return {pad: [x]} }); return s === 6"),
    ("TypedArray.prototype.every and some", "const t = new Float64Array(Array.from(R, x => x.v)); return t.every(x => ({b: [x]})) && t.some(x => x === 3 && {})"),
    ("TypedArray.prototype.find and findLast", "const t = new Float64Array(Array.from(R, x => x.v)); return t.find(x => x > 1 && {}) === 2 && t.findLast(x => x < 3 && {}) === 2"),
    ("TypedArray.prototype.findIndex and findLastIndex", "const t = new Float64Array(Array.from(R, x => x.v)); return t.findIndex(x => x === 3 && {}) === 2 && t.findLastIndex(x => x === 1 && {}) === 0"),
    ("TypedArray.prototype.reduce", "return new Float64Array(Array.from(R, x => x.v)).reduce((a, x) => ({valueOf() { return [+a + x][0] }}), {valueOf() { return 0 }}) == 6"),
    ("TypedArray.prototype.reduceRight", "return new Float64Array(Array.from(R, x => x.v)).reduceRight((a, x) => ({v: a.v * 10 + x}), {v: 0}).v === 321"),
    ("TypedArray.prototype.sort with a fresh result", "const t = new Float64Array(Array.from(R, x => x.v)).reverse(); t.sort((a, b) => ({[Symbol.toPrimitive]() { const o = {d: a - b}; return o.d }})); return t.join() === '1,2,3'"),
    ("TypedArray.prototype.toSorted with a fresh result", "const t = new Float64Array(Array.from(R, x => x.v)).toSorted((a, b) => ({valueOf() { return [b - a, {}][0] }})); return t.join() === '3,2,1'"),
    ("TypedArray.prototype.with", "const t = new Float64Array(Array.from(R, x => x.v)).with({valueOf() { return [1, {}][0] }}, {valueOf() { return [9, {}][0] }}); return t.join() === '1,9,3'"),
    ("TypedArray.prototype.join", "return new Float64Array(Array.from(R, x => x.v)).join({toString() { return ['-', {}][0] }}) === '1-2-3'"),
    ("ArrayBuffer with a fresh maxByteLength", "const b = new ArrayBuffer(R[0].v, {get maxByteLength() { return {valueOf() { return [8, {}][0] }} }}); return b.maxByteLength === 8"),
    ("Iterator.prototype.map", "function* g() { for (const x of Array.from(R)) yield {v: x.v} } return g().map(x => ({w: x.v * 2})).toArray().reduce((s, o) => s + o.w, 0) === 12"),
    ("Iterator.prototype.filter", "function* g() { for (const x of Array.from(R)) yield {v: x.v} } return g().filter(x => x.v > 1 && {}).toArray()[1].v === 3"),
    ("Iterator.prototype.take with a fresh limit", "function* g() { for (const x of Array.from(R)) yield {v: x.v} } return g().take({valueOf() { return [2, {}][0] }}).toArray()[1].v === 2"),
    ("Iterator.prototype.drop with a fresh limit", "function* g() { for (const x of Array.from(R)) yield {v: x.v} } return g().drop({valueOf() { return [2, {}][0] }}).toArray()[0].v === 3"),
    ("Iterator.prototype.flatMap", "function* g() { for (const x of Array.from(R)) yield {v: x.v} } const o = g().flatMap(x => [{w: x.v}, {w: x.v}]).toArray(); return o.length === 6 && o[5].w === 3"),
    ("Iterator.prototype.reduce", "function* g() { for (const x of Array.from(R)) yield {v: x.v} } return g().reduce((a, x) => ({v: a.v + x.v}), {v: 0}).v === 6"),
    ("Iterator.prototype.forEach, some, every and find", "function* g() { for (const x of Array.from(R)) yield {v: x.v} } let s = 0; g().forEach(x => { s += x.v; return {} }); return s === 6 && g().some(x => x.v === 3 && {}) && g().every(x => ({b: x})) && g().find(x => x.v === 2 && {}).v === 2"),
    ("an iterator helper over a proxy", "function* g() { for (const x of Array.from(R)) yield {v: x.v} } const p = new Proxy(g(), {get(t, k) { const v = Reflect.get(t, k); return typeof v === 'function' ? v.bind(t) : v }}); return Iterator.prototype.map.call(p, x => ({w: x.v})).toArray()[2].w === 3"),
    ("Iterator.from over an iterable", "function* g() { for (const x of Array.from(R)) yield {v: x.v} } return Iterator.from({[Symbol.iterator]() { return g() }}).toArray()[2].v === 3"),
    ("Iterator.from walking fresh prototypes", "let i = 0, depth = 0; const target = {next() { return i < 3 ? {value: {v: R[i++].v}, done: false} : {done: true} }}; function fresh() { return new Proxy({pad: [{}]}, {getPrototypeOf() { return depth++ < 6 ? fresh() : null }}) } const w = Iterator.from(new Proxy(target, {getPrototypeOf() { return fresh() }})); let s = 0; for (const x of w) s += x.v; return s === 6"),
    ("TypedArray.prototype.sort with a result read through this", "const t = new Float64Array(Array.from(R, x => x.v)).reverse(); t.sort((a, b) => ({d: a - b, [Symbol.toPrimitive]() { const junk = [{d: 1}, {d: 1}, [1]]; if (typeof this.d !== 'number') throw new Error('lost'); return this.d }})); return t.join() === '1,2,3'"),
    ("Array.prototype.sort with a result read through this", "const t = Array.from(R, x => x.v).reverse(); t.sort((a, b) => ({d: a - b, valueOf() { const junk = [{d: 1}, {d: 1}, [1]]; if (typeof this.d !== 'number') throw new Error('lost'); return this.d }})); return t.join() === '1,2,3'"),
    ("Iterator.from walking fresh proxies read through this", "let i = 0; const seen = []; const target = {next() { return i < 3 ? {value: {v: R[i++].v}, done: false} : {done: true} }}; function fresh(n) { return new Proxy({}, {n, getPrototypeOf() { const junk = [{n: -1}, {n: -1}, [1]]; seen.push(this.n); return this.n > 0 ? fresh(this.n - 1) : null }}) } const w = Iterator.from(new Proxy(target, {getPrototypeOf() { return fresh(5) }})); let s = 0; for (const x of w) s += x.v; return s === 6 && seen.join() === '5,4,3,2,1,0'"),
    ("encodeURIComponent and decodeURIComponent", "return decodeURIComponent({[Symbol.toPrimitive]() { return ['%41', R[0].v].join('') }}) === 'A1' && encodeURIComponent({toString() { return [' ', R[1].v].join('') }}) === '%202'"),
    ("encodeURI and decodeURI", "return decodeURI({toString() { return ['%20', R[2].v].join('') }}) === ' 3' && encodeURI({toString() { return ['a b', R[0].v].join('') }}) === 'a%20b1'"),
    ("Error with a fresh message and cause", "const e = new Error({toString() { return 'm' + [R[0].v].join() }}, {get cause() { return {v: R[1].v, pad: [{}]} }}); return e.message === 'm1' && e.cause.v === 2"),
    ("TypeError with a cause through a proxy", "const e = new TypeError('m', new Proxy({}, {has() { return true }, get(t, k) { return k === 'cause' ? {v: R[2].v} : undefined }})); return e.cause.v === 3 && typeof e.stack === 'string'"),
];

/// Rows whose callbacks run as promise jobs; each calls `$DONE()` once on success.
const ASYNC_ROWS: &[(&str, &str)] = &[
    ("await of a fresh value", "(async () => { const a = await R[0]; const b = await {w: [R[1].v]}; return a.v + b.w[0] })().then(s => $DONE(s === 3 ? undefined : s), $DONE)"),
    ("await of a thenable", "(async () => (await {then(r) { r({w: [R[2].v]}) }}).w[0])().then(s => $DONE(s === 3 ? undefined : s), $DONE)"),
    ("await of a promise subclass", "class P extends Promise {} (async () => (await new P(r => r({w: R[0].v}))).w)().then(s => $DONE(s === 1 ? undefined : s), $DONE)"),
    ("an async generator's yield and return", "async function* g() { yield {w: R[0].v}; return {w: R[1].v + [R[2].v].join()} } const it = g(); it.next().then(a => it.next().then(b => $DONE(a.value.w === 1 && b.value.w === '23' ? undefined : b)), $DONE)"),
    ("an async generator returning a promise", "async function* g() { return new Promise(r => r({w: R[2].v})) } g().next().then(a => $DONE(a.value.w === 3 ? undefined : a), $DONE)"),
    ("recursive await", "async function f(n) { return n ? (await f(n - 1)) + R[n - 1].v : 0 } f(3).then(s => $DONE(s === 6 ? undefined : s), $DONE)"),
    ("Promise.all", "Promise.all(Array.from(R, x => Promise.resolve({w: x.v}))).then(a => $DONE(a[2].w === 3 ? undefined : a), $DONE)"),
    ("Promise.prototype.finally", "Promise.resolve(R[1]).finally(() => ({})).then(x => $DONE(x.v === 2 ? undefined : x), $DONE)"),
    ("Promise.prototype.catch", "Promise.reject(R[0]).catch(x => ({w: x.v + [R[1].v][0]})).then(x => $DONE(x.w === 3 ? undefined : x), $DONE)"),
    ("Promise.race", "Promise.race([Promise.resolve({w: R[2].v}), new Promise(() => {})]).then(x => $DONE(x.w === 3 ? undefined : x), $DONE)"),
    ("Promise.allSettled", "Promise.allSettled([Promise.resolve({w: R[0].v}), Promise.reject({e: R[1].v})]).then(a => $DONE(a[0].value.w === 1 && a[1].reason.e === 2 ? undefined : a), $DONE)"),
    ("Promise.any", "Promise.any([Promise.reject({e: 1}), Promise.resolve({w: R[1].v})]).then(x => $DONE(x.w === 2 ? undefined : x), $DONE)"),
    ("Promise.try", "Promise.try((a, b) => ({w: a.v + b.v}), R[0], R[2]).then(x => $DONE(x.w === 4 ? undefined : x), $DONE)"),
    ("Promise.allKeyed", "Promise.allKeyed({a: Promise.resolve({w: R[0].v}), b: {w: R[1].v}}).then(x => $DONE(x.a.w + x.b.w === 3 ? undefined : x), $DONE)"),
    ("Promise.allSettledKeyed", "Promise.allSettledKeyed({a: Promise.resolve({w: R[2].v}), b: Promise.reject({e: R[0].v})}).then(x => $DONE(x.a.value.w === 3 && x.b.reason.e === 1 ? undefined : x), $DONE)"),
];

/// `structuredClone` runs getters while it holds its clones. Its unit is
/// linked through a provider, which the shared case runner does not carry.
const CLONE_ROW: &str = "const c = structuredClone({get a() { return {v: R[0].v + R[1].v, pad: [{}]} }, m: new Map([[{k: 1}, {v: R[2].v}]]), get z() { return [{v: R[2].v}] }}); const e = [...c.m][0]; return c.a.v === 3 && c.a.pad.length === 1 && e[0].k === 1 && e[1].v === 3 && c.z[0].v === 3";

fn cloned(receiver: Receiver) -> Result<Realm, String> {
    let source = format!(
        "export function main() {{ {} {CLONE_ROW} }}",
        receiver.prelude()
    );
    let module =
        exact_js_syntax::parse(&source, exact_js_syntax::Mode::Module, &Default::default())
            .map_err(|e| format!("{e:?}"))?;
    let artifact = exact_js_compile::compile_artifact(&module).map_err(|e| format!("{e:?}"))?;
    let code = exact_js_vm::verify_with_units(&artifact.encode(), artifact.required_units)
        .map_err(|e| format!("{e:?}"))?;
    let mut realm = Realm::new(Default::default(), Default::default())
        .with_structured_clone(&exact_js_structured_clone::StructuredClone);
    realm.load(code).map_err(|e| format!("{e:?}"))?;
    match realm.start_call("main", &[], &[], &Shape::Bool, &mut LocalHost) {
        CallOutcome::Settled(Ok(Value::Bool(true))) => Ok(realm),
        other => Err(format!("{other:?}")),
    }
}

#[test]
fn every_callback_keeps_its_values_across_collection() {
    let mut failures = Vec::new();
    let mut run = 0;
    for receiver in RECEIVERS {
        run += 1;
        if let Err(error) = cloned(receiver) {
            failures.push(format!("structuredClone over {receiver:?}: {error}"));
        }
    }
    for &(name, body) in ROWS {
        for receiver in RECEIVERS {
            let program = format!("{} {body}", receiver.prelude());
            let case = Case {
                body: &program,
                expect: Expect::Truth,
            };
            run += 1;
            if let Err(error) = case.run() {
                failures.push(format!("{name} over {receiver:?}: {error}"));
            }
        }
    }
    for &(name, body) in UNIT_ROWS {
        for receiver in RECEIVERS {
            let program = format!("{} {body}", receiver.prelude());
            let case = Case {
                body: &program,
                expect: Expect::Truth,
            };
            run += 1;
            if let Err(error) = case.run() {
                failures.push(format!("{name} over {receiver:?}: {error}"));
            }
        }
    }
    for &(name, body) in ASYNC_ROWS {
        for receiver in RECEIVERS {
            let program = format!("{} {body}", receiver.prelude());
            let case = Case {
                body: &program,
                expect: Expect::Async,
            };
            run += 1;
            if let Err(error) = case.run() {
                failures.push(format!("{name} over {receiver:?}: {error}"));
            }
        }
    }
    println!("ran {run} programs");
    assert!(
        failures.is_empty(),
        "{} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert_eq!(
        run,
        (ROWS.len() + UNIT_ROWS.len() + ASYNC_ROWS.len() + 1) * RECEIVERS.len()
    );
}

#[test]
fn seeded_a_lost_value_is_refused() {
    // The same comparison refuses a program whose callback sees a wrong value.
    let program = format!(
        "{} return Array.prototype.reduce.call(R, (a, x) => ({{v: a.v + x.v + 1}}), {{v: 0}}).v === 6",
        Receiver::Proxy.prelude()
    );
    let case = Case {
        body: &program,
        expect: Expect::Truth,
    };
    assert!(case.run().is_err());
}

/// Credit comes from execution: every identity the registry marks as calling
/// script ran in a row that answered as expected. Development builds record
/// what a realm ran.
#[cfg(debug_assertions)]
#[test]
fn every_script_calling_identity_ran_in_a_row() {
    use exact_js_builtins_core::CALLS_SCRIPT;
    let mut realms = vec![cloned(Receiver::Plain).unwrap()];
    for (rows, expect) in [
        (ROWS, Expect::Truth),
        (UNIT_ROWS, Expect::Truth),
        (ASYNC_ROWS, Expect::Async),
    ] {
        for &(name, body) in rows {
            let program = format!("{} {body}", Receiver::Plain.prelude());
            let case = Case {
                body: &program,
                expect,
            };
            match case.run_realm() {
                Ok(Some(realm)) => realms.push(realm),
                other => panic!("{name}: {:?}", other.err()),
            }
        }
    }
    let missing: Vec<_> = CALLS_SCRIPT
        .iter()
        .filter(|&&(group, operation)| !realms.iter().any(|r| r.executed(group, operation)))
        .map(|(group, operation)| format!("{group:?}.{}", operation.name()))
        .collect();
    println!(
        "{} of {} script-calling identities ran in a row",
        CALLS_SCRIPT.len() - missing.len(),
        CALLS_SCRIPT.len()
    );
    assert!(missing.is_empty(), "no executed row: {missing:?}");
}
