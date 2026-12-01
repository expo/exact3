//! The judge's programs for the value word and the register window (LLP
//! 1189 E1, §12.3): every form of call at several depths, the deepest
//! nesting a realm allows and the refusal one past it, and every kind of
//! value through the words that read or write a register.
use super::{compile, Program};

/// Every form of call, each recursing `depth` levels: a function, a method
/// whose window begins at its receiver, `new` and `super`, `call` and
/// `apply`, a bound function, a getter and a setter, a proxy's traps, a
/// callback run by a built-in, a generator delegating and resumed, an async
/// function, `arguments`, rest and default parameters, fewer and more
/// arguments than parameters, a throw unwinding several windows with and
/// without a built-in's between, windows lent one inside another, a window
/// lent below registers the caller has filled, and registers read after a
/// call.
const FORMS: &str = r#"
let gState = 3;
function plain(d, a) { return d <= 0 ? a : plain(d - 1, a + 1) + 1; }
const holder = {
  k: 2, d: 0,
  m(d, a) { return d <= 0 ? a + this.k : this.m(d - 1, a + 1) + 1; },
  get g() { if (this.d <= 0) return this.k; this.d -= 1; return this.g + 1; },
  set s(v) { if (v > 0) this.s = v - 1; else gState = (gState + this.k) & 1023; },
};
class Link {
  constructor(d, a) { this.a = a; this.next = d <= 0 ? null : new Link(d - 1, a + 1); }
  len() { return this.next === null ? this.a : this.next.len() + 1; }
  static make(d, a) { return new Link(d, a); }
}
class Tail extends Link {
  constructor(d, a) { super(d > 2 ? 2 : d, a); this.t = d; }
  len() { return super.len() + this.t; }
}
function viaCall(d, a) { return d <= 0 ? a : viaCall.call(undefined, d - 1, a + 1) + 1; }
function viaApply(d, a) { return d <= 0 ? a : viaApply.apply(undefined, [d - 1, a + 1]) + 1; }
function boundBody(k, d, a) { return d <= 0 ? a + k + this.k : bound(d - 1, a + 1) + 1; }
const bound = boundBody.bind(holder, 5);
const trapped = new Proxy(function (d, a) { return a; }, {
  apply(target, self, list) {
    return list[0] <= 0 ? target(0, list[1]) : trapped(list[0] - 1, list[1] + 1) + 1;
  },
});
const watched = new Proxy({ k: 4 }, {
  get(target, key) { return key === 'k' ? target.k + (gState % 3) : undefined; },
  has(target, key) { return key === 'k'; },
});
function viaCallback(d, a) { return d <= 0 ? a : [a].map((x) => viaCallback(d - 1, x + 1))[0] + 1; }
function* chain(d, a) {
  if (d > 0) { const r = yield* chain(d - 1, a + 1); yield r; return r + 1; }
  yield a;
  return a;
}
function viaGenerator(d, a) { let s = 0; for (const v of chain(d, a)) s += v; return s; }
function resumed(d, a) {
  const g = chain(d, a);
  let s = 0;
  let r = g.next();
  while (!r.done) { s += r.value + plain(1, s & 3); r = g.next(s); }
  return s + r.value;
}
async function later(d, a) {
  if (d <= 0) return a;
  const v = await later(d - 1, a + 1);
  gState = (gState + v) & 1023;
  return v + 1;
}
function viaAsync(d, a) { later(d, a).then((v) => { gState = (gState + v) & 1023; }); return gState; }
function counted(d) {
  return d <= 0
    ? arguments.length
    : counted(d - 1, d, d + 1) + arguments.length + (arguments.length > 1 ? arguments[1] : 0);
}
function gathered(d, ...more) {
  return d <= 0
    ? more.length
    : gathered(d - 1, ...more, d) + more.length + (more.length ? more[more.length - 1] : 0);
}
function defaulted(d, a = d + 1, b = a * 2) { return d <= 0 ? a + b : defaulted(d - 1) + defaulted(0, b); }
function fewer(a, b, c, d) {
  return (a === undefined ? 1 : 0) + (b === undefined ? 2 : 0) + (c === undefined ? 4 : 0) + (d === undefined ? 8 : 0);
}
function more() { return fewer() + fewer(1) * 16 + fewer(1, 2, 3, 4, 5, 6) * 256 + plain.length; }
function unwind(d, v) {
  if (d <= 0) throw new RangeError('deep' + v);
  try { return unwind(d - 1, v) + 1; } finally { gState = (gState + 1) & 1023; }
}
function caught(d, v) { try { return unwind(d, v); } catch (e) { return e.message.length + d; } }
function crossed(d, a) { if (d <= 0) throw a; return [a].map((x) => crossed(d - 1, x + 1))[0]; }
function lent(a, b, c) {
  const t = a + b;
  const u = holder.m(1, t) + holder.m(0, c);
  return t + u + plain(2, c) + holder.m(2, a);
}
function after(a) {
  const x = a + 1;
  const y = [a];
  const r = plain(2, a);
  const s = holder.m(1, r);
  return x + y[0] + r + s + a;
}
function filled(a) {
  const big = [a, a + 1, a + 2, a + 3, a + 4, a + 5][3];
  return holder.m(1, big) + [big, a, big + 1, a + 2, big + 3, a + 4, 7, 8].length + holder.m(2, a) + big;
}
export function run(form, depth) {
  const a = depth & 3;
  switch (form) {
    case 0: return plain(depth, a);
    case 1: return holder.m(depth, a);
    case 2: return new Link(depth, a).len() + Link.make(depth, 1).len() + new Tail(depth, a).len();
    case 3: return viaCall(depth, a) + viaApply(depth, a);
    case 4: return bound(depth, a);
    case 5: holder.d = depth; holder.s = depth; return holder.g;
    case 6: return trapped(depth, a) + watched.k + ('k' in watched ? 1 : 0) + ('z' in watched ? 2 : 0);
    case 7: return viaCallback(depth, a);
    case 8: return viaGenerator(depth, a) + resumed(depth, a);
    case 9: return viaAsync(depth, a);
    case 10: return counted(depth) + gathered(depth, a) + defaulted(depth) + more();
    case 11: return caught(depth, a) + gState;
    case 12: try { return crossed(depth, a); } catch (e) { return e + 100; }
    case 13: return lent(depth, a, 7) + after(depth);
    case 14: return filled(depth) + filled(a);
  }
  return -1;
}
"#;
const FORM_COUNT: usize = 15;

