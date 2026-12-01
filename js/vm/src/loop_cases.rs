//! Programs and call sequences drawn by the interpreter differentials.
/// The module scope makes no object, so a realm that has run no call has
/// made no prototype. Keys arrive as parameters, so every keyed access is
/// computed.
pub(super) const SOURCE: &str = r#"
let G = 3;
let keep;
let S;
function held() { if (keep === undefined) keep = []; return keep; }
function sym() { if (S === undefined) S = Symbol('k'); return S; }
function inOwn(n, k) {
    let c = 0;
    for (let j = 0; j < n; j++) { const o = {x: j}; if (k in o) c += 1; }
    return c;
}
function readOwn(n, k) {
    let s = 0;
    for (let j = 0; j < n; j++) { const o = {x: j + 1}; s += o[k]; }
    return s;
}
function inRow(n, k, row) {
    const o = {x: 0};
    let c = 0;
    for (let j = 0; j < n; j++) { if (k in o) c += 1; if (k in row) c += 2; }
    return c + row.x;
}
function readRow(n, k, row) {
    const o = {x: 0};
    let s = 0;
    for (let j = 0; j < n; j++) { s += o[k]; s += row[k]; }
    return s;
}
function adds(n, k) {
    const h = held();
    for (let j = 0; j <= n; j++) { const t = {a: j, b: 2, c: 3, d: 4}; t[k] = j; h.push(t); }
    return h.length;
}
function addsSmall(n, k) {
    const h = held();
    for (let j = 0; j <= n; j++) { const t = {a: j}; t[k] = j; h.push(t); }
    return h.length;
}
function inherited(n, k, z) {
    const o = {a: 1};
    let c = 0;
    for (let j = 0; j < n; j++) {
        if (typeof o[k] === 'function') c += 1;
        if (o[z] === undefined) c += 2;
        if (k in o) c += 4;
        if (z in o) c += 8;
    }
    return c;
}
function kinds(n) {
    const a = [1, 2, 3], m = new Map(), s = new Set();
    let c = 0;
    for (let j = 0; j <= n; j++) {
        if (typeof a.push === 'function') c += 1;
        c += a.length;
        if (typeof m.has === 'function') c += 1;
        if (typeof s.add === 'function') c += 1;
        if (typeof Array.isArray === 'function') c += 1;
    }
    return c;
}
function arraySymbol(n) {
    const a = [1], it = Symbol.iterator;
    let c = 0;
    for (let j = 0; j <= n; j++) { if (typeof a[it] === 'function') c += 1; if (it in a) c += 2; }
    return c;
}
function strings(n, k) {
    const L = k.repeat(64), R = 'a'.concat('b').repeat(64);
    let c = 0;
    for (let j = 0; j < n; j++) {
        if (L === R) c += 1;
        const e = L === k;
        if (!e) c += 2;
        if (R === L) c += 4;
    }
    return c;
}
function types(n) {
    const vs = [1, 'a', true, undefined, null, {}, () => 1, Symbol.iterator, -0];
    let c = 0;
    for (let j = 0; j < n; j++) {
        for (let i = 0; i < vs.length; i++) {
            const t = typeof vs[i];
            if (t === 'number') c += 1;
            else if (t === 'string') c += 2;
            else if (t === 'function') c += 3;
            else if (t === 'object') c += 4;
            else c += 5;
        }
    }
    return c;
}
function bits(n) {
    let x = 0;
    for (let j = 0; j < n + 2; j++) {
        x = (x + j * 1e10 + 0.5) | 0;
        x = x ^ 255;
        x = (x << 3) >> 1;
        x = x >>> 2;
        x = x & 0xffff;
    }
    return x;
}
function fused(n) {
    let c = 0;
    const bump = () => { c = c + 1; return c; };
    const twice = () => c + c;
    let s = 0;
    for (let i = 0; i < n + 2; i++) {
        s += bump() + twice();
        if (i <= 1 || i >= 3) s += 2;
        if (i === n) s += 5;
        let a = i, b = a;
        s += b;
    }
    G = G + 1;
    return s + G;
}
function instances(n, k) {
    class C { constructor(v) { this.x = v; this.y = 2; } }
    let s = 0;
    for (let j = 0; j <= n; j++) {
        const o = new C(j);
        s += o[k];
        if (k in o) s += 1;
        if (o instanceof C) s += 2;
    }
    return s;
}
function addsBack(n, k) {
    const h = held(), from = h.length;
    for (let j = 0; j <= n; j++) { const t = {a: j, b: 2, c: 3, d: 4}; t[k] = j; h.push(t); }
    let c = 0;
    for (let j = from; j < h.length; j++) { const t = h[j]; c += t[k]; if (k in t) c += 1; }
    return c + h.length;
}
function kindKeys(n, x) {
    const a = [1, 2, 3], m = new Map(), s = new Set(), f = Array.isArray, it = Symbol.iterator;
    const rs = [a, m, s, f], ks = ['push', 'length', 'has', 'add', 'name', 'zz', '1', it, x];
    let c = 0;
    for (let j = 0; j <= n; j++) {
        for (let r = 0; r < 4; r++) {
            const o = rs[r];
            for (let i = 0; i < 9; i++) {
                const k = ks[i], v = o[k];
                if (typeof v === 'number') c += v; else if (v !== undefined) c += 1;
                if (k in o) c += 2;
            }
        }
    }
    return c;
}
function symbolKeys(n) {
    const k = sym(), it = Symbol.iterator;
    class C { [it]() { return 1; } }
    const o = {a: 1}, i = new C();
    o[k] = 2;
    let c = 0;
    for (let j = 0; j <= n; j++) {
        c += o[k];
        if (o[it] === undefined) c += 1;
        if (it in o) c += 2;
        if (k in o) c += 4;
        if (typeof i[it] === 'function') c += 8;
        if (it in i) c += 16;
        if (i[k] === undefined) c += 32;
        if (k in i) c += 64;
    }
    return c;
}
function proxied(n, k) {
    let has = 0, get = 0;
    const p = new Proxy({}, {
        has(t, key) { has += 1; return false; },
        get(t, key) { get += 1; return undefined; },
    });
    const o = Object.create(p);
    let c = 0;
    for (let j = 0; j <= n; j++) { if (k in o) c += 1; if (o[k] === undefined) c += 2; }
    return has * 10000 + get * 100 + c;
}
function forward(f) { return f(); }
function callbacks(n) {
    let s = 0, t = 1;
    for (let j = 0; j <= n; j++) {
        const u = j + 2;
        s += forward(() => { t = t + 1; return t + u; });
        s += forward(() => u + j + t, j);
    }
    return s + t;
}
function counted() { return arguments.length; }
function argumentCounts(n) {
    let s = 0;
    for (let j = 0; j <= n; j++) s += counted(j, j) + counted() + counted(1, 2, 3);
    return s;
}
function lazyArrays(n) {
    let s = 0;
    for (let j = 0; j <= n; j++) {
        const a = [];
        s += a.length;
        if (j > 0) { a.push(j); a.push(j + 1); }
        s += a.length;
    }
    return s;
}
function spreads(n, k) {
    const from = {a: 1, b: 2};
    let s = 0;
    for (let j = 0; j <= n; j++) { const o = {...from, c: j}; s += o.a + o.c + o[k]; }
    return s;
}
function arrayLoops(n) {
    const a = [1, 2, 3];
    let s = 0;
    for (let j = 0; j <= n; j++) {
        for (const v of a) s += v + j;
        for (const v of a) { if (v > j + 1) break; s += v; }
    }
    return s;
}
function fields(n, k) {
    class P {
        #h = 3; x = 1; y = 2;
        constructor(v) { this.z = v; }
        h() { this.#h = this.#h + 1; return this.#h; }
        static has(o) { return #h in o; }
    }
    class Q extends P { w = 4; }
    let s = 0;
    for (let j = 0; j <= n; j++) {
        const o = new Q(j);
        s += o.x + o.z + o.w + o.h() + o[k];
        if (P.has(o)) s += 1;
    }
    return s;
}
function* inner(n) { for (let j = 0; j <= n; j++) yield j; return 7; }
function* outer(n) { try { const r = yield* inner(n); yield r; } finally { G = G + 1; } }
function generators(n) {
    let s = 0;
    for (const v of outer(n)) s += v;
    const g = outer(n);
    s += g.next().value;
    try { g.throw(5); } catch (e) { s += e; }
    const h = outer(n);
    h.next();
    return s + h.return(9).value + G;
}
function install() {
    const m = new Map(), s = new Set(), it = Symbol.iterator;
    return 'a'.repeat(1).concat('b').length + m.size + s.size + (typeof it.toString === 'function' ? 1 : 0);
}
function warm() {
    return install() + inherited(2, 'toString', 'zz') + kinds(1) + readOwn(2, 'x') + inOwn(2, 'x');
}
export function main(i, n, row, rec) {
    switch (i) {
        case 0: return inOwn(n, 'x');
        case 1: return readOwn(n, 'x');
        case 2: return inRow(n, 'x', rec === 1 ? row : {x: 7});
        case 3: return readRow(n, 'x', rec === 1 ? row : {x: 7});
        case 4: return adds(n, 'e');
        case 5: return addsSmall(n, 'b');
        case 6: return inherited(n, 'toString', 'zz');
        case 7: return kinds(n);
        case 8: return arraySymbol(n);
        case 9: return strings(n, 'ab');
        case 10: return types(n);
        case 11: return bits(n);
        case 12: return fused(n);
        case 13: return instances(n, 'y');
        case 14: return addsBack(n, sym());
        case 15: return addsBack(n, 'm'.concat('k'));
        case 16: return kindKeys(n, 'size');
        case 17: return symbolKeys(n);
        case 18: return proxied(n, 'x');
        case 19: return callbacks(n);
        case 20: return argumentCounts(n);
        case 21: return lazyArrays(n);
        case 22: return spreads(n, 'b');
        case 23: return arrayLoops(n);
        case 24: return fields(n, 'y');
        case 25: return generators(n);
        case 26: return n;
        case 27: return install();
        default: return warm();
    }
}
"#;

/// Statements 19 on are the forms of fuel schedule 11: a callback run from
/// its caller's registers, an argument count, an empty array not yet made,
/// a literal from a spread, an array stepped in place, fields and private
/// names under `new`, and generators suspended at points.
pub(super) const STATEMENTS: u32 = 26;
/// The first call of every compiled case: one that installs the families
/// the statements use, or one that also fills the caches of several.
pub(super) const INSTALL: u32 = 27;
pub(super) const WARM: u32 = 99;

#[derive(Clone, Copy, Debug)]
pub(super) enum Boundary {
    None,
    Snapshot,
    Restore,
    Fork,
}

#[derive(Clone, Debug)]
pub(super) struct Case {
    /// The assembled program, run in a realm that has made nothing, rather
    /// than the compiled module.
    pub(super) assembled: bool,
    /// Each call's statement and count.
    pub(super) calls: Vec<(u32, u32)>,
    /// Whether the first call fills caches as well as installing families.
    pub(super) warm: bool,
    /// Whether the keyed statements read the host record, not an object.
    pub(super) record: bool,
    /// The lifetime fuel counter at the start, as a restored image holds it.
    pub(super) counter: u64,
    /// The boundary and the call it follows.
    pub(super) boundary: (Boundary, usize),
    /// A seeded defect of the loop's side (`Realm::loop_seed`), or 0.
    pub(super) seed: u8,
}

/// splitmix64.
pub(super) struct Rng(pub(super) u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

pub(super) const COUNTERS: [u64; 3] = [0, u64::MAX / 2, u64::MAX];

/// A case of one to three calls, each repeating the last or drawn afresh;
/// one in eight runs the assembled program in a realm that has made
/// nothing.
pub(super) fn generate(rng: &mut Rng) -> Case {
    let assembled = rng.below(8) == 0;
    let statements = if assembled { 3 } else { STATEMENTS };
    let mut calls = vec![];
    for _ in 0..1 + rng.below(3) {
        let statement = if !calls.is_empty() && rng.below(2) == 0 {
            calls.last().map(|&(s, _)| s).unwrap()
        } else {
            rng.below(u64::from(statements)) as u32
        };
        calls.push((statement, 1 + rng.below(2) as u32));
    }
    let boundary = match rng.below(4) {
        0 => Boundary::None,
        1 => Boundary::Snapshot,
        2 => Boundary::Restore,
        _ => Boundary::Fork,
    };
    let at = rng.below(calls.len() as u64) as usize;
    Case {
        assembled,
        calls,
        warm: rng.below(2) == 0,
        record: rng.below(2) == 0,
        counter: COUNTERS[rng.below(3) as usize],
        boundary: (boundary, at),
        seed: 0,
    }
}

