//! The judge's programs for what a run of paid blocks completes without
//! leaving (LLP 1189 E1, §12.3): loops that hold calls and returns of every
//! outcome, and loops that hold a property read or store at a site in
//! every state.
use super::{compile, Program};

/// Loops that hold a call: of a function and of a method, each known to the
/// compiler and not; a callee that throws, caught in the loop and not; one
/// that allocates, so that some heap limit refuses it in every turn; a
/// generator and an async function suspended in their own loops; recursion
/// from a loop; a return from inside a loop; `new`, an accessor's call and
/// a constructor that answers another object; a built-in's callback; and a
/// call whose value is dropped. `floor` recurses from a loop until the
/// realm refuses another window.
const CALLS: &str = r#"
let gState = 3;
let hit = false;
const keep = [];
const cells = [];
function opaque(x) { cells.push(x); return cells[cells.length - 1]; }
function f(a) { return a + 1; }
const h = opaque(function (a, b) { return b === undefined ? a + 2 : a + b; });
const o = { k: 2, m(a) { return a + this.k; } };
const p = opaque({ k: 3, m(a) { return a * this.k; } });
function t(i) { if (i & 1) throw i; return 1; }
function mk(i) { return { v: i, w: [i, i + 1] }; }
function fill(n) { const a = []; for (let i = 0; i < n; i++) a.push({ v: i }); return a.length; }
function* steps(n) { let s = 0; for (let i = 0; i < n; i++) { const x = yield f(i) + s; s += x + h(i); } return s; }
async function waits(n) { let s = 0; for (let i = 0; i < n; i++) { s += await f(i); gState = (gState + s) & 1023; } return s; }
function down(d) { let s = 0; for (let i = 0; i < 2; i++) { s += d <= 0 ? i : down(d - 1) + 1; } return s; }
function early(n, k) { for (let i = 0; i < n; i++) { if (i === k) return i * 2; } return -1; }
class K { constructor(v) { this.v = v; } get g() { return this.v + 1; } set g(x) { this.v = x & 7; } }
function Made(v) { if (v & 1) return { v: 9 }; this.v = v; }
function deep(d) {
  let s = 0;
  for (let i = 0; i < 2 && !hit; i++) { try { s += deep(d + 1); } catch (e) { hit = true; return d; } }
  return s + 1;
}
export function calls(form, n) {
  let s = 0;
  switch (form) {
    case 0: for (let i = 0; i < n; i++) { s += f(i) + h(i) + h(i, s); } return s;
    case 1: for (let i = 0; i < n; i++) { s += o.m(i) + p.m(i); } return s;
    case 2: for (let i = 0; i < n; i++) { try { s += t(i); } catch (e) { s += e + 10; } } return s;
    case 3: for (let i = 0; i < n + 2; i++) { s += t(i >> 1); } return s;
    case 4: for (let i = 0; i < n; i++) { keep.push(mk(i)); s += fill(i) + keep.length; } return s;
    case 5: { const g = steps(n); let r = g.next(); while (!r.done) { s += r.value; r = g.next(s & 3); } return s + r.value; }
    case 6: waits(n).then((v) => { gState = (gState + v) & 1023; }); for (let i = 0; i < n; i++) { s += gState + f(i); } return s;
    case 7: for (let i = 0; i < n; i++) { s += down(i); } return s;
    case 8: for (let i = 0; i < n; i++) { s += early(n, i) + early(i, n); } return s;
    case 9: for (let i = 0; i < n; i++) { const k = new K(i); k.g = i + 5; s += k.g + new Made(i).v; f(i); h(s); } return s;
    case 10: for (let i = 0; i < n; i++) { s += [i, i + 1].map((x) => f(x) + o.m(x)).length + Math.max(f(i), 1); } return s;
  }
  return -1;
}
export function floor() { hit = false; return deep(0); }
"#;
const CALL_FORMS: usize = 11;