/// Each form recursing until the realm refuses another window, which the
/// deepest level catches, and one whose refusal unwinds every window. A
/// form that reaches the frame limit costs more than the judge's every-limit
/// bound, so it is read whole, live, restored and forked.
const EDGES: &str = r#"
let gState = 3;
function plainEdge(d) { gState = (gState + d) & 1023; try { return plainEdge(d + 1); } catch (e) { return d; } }
const hold = { m(d) { gState = (gState + d) & 1023; try { return this.m(d + 1); } catch (e) { return d; } } };
class Deep {
  constructor(d) { gState = (gState + d) & 1023; try { this.d = new Deep(d + 1).d; } catch (e) { this.d = d; } }
}
function applyEdge(d) { gState = (gState + d) & 1023; try { return applyEdge.apply(undefined, [d + 1]); } catch (e) { return d; } }
function callbackEdge(d) { try { return [d + 1].map((x) => callbackEdge(x))[0]; } catch (e) { return d; } }
function* genEdge(d) { try { return yield* genEdge(d + 1); } catch (e) { return d; } }
function throwEdge(d) { gState = (gState + 1) & 1023; return throwEdge(d + 1) + 1; }
export function edge(form) {
  switch (form) {
    case 0: return plainEdge(0);
    case 1: return hold.m(0);
    case 2: return new Deep(0).d;
    case 3: return applyEdge(0);
    case 4: return callbackEdge(0);
    case 5: return genEdge(0).next().value;
    case 6: try { return throwEdge(0); } catch (e) { return e instanceof RangeError ? gState : -1; }
  }
  return -1;
}
"#;
const EDGE_COUNT: usize = 7;

/// Values of every kind, and `kinds(round)`, which takes one pair of them
/// (the rounds step through the table by 11 and by 7, so the first few meet
/// an integer, a string, an object, a function, a double and a symbol)
/// through the words that read or write a register: copies, cells, captures
/// and globals, branches, `!`, both equalities, arithmetic, comparison and
/// bitwise operators, the conversions, `typeof`, property and element reads
/// and writes with the value as receiver and as key, `in`, `instanceof`,
/// calls with the value as callee, receiver and argument, `new`, spread, a
/// template, the short-circuit operators, a throw and a generator's resume.
/// Its answer names every result.
const KINDS: &str = r#"
const sy = Symbol('s');
function fn() { return 1; }
class Cls { constructor() { this.v = 1; } }
function* each(v) { const got = yield v; return got; }
const values = [
  2, -0, 1, -1, 0, 7, 2147483647, -2147483648, 4294967296.5, 0.1, NaN, '12', -Infinity,
  true, false, null, undefined, '', 'a', Infinity, sy, ' 3 ', {}, { valueOf() { return 4; } }, [], [5],
  each(1), Cls, fn.bind(null), new Proxy({}, {}), new Map(), Math.max, new Cls(), fn, Promise.resolve(1),
];
function show(v) {
  const t = typeof v;
  if (t === 'number') return Object.is(v, -0) ? '-0' : String(v);
  if (t === 'string') return "'" + v + "'";
  if (t === 'symbol') return 'sym';
  if (t === 'function') return 'fn';
  if (t === 'object') return v === null ? 'null' : 'obj';
  return String(v);
}
function attempt(f) {
  try { return show(f()) + ','; } catch (e) { return 'E' + (e instanceof Error ? e.name : show(e)) + ','; }
}
let kept;
function pair(x, y) {
  let moved = x;
  let captured = y;
  const read = () => captured;
  kept = moved;
  let out = show(moved) + show(read()) + show(kept) + ':';
  out += (x ? 'T' : 'F') + (!x ? 'T' : 'F') + (x === y ? 'T' : 'F') + (x !== y ? 'T' : 'F') + (x == null ? 'T' : 'F') + (typeof x)[0];
  out += attempt(() => x == y) + attempt(() => x + y) + attempt(() => x - y) + attempt(() => x * y) + attempt(() => x / y) + attempt(() => x % y);
  out += attempt(() => x < y) + attempt(() => x <= y) + attempt(() => x > y) + attempt(() => x >= y);
  out += attempt(() => x & y) + attempt(() => x | y) + attempt(() => x ^ y) + attempt(() => x << y) + attempt(() => x >> y) + attempt(() => x >>> y);
  out += attempt(() => +x) + attempt(() => -x) + attempt(() => ~x) + attempt(() => { let z = x; z++; return z; }) + attempt(() => { let z = x; return --z; });
  out += attempt(() => x.a) + attempt(() => x[y]) + attempt(() => x[0]) + attempt(() => { x.a = y; return x.a; }) + attempt(() => y in x) + attempt(() => x instanceof Cls) + attempt(() => y instanceof x);
  out += attempt(() => x()) + attempt(() => x(y)) + attempt(() => new x(y)) + attempt(() => x.call(y)) + attempt(() => fn.call(x, y)) + attempt(() => [...x].length) + attempt(() => `${x}`);
  out += attempt(() => x ?? y) + attempt(() => x || y) + attempt(() => x && y) + attempt(() => x?.a) + attempt(() => { throw x; }) + attempt(() => { const g = each(x); g.next(); return g.next(y).value; });
  return out;
}
export function kinds(round) {
  const n = values.length;
  return pair(values[(round * 11) % n], values[(round * 7 + 3) % n]);
}
"#;

/// The programs: the forms at each of `depths`, the edges, and `rounds`
/// rounds of the kinds.
pub(super) fn programs(depths: &[usize], rounds: usize) -> Vec<Program> {
    let forms = (0..FORM_COUNT)
        .flat_map(|form| {
            depths
                .iter()
                .map(move |&depth| ("run", vec![form as f64, depth as f64], false))
        })
        .collect();
    let edges = (0..EDGE_COUNT)
        .map(|form| ("edge", vec![form as f64], false))
        .collect();
    let kinds = (0..rounds)
        .map(|round| ("kinds", vec![round as f64], true))
        .collect();
    vec![
        Program {
            name: "window-forms".into(),
            artifact: compile(FORMS),
            calls: forms,
        },
        Program {
            name: "window-edges".into(),
            artifact: compile(EDGES),
            calls: edges,
        },
        Program {
            name: "value-kinds".into(),
            artifact: compile(KINDS),
            calls: kinds,
        },
    ]
}