/// Loops that hold a property site in each state: absent, one shape,
/// several, more than a site keeps, a dictionary, a prototype's slot and a
/// method, an accessor read and stored through, a store that hits one shape
/// and several, a store that adds a slot, one that changes a shape, a store
/// refused and an array's length, computed keys and `in`, a prototype's
/// slot stored between reads and then shadowed, and a prototype replaced
/// under a remembered absence.
const SITES: &str = r#"
const one = { a: 1, b: 2 };
const shapes = [{ a: 1 }, { a: 2, b: 1 }, { b: 1, a: 3 }, { c: 1, a: 4, d: 2 }];
const many = [];
for (let i = 0; i < 10; i++) { const q = { a: i }; q['x' + i] = i; many.push(q); }
const dict = { a: 1, b: 2, c: 3 };
delete dict.b;
const proto = { p: 5, get acc() { return this.own + 1; }, set acc(v) { this.own = v & 15; } };
const child = Object.create(proto);
child.own = 2;
class P { constructor(v) { this.v = v; } get g() { return this.v; } set g(x) { this.v = x & 31; } m() { return this.v; } }
const inst = new P(3);
const frozen = Object.freeze({ a: 1 });
const arr = [1, 2, 3];
const keys = ['a', 'b', 'zz'];
export function sites(form, n) {
  let s = 0;
  switch (form) {
    case 0: for (let i = 0; i < n; i++) { s += one.zz === undefined ? 1 : 0; } return s;
    case 1: for (let i = 0; i < n; i++) { s += one.a + one.b; } return s;
    case 2: for (let i = 0; i < n + 2; i++) { const q = shapes[i % 4]; s += q.a; } return s;
    case 3: for (let i = 0; i < n + 8; i++) { const q = many[i % 10]; s += q.a; } return s;
    case 4: for (let i = 0; i < n; i++) { s += dict.a + dict.c + (dict.b === undefined ? 1 : 0); dict.c = (dict.c + i) & 63; } return s;
    case 5: for (let i = 0; i < n; i++) { s += child.p + child.own + inst.m() + inst.v; } return s;
    case 6: for (let i = 0; i < n; i++) { child.acc = i + s; s += child.acc + inst.g; inst.g = s; } return s;
    case 7: for (let i = 0; i < n + 2; i++) { one.a = (one.a + i) & 255; s += one.a; const q = shapes[i % 4]; q.a = s & 7; s += q.a; } return s;
    case 8: for (let i = 0; i < n; i++) { const q = {}; q.x = i; q.y = s; q.z = 1; s += q.x + q.y + q.z; } return s;
    case 9: for (let i = 0; i < n; i++) { const q = { a: i }; if (i & 1) q.b = 1; else q.c = 2; q.a = s + 1; s += q.a; delete q.a; q.a = 2; s += q.a; } return s;
    case 10: for (let i = 0; i < n; i++) { try { frozen.a = i; } catch (e) { s += 3; } s += frozen.a + arr.length; arr.length = 2 + (i & 1); arr[i & 1] = s; s += arr[0]; } return s;
    case 11: for (let i = 0; i < n; i++) { const k = keys[i % 3]; s += (one[k] === undefined ? 7 : one[k]) + (k in one ? 1 : 0); one[k === 'zz' ? 'a' : k] = s & 15; } return s;
    case 12: for (let i = 0; i < n; i++) { s += proto.p; proto.p = (proto.p + 1) & 7; s += child.p; if (i === 1) child.p = 40; } return s;
    case 13: for (let i = 0; i < n + 2; i++) { const q = shapes[i % 4]; if (i === 2) Object.setPrototypeOf(q, proto); s += q.p === undefined ? 1 : q.p; s += 'abc'.length + arr.length; } return s;
  }
  return -1;
}
"#;
const SITE_FORMS: usize = 14;

/// The programs: every form at each of `turns` turns of its loop, a few
/// forms to a program so that each is read at every limit in its own
/// time, and the recursion to the floor.
pub(super) fn programs(turns: &[usize]) -> Vec<Program> {
    let part = |name: &str, source: &str, export: &'static str, forms: std::ops::Range<usize>| {
        let calls = forms
            .flat_map(|form| {
                turns
                    .iter()
                    .map(move |&n| (export, vec![form as f64, n as f64], false))
            })
            .collect();
        Program {
            name: name.into(),
            artifact: compile(source),
            calls,
        }
    };
    vec![
        part("loop-calls-a", CALLS, "calls", 0..4),
        part("loop-calls-b", CALLS, "calls", 4..8),
        part("loop-calls-c", CALLS, "calls", 8..CALL_FORMS),
        part("loop-sites-a", SITES, "sites", 0..5),
        part("loop-sites-b", SITES, "sites", 5..10),
        part("loop-sites-c", SITES, "sites", 10..SITE_FORMS),
        Program {
            name: "loop-floor".into(),
            artifact: compile(CALLS),
            calls: vec![("floor", vec![], false)],
        },
    ]
}
