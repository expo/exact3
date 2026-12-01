//! What the interpreter computes on drawn programs, pinned (LLP 1189 E1,
//! E5): how a function's words are made, dispatched and charged shows in
//! none of it.
//!
//! A program is a module drawn from the statement table below, a kernel of
//! the timed set, one assembled by hand (wide operands, synchronous and
//! posted host calls), or one of `window_cases`: calls of every form at
//! depths to the frame limit and one past it, and every kind of value
//! through the words that read and write a register. Each runs its initializer and its calls whole, with a
//! snapshot after every call; the next call then runs on the live realm, on
//! one restored from the snapshot's bytes and on a fork, and the three must
//! agree. Each call then runs at every fuel budget from zero to one past its
//! cost and at every heap limit that changes what a reservation answers,
//! from a realm that reached the call live, restored or forked by turns (an
//! initializer, at a sample of both; the ordinary pass, at a sample of
//! every call's); a call that follows an initializer, restored or forked
//! by turns and live at the sample an initializer is read at, since a live
//! realm makes every earlier call again for each limit. A
//! reading is the answer or refusal, the budget spent, the lifetime counter,
//! the charge, retirement, the frames (function and instruction) and every
//! register at a limit, the host's record and the image's digest.
//!
//! The readings are pinned as one digest that the build with debug
//! assertions and the build without must both compute. A change to decode,
//! dispatch, fuel, the value word or a call's window that moves any reading
//! at any cut computes another; the seeded defects of each are tests here.
//! A realm that collects at every allocation must answer every call as one
//! that does not.
use super::*;
use exact_js_syntax::{Mode, Options};
use exact_js_vm_api::{
    bytecode::{BytecodeArtifact, Constant, Function, Op},
    CallOutcome, Host, HostArg, HostValue, JsRealm, Limits, RequestId, SessionInputs, Shape, Value,
};
use std::collections::BTreeSet;
use std::fmt::Write as _;

#[path = "loop_cases.rs"]
mod loop_cases;
#[path = "window_cases.rs"]
mod window_cases;

/// A host that answers a synchronous operation from its number and its
/// arguments, refuses operation 9, and records what is posted.
#[derive(Default)]
struct Echo(Vec<String>);
impl Host for Echo {
    fn post(&mut self, request: RequestId, op: u32, args: Vec<HostArg>) {
        self.0.push(format!("{request:?} {op} {args:?}"))
    }
    fn call_sync(&mut self, op: u32, args: Vec<HostArg>) -> Result<HostValue, String> {
        if op == 9 {
            return Err("Error: refused".into());
        }
        Ok(HostValue::Number(f64::from(op) + args.len() as f64))
    }
}

/// What a drawn module may declare before its `run`, in order: a name and
/// its declaration, kept where a drawn statement or a kept declaration
/// names it.
const PRELUDE: &[(&str, &str)] = &[
    ("gState", "let gState = 3;"),
    ("late", "let late = 0;"),
    ("shared", "const shared = { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6 };"),
    ("dictProto", "const dictProto = { p0: 1, p1: 7, p2: 13 }; delete dictProto.p0;"),
    ("sibBase", "const sibBase = { root: 5 };"),
    ("sy", "const sy = Symbol('sy');"),
    ("keys", "const keys = ['a', 'b', 'c', 'zz'];"),
    ("fnA", "function makeClosure(seed) { let c = seed; const k = seed + 2; return (d) => { if (d) c += d; return c + k; }; } const fnA = makeClosure(4);"),
    ("gen", "function* gen(n) { let a = 1; for (let i = 0; i < n; i++) { a += i; const got = yield a; if (got) a += got; } return a; }"),
    ("outer", "function* outer(n) { const r = yield* gen(n); yield r + 1; return r; }"),
    ("guarded", "function* guarded() { try { yield 1; yield 2; } catch (e) { yield e + 40; } finally { gState = (gState + 5) & 1023; } return 9; }"),
    ("Rec", "class Rec { constructor(x) { this.a = x; this.b = x + 1; this.c = x + 2; this.d = x + 3; this.e = x + 4; this.f = x + 5; } sum() { return this.a + this.f; } get g() { return this.b; } set g(v) { this.b = v & 255; } static make(x) { return new Rec(x); } }"),
    ("Sub", "class Sub extends Rec { #p = 2; q = 7; static count = 0; constructor(x) { super(x); Sub.count++; } sum() { return super.sum() + this.#p + this.q; } has(o) { return #p in o; } bump() { this.#p += 1; return this.#p; } }"),
    ("inst", "const inst = new Rec(3);"),
    ("dictChild", "const dictChild = Object.create(dictProto); dictChild.own = 2;"),
    ("thrower", "function thrower(d, v) { if (d === 0) throw new RangeError('deep' + v); return thrower(d - 1, v) + 1; }"),
    ("fin", "function fin(v) { try { if (v & 1) throw v; return v; } catch (e) { return e + 100; } finally { gState = (gState + 1) & 1023; } }"),
    ("rest", "function rest(a, ...more) { return a + more.length + (more.length ? more[more.length - 1] : 0); }"),
    ("args", "function args() { return arguments.length + (arguments.length ? arguments[0] : 0); }"),
    ("dflt", "function dflt(a, b = a + 1, { c = 3, d } = {}) { return a + b + c + (d === undefined ? 0 : d); }"),
    ("later", "async function later(v) { const w = await v; gState = (gState + w) & 1023; return w + 1; }"),
    ("tag", "function tag(parts, ...vals) { return parts.length * 10 + vals.length + (vals.length ? vals[0] : 0); }"),
    ("Old", "function Old(v) { if (!new.target) return new Old(v); this.v = v; }"),
    ("iterable", "const iterable = { n: 3, [Symbol.iterator]() { let i = 0; const n = this.n; return { next: () => (i < n ? { value: i++, done: false } : { value: undefined, done: true }), return() { gState = (gState + 2) & 1023; return { done: true }; } }; } };"),
    ("boxed", "const boxed = { valueOf() { return 6; }, toString() { return 'bx'; } };"),
];

/// The statements a drawn `run(round)` is made of. Each reads and writes
/// `acc`, a number, and may write `text`, a string.
const STATEMENTS: &[&str] = &[
    "for (let i = 0; i < 3; i++) { const v = ((acc * 3 + i) | 0) >> 1; if (v < shared.c) { shared.b = (shared.b + 1) & 1023; acc += shared.b; } else { acc -= 1; } }",
    "for (let i = 1; i < 4; i++) { acc += (i * 3 - i / 2) % 7 + (i << 2) - (i >> 1) + (i ^ 5) + (i | 3) + (acc >>> 28) + (~i & 7) + i ** 2; }",
    "inst.a = (inst.a + round) & 255; inst.f = (inst.f + 3) & 255; acc += inst.a + inst.e + inst.f + inst.sum(); inst.g = acc; acc += inst.g;",
    "{ const p = Object.create(sibBase); p.sib = 9; const ch = Object.create(p); ch.x = 1; acc += ch.sib + ch.root + (ch.absent === undefined ? 1 : 0); }",
    "acc += dictChild.p1 + dictChild.p2 + dictChild.own + ('p1' in dictChild ? 1 : 0) + ('own' in dictProto ? 2 : 0);",
    "gState = (gState + fnA(round & 1)) & 4095; acc += gState;",
    "{ const g = gen(3); let r; while (!(r = g.next(round)).done) acc += r.value; acc += r.value; }",
    "{ const g = outer(2); let r = g.next(); while (!r.done) { acc += r.value; r = g.next(1); } acc += r.value; }",
    "{ const g = guarded(); acc += g.next().value; acc += g.throw(round).value; const e = g.return(4); acc += e.value + (e.done ? 1 : 0); }",
    "{ const g = guarded(); g.next(); const e = g.return(8); acc += e.value; for (const v of guarded()) { acc += v; if (v === 2) break; } }",
    "try { if (round === 1) throw new TypeError('t'); acc += 7; } catch (e) { acc += e.message.length; text += e.name; }",
    "try { acc += thrower(3, round); } catch (e) { acc += e.message.length + (e instanceof RangeError ? 5 : 0); text += String(e.stack).length; }",
    "acc += fin(round) + fin(round + 1);",
    "{ const vals = [0, -0, NaN, Infinity, null, undefined, true, false, 's', {}, []]; let tc = 0; for (let j = 0; j < vals.length; j++) { if (vals[j]) tc += 1; if (vals[j] == null) tc += 2; if (vals[j] === vals[j]) tc += 4; if (!vals[j]) tc += 8; } acc += tc; }",
    "{ const s = 'ab' + round + `c${acc & 3}d`; text += s; acc += s.length + s.charCodeAt(1) + s.indexOf('c') + (s.slice(1, 3) === 'b' + round ? 1 : 0) + (s < 'abc' ? 2 : 0) + ('abcdefgh' === 'abcdefg' + 'h' ? 4 : 0); }",
    "{ const a = [3, 1, 2]; a.push(round); const b = [...a, 9]; const [x, y = 2, ...z] = b; acc += x + y + z.length + a.pop() + b.length + (b.includes(9) ? 1 : 0) + a.indexOf(2); a[5] = 1; acc += a.length + (a[4] === undefined ? 1 : 0); }",
    "{ const o = { ...shared, z: 1, [keys[round % 3]]: 9 }; const { a, b: bb, ...others } = o; acc += a + bb + Object.keys(others).length; delete o.z; o[sy] = 4; acc += o[sy] + ('z' in o ? 1 : 0); for (const k in o) acc += k.length; }",
    "for (let i = 0; i < 4; i++) { const k = keys[i]; const v = shared[k]; if (v !== undefined) { shared[k] = (v + 1) & 255; acc += shared[k]; } else if (k in shared) acc += 50; }",
    "acc += [3, 1, 2].sort((x, y) => x - y)[0] + [1, 2, 3].map((x) => x * 2).filter((x) => x > 2).reduce((s, x) => s + x, 0); [1, 2].forEach((x) => { acc += x; }); acc += [4, 5, 6].find((x) => x > 4) + Array.from({ length: 3 }, (_, i) => i).length;",
    "{ const t = JSON.stringify({ a: [1, 'x', null], b: { c: true } }, (k, v) => (typeof v === 'number' ? v + round : v)); text += t; acc += JSON.parse(t, (k, v) => (k === 'c' ? 1 : v)).b.c + 'abcb'.replace('b', (m) => m + m).length; }",
    "{ const m = new Map(); m.set('k', 1); m.set(inst, 2); m.set(round, 3); const s = new Set([1, 2, 2, round]); for (const [k, v] of m) acc += v + (k === inst ? 1 : 0); for (const v of s) acc += v; acc += m.get('k') + (m.has(round) ? 1 : 0) + s.size + m.size; m.delete('k'); }",
    "{ const s = new Sub(round); acc += s.sum() + s.bump() + (s.has(s) ? 1 : 0) + (s.has(inst) ? 2 : 0) + Sub.count + (s instanceof Rec ? 4 : 0) + (inst instanceof Sub ? 8 : 0) + Rec.make(2).a; }",
    "acc += (typeof acc === 'number' ? 1 : 0) + (typeof text === 'string' ? 2 : 0) + (typeof inst === 'object' ? 4 : 0) + (typeof fnA === 'function' ? 8 : 0) + (typeof undefined === 'undefined' ? 16 : 0) + (typeof sy === 'symbol' ? 32 : 0) + (typeof null).length;",
    "{ let u; const n = null; acc += (n?.x ?? 3) + (inst?.a ?? 0) + (u || 2) + (acc && 1); u ??= 5; u ||= 6; u &&= u + 1; acc += u + (round ? 1 : 2) + (void 0 === undefined ? 1 : 0) + (-acc % 3) + +'4' + (acc, 2); }",
    "{ let i = round; i++; ++i; i--; acc += i++ + --i; shared.e++; ++shared.e; acc += shared.e--; const arr = [1, 2]; arr[0]++; --arr[1]; acc += arr[0] + arr[1]; shared.e &= 255; }",
    "switch (round) { case 0: acc += 1; case 1: acc += 2; break; case 2: acc += 4; break; default: acc += 8; } switch (text.length & 1 ? 'x' : 'y') { case 'x': acc += 16; break; case 'y': acc += 32; break; }",
    "outerLoop: for (let i = 0; i < 4; i++) { for (let j = 0; j < 4; j++) { if (j === 2) continue outerLoop; if (i === 3) break outerLoop; acc += i + j; } } { let k = 0; do { k += 2; } while (k < 5); while (true) { if (++k > 8) break; } acc += k; }",
    "acc += rest(1) + rest(1, 2, 3) + args() + args(4, 5) + dflt(1) + dflt(1, 2, { d: 4 }) + rest(...[1, 2]) + rest.call(null, 7, 8) + rest.apply(null, [1, 2, 3]) + rest.bind(null, 1)(2) + Math.max(...[1, 5, 2]);",
    "later(round + 1).then((v) => { gState = (gState + v) & 1023; }); Promise.resolve(2).then((v) => { late = late + v; }); acc += late & 15;",
    "try { [1, 2, 3].forEach((x) => { if (x === 2) throw x; acc += x; }); } catch (e) { acc += e; } try { acc += null.x; } catch (e) { acc += 2; } try { undefined(); } catch (e) { text += e.name; }",
    "acc += tag`a${round}b${2}c` + tag`x` + Old(3).v + new Old(4).v;",
    "{ let n = 0; for (const v of iterable) { n += v; if (v === 1 && round === 1) break; } acc += n + [...iterable].length + Math.min(...iterable); const [first] = iterable; acc += first; }",
    "{ const fs = []; for (let i = 0; i < 3; i++) { fs.push(() => i + round); } let k = 1; const inc = () => { k += 1; return () => k; }; acc += fs[0]() + fs[2]() + inc()() + ((f) => f())(() => 5) + (() => acc & 1)(); }",
    "acc += (boxed + 1) + (boxed * 2) + (boxed == 6 ? 1 : 0) + ('1' == 1 ? 2 : 0) + (null == undefined ? 4 : 0) + (`${boxed}`.length) + (boxed > 5 ? 8 : 0) + ('b' > 'a' ? 16 : 0) + (2 < '10' ? 32 : 0);",
    "text += String(1.5) + (255).toString(16) + [1, [2, 3]].join('-'); acc += parseInt('12px', 10) + Math.floor(7.9) + Math.abs(-3) + Number('0x10') + (1 / 3 > 0.33 ? 1 : 0) + 'a,b'.split(',').length + 'Ab'.toUpperCase().length;",
    "{ const fz = Object.freeze({ v: 1 }); const d = {}; Object.defineProperty(d, 'h', { get() { return round + 1; }, enumerable: false, configurable: true }); Object.defineProperty(d, 'w', { value: 3, writable: false }); acc += fz.v + d.h + d.w + Object.getOwnPropertyNames(d).length + Reflect.ownKeys(shared).length + (Array.isArray([]) ? 1 : 0) + Object.assign({}, shared).f + Reflect.apply(rest, null, [1, 2]) + Reflect.construct(Rec, [1]).a; try { fz.v = 2; } catch (e) { acc += 3; } }",
    "{ let r = 0; f: for (let i = 0; i < 3; i++) { try { if (i === 1) continue f; if (i === 2) break f; r += 1; } finally { r += 10; } } acc += r + (() => { try { return 1; } finally { gState = (gState + 3) & 1023; } })(); }",
    "{ const w = new WeakMap(); w.set(inst, round); acc += w.get(inst) + (w.has(shared) ? 1 : 0); const o = { m() { return this.k; }, k: 4, ['c' + round]: 1, get z() { return 2; }, set z(v) { this.k = v; } }; o.z = 6; acc += o.m() + o.z + o[keys[0]] === undefined ? 1 : 2; acc += o['m'](); }",
    "{ const a = []; for (let i = 0; i < 9; i++) a.push({ v: i }); let s = 0; for (let i = 0; i < a.length; i++) s += a[i].v; const big = new Array(3); big[1] = 1.5; big.length = 2; acc += s + big.length + a.slice(2, 4).length + a.concat([1]).length + a.reverse()[0].v; }",
    "acc += wide(round, 2, 3) + lots(1, 2);",
    "{ const nb = !acc; const h = [1, , 3]; const o = { k: 1, ...shared, zz: 2 }; delete o[keys[round % 3]]; const fact = function f(n) { return n <= 1 ? 1 : n * f(n - 1); }; acc += (nb ? 1 : 0) + h.length + (1 in h ? 1 : 0) + Object.keys(o).length + fact(3); const le = acc <= round; const ge = acc >= round; text += le; text += ge; text += !round; }",
];

/// (name, module prelude, the body of `main`): the timed kernels, run at
/// `N` iterations.
const KERNELS: &[(&str, &str, &str)] = &[
    ("loop", "", "let s=0;for(let i=0;i<N;i++){s+=i&1}return s"),
    ("add", "", "let s=0;for(let i=0;i<N;i++){s+=i}return s"),
    ("arith", "", "let s=0;for(let i=1;i<N;i++){s+=(i*3-i/2)%7+(i<<2)-(i>>1)+(i^5)+(i|3)}return s"),
    ("call0", "const f=opaque(function(){return 1});", "let s=0;for(let i=0;i<N;i++){s+=f()}return s"),
    ("call1", "const f=opaque(function(a){return a});", "let s=0;for(let i=0;i<N;i++){s+=f(i&1)}return s"),
    ("call3", "const f=opaque(function(a,b,c){return c});", "let s=0;for(let i=0;i<N;i++){s+=f(0,0,i&1)}return s"),
    ("call8", "const f=opaque(function(a,b,c,d,e,g,h,j){return j});", "let s=0;for(let i=0;i<N;i++){s+=f(0,0,0,0,0,0,0,i&1)}return s"),
    ("fewer", "const f=opaque(function(a,b,c){return c===undefined?1:2});", "let s=0;for(let i=0;i<N;i++){s+=f(i)}return s"),
    ("method", "class C{m(){return 1}} const o=opaque(new C());", "let s=0;for(let i=0;i<N;i++){s+=o.m()}return s"),
    ("new", "class C{constructor(v){this.v=v}} const K=opaque(C);", "let s=0;for(let i=0;i<N;i++){s+=new K(i&1).v}return s"),
    ("typeof", "const o=opaque({});", "let s=0;const q=o;for(let i=0;i<N;i++){if(typeof q==='object')s+=1}return s"),
    ("read", "const o=opaque({a:1});", "let s=0;const q=o;for(let i=0;i<N;i++){s+=q.a}return s"),
    ("read3", "const os=opaque([{a:1,b:0},{a:1,b:0},{a:1,b:0}]);", "let s=0;for(let i=0;i<N;i++){s+=os[i%3].a}return s"),
    ("write", "const os=opaque([{a:0,b:0},{a:0,b:0},{a:0,b:0}]);", "let s=0;for(let i=0;i<N;i++){const o=os[i%3];o.a=i&1;s+=o.a}return s"),
    ("element", "const ring=opaque([0,0,0,0,0,0,0,0]);", "let s=0;for(let i=0;i<N;i++){ring[i&7]=i&1;s+=ring[i&7]}return s"),
    ("closure", "function mk(k){return function(){return k}} const f=opaque(mk(1));", "let s=0;for(let i=0;i<N;i++){s+=f()}return s"),
    ("object", "let last=null;", "let s=0;for(let i=0;i<N;i++){const o={a:i&1,b:1,c:2,d:3};if(o!==last)s+=o.a+o.d-3;last=o}return s"),
    ("array", "let last=null;", "let s=0;for(let i=0;i<N;i++){const a=[i&1,2,3,4];if(a!==last)s+=a[0]+a.length-4;last=a}return s"),
    ("cell", "", "let s=0;for(let i=0;i<N;i++){let k=i&1;const g=function(){return k};s+=g()}return s"),
    ("grow", "", "const a=[];for(let i=0;i<N;i++){a.push({v:i})}let s=0;for(let i=0;i<N;i++){s+=a[i].v}return s"),
    ("loose", "const o=opaque({a:1});let q=null;", "let s=0;for(let i=0;i<N;i++){if(o==null)s+=1;if(q==null)s+=2;if(o!=null)s+=4;if(i==3)s+=8;s+=(-i)>>>28;s+=-(i&3)}return s"),
    ("poly", "const os=opaque([{a:1},{a:1,b:2},{b:2,a:1},{c:3,a:1,d:4},{c:1}]);", "let s=0;for(let i=0;i<N;i++){const o=os[i%5];const v=o.a;if(v!==undefined){o.a=v+0;s+=o.a}else{s+=o.c}if(o.d===undefined)s+=1}return s"),
    ("gen", "function* g(n){let s=0;for(let i=0;i<n;i++){const x=yield i;s+=x}return s}", "const it=g(N);let t=0;let r=it.next();while(!r.done){t+=r.value;r=it.next(2)}return t+r.value"),
    ("text", "", "let s='';for(let i=0;i<N;i++){s=s+'ab'}return s.length+(s==='abab'?1:0)"),
    ("catch", "function t(i){if(i&1)throw i;return 1}", "let s=0;for(let i=0;i<N;i++){try{s+=t(i)}catch(e){s+=e}}return s"),
    ("raise", "const none=opaque(null);", "let s=0;for(let i=0;i<N;i++){try{s+=1;s+=none.x;s+=100}catch(e){s+=2}}return s"),
];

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
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// A function of `params` parameters that reads its last ones, so its
/// operands pass what one byte, and with 4,200 what a packed word, holds.
fn many_parameters(name: &str, params: usize) -> String {
    let list: Vec<String> = (0..params).map(|i| format!("p{i}")).collect();
    let (last, mid) = (params - 1, params - 40);
    format!(
        "function {name}({}) {{ let s = p0 + p1; if (p{last} === undefined) s += 1; p{mid} = s + 2; \
         for (let i = 0; i < 2; i++) {{ p{last} = p{mid} + i; s += p{last}; }} return s; }}\n",
        list.join(", ")
    )
}

/// One export of a program: its name, its number arguments and whether it
/// answers a string.
type Call = (&'static str, Vec<f64>, bool);

struct Program {
    name: String,
    artifact: BytecodeArtifact,
    calls: Vec<Call>,
}

fn compile(source: &str) -> BytecodeArtifact {
    let module = exact_js_syntax::parse(source, Mode::Module, &Options::default())
        .unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    exact_js_compile::compile_artifact(&module).unwrap_or_else(|e| panic!("{e:?}\n{source}"))
}

/// Whether `text` holds `name` as a whole identifier.
fn names(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(name)
        .any(|(at, _)| !text[..at].ends_with(word) && !text[at + name.len()..].starts_with(word))
}

/// A drawn module: the declarations its statements name, and a `run` of
/// `picks` statements from `first` on in the table's order, each sometimes
/// in a loop.
fn drawn(rng: &mut Rng, id: usize, first: usize, picks: usize) -> Program {
    let mut body = String::new();
    for k in 0..picks {
        let statement = STATEMENTS[(first + k) % STATEMENTS.len()];
        if rng.below(4) == 0 {
            let _ = writeln!(body, "  for (let q = 0; q < 2; q++) {{ {statement} }}");
        } else {
            let _ = writeln!(body, "  {statement}");
        }
    }
    body.push_str("  return text + ':' + String(acc) + ':' + String(gState);\n}\n");
    // A declaration is kept if the body or a later kept declaration names it.
    let mut kept = vec![false; PRELUDE.len()];
    for (i, (name, _)) in PRELUDE.iter().enumerate().rev() {
        let later = (i + 1..PRELUDE.len()).any(|j| kept[j] && names(PRELUDE[j].1, name));
        kept[i] = later || names(&body, name);
    }
    let mut source = String::new();
    for ((_, declaration), _) in PRELUDE.iter().zip(&kept).filter(|(_, kept)| **kept) {
        let _ = writeln!(source, "{declaration}");
    }
    if names(&body, "lots") {
        source.push_str(&many_parameters("wide", 300));
        source.push_str(&many_parameters("lots", 4200));
    }
    source.push_str("export function run(round) {\n  let acc = round; let text = '';\n");
    source.push_str(&body);
    Program {
        name: format!("drawn-{id}"),
        artifact: compile(&source),
        calls: (0..3)
            .map(|round| ("run", vec![f64::from(round)], true))
            .collect(),
    }
}

fn kernel(k: &(&str, &str, &str), n: usize) -> Program {
    let source = format!(
        "const opaqueCells=[];\nfunction opaque(x){{opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}}\n{}\nfunction main(){{{}}}\nexport {{ main }};\n",
        k.1,
        k.2.replace('N', &n.to_string())
    );
    Program {
        name: format!("kernel-{}", k.0),
        artifact: compile(&source),
        calls: vec![("main", vec![], false), ("main", vec![], false)],
    }
}

/// Assembled by hand: a loop over a synchronous host call, a refused one
/// that a handler catches, and a posted one, with wide forms of the
/// instructions around them.
fn hosted() -> Program {
    use Op::*;
    let assemble = |targets: [u32; 4]| {
        let [head, done, handler, after] = targets;
        let mut main = Function::new("main", 300);
        let mut at = vec![];
        let mut emit = |main: &mut Function, op: Op, args: &[u32], wide: bool| {
            at.push(if wide {
                main.emit_wide(op, args)
            } else {
                main.emit(op, args)
            })
        };
        emit(&mut main, LoadInt, &[2, 0], false); // 0: sum
        emit(&mut main, LoadInt, &[3, 0], false); // 1: i
        emit(&mut main, LoadInt, &[4, 3], true); // 2: bound, head
        emit(&mut main, Lt, &[5, 3, 4], false); // 3
        emit(&mut main, JumpIfFalse, &[5, done], false); // 4
        emit(&mut main, Move, &[290, 3], false); // 5
        emit(&mut main, Move, &[291, 0], false); // 6
        emit(&mut main, CallBuiltin, &[6, 40, 290, 2], false); // 7
        emit(&mut main, Add, &[2, 2, 6], false); // 8
        emit(&mut main, LoadInt, &[7, 1], false); // 9
        emit(&mut main, Add, &[3, 3, 7], true); // 10
        emit(&mut main, CheckFuel, &[], false); // 11
        emit(&mut main, Jump, &[head], true); // 12
        emit(&mut main, CallBuiltin, &[6, 9, 290, 1], false); // 13: done, refused
        emit(&mut main, Return, &[6], false); // 14
        emit(&mut main, LoadInt, &[7, 100], false); // 15: handler
        emit(&mut main, Add, &[2, 2, 7], false); // 16
        emit(&mut main, HostCall, &[8, 41, 290, 2], false); // 17
        emit(&mut main, Jump, &[after], false); // 18
        emit(&mut main, Return, &[2], false); // 19: after
        main.handlers.push(exact_js_vm_api::bytecode::HandlerRange {
            start: at[13],
            end: at[14],
            handler_pc: handler,
            catch_reg: 9,
        });
        (main, at)
    };
    let (_, at) = assemble([0; 4]);
    let (main, _) = assemble([at[2], at[13], at[15], at[19]]);
    let mut artifact = BytecodeArtifact::new(vec![main]);
    artifact.constants.push(Constant::Number(0.5));
    Program {
        name: "hosted".into(),
        artifact,
        calls: vec![("main", vec![4.], false), ("main", vec![1.5], false)],
    }
}

/// The 36 opcodes no program here holds: those the compiler emits nowhere,
/// those it emits to link modules (a namespace, a dynamic import, a
/// top-level await) and those of units this crate's tests do not link.
const UNDRAWN: &[Op] = {
    use Op::*;
    &[
        PushTry,
        PopTry,
        ArrayLen,
        NewPromise,
        ResolvePromise,
        RejectPromise,
        PromiseThen,
        QueueMicrotask,
        NewArrayBuffer,
        NewUint8Array,
        TypedArrayGet,
        TypedArraySet,
        BufferByteLen,
        DataViewGetF64,
        NewWeakMap,
        WeakMapSet,
        WeakMapGet,
        NewWeakSet,
        WeakSetAdd,
        NewWeakRef,
        WeakRefDeref,
        NewFinalizationRegistry,
        FinalizationRegister,
        StrCharCodeAt,
        StrSlice,
        StrLen,
        Constructor,
        ConstructorResult,
        Getter,
        TypedGlobal,
        CallConstructor,
        RegExpGlobal,
        RegExpLiteral,
        BigIntLiteral,
        NewModuleNamespace,
        CheckImportOptions,
    ]
};

/// The first `PICKS * n` statements of the table in turn, `PICKS` to a
/// program, so that the table is drawn whole once `n` programs hold it; then
/// programs drawn at random; then every kernel and the assembled program.
fn programs(drawn_count: usize, iterations: usize) -> Vec<Program> {
    let mut rng = Rng(0x1189_0011);
    let mut all: Vec<Program> = (0..drawn_count)
        .map(|id| {
            let ordered = id * PICKS < STATEMENTS.len() + PICKS;
            let first = if ordered {
                id * PICKS
            } else {
                rng.below(STATEMENTS.len())
            };
            let picks = if ordered { PICKS } else { 2 + rng.below(4) };
            drawn(&mut rng, id, first, picks)
        })
        .collect();
    all.extend(KERNELS.iter().map(|k| kernel(k, iterations)));
    all.push(hosted());
    let depths: &[usize] = if iterations > ITERATIONS {
        &[0, 1, 2, 5]
    } else {
        &[0, 2]
    };
    all.extend(window_cases::programs(depths, 3 * iterations / 2));
    let turns: &[usize] = if iterations > ITERATIONS {
        &[1, 3, 6]
    } else {
        &[3]
    };
    all.extend(loop_cases::programs(turns));
    all
}

/// The programs the ordinary pass reads at every limit, as the hourly pass
/// reads every program: one of each kind, and every loop that holds a call
/// or a property site.
fn read_at_every_limit(name: &str) -> bool {
    const ONE_OF_EACH: [&str; 7] = [
        "drawn-9",
        "kernel-poly",
        "kernel-catch",
        "hosted",
        "window-forms",
        "window-edges",
        "value-kinds",
    ];
    name.starts_with("loop-") || ONE_OF_EACH.contains(&name)
}

const PICKS: usize = 4;

/// What a call leaves.
#[derive(Debug, PartialEq)]
struct Reading {
    answer: String,
    spent: u64,
    counter: u64,
    charge: usize,
    retired: bool,
    /// At a limit: each frame's function and instruction, the registers
    /// in use and their digest.
    cut: Option<(Vec<(u32, u32)>, usize, u64)>,
    posted: Vec<String>,
    image: Option<[u8; 32]>,
}

#[derive(Clone, Copy, Debug)]
enum Limit {
    Fuel(u64),
    Heap(usize),
}

/// How a realm reaches the call a limit is set on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reach {
    Live,
    Restored,
    Forked,
}

fn image(r: &Realm) -> Option<[u8; 32]> {
    // A retired realm has no image, nor has one a seeded defect left in
    // the middle of a turn.
    let snapshot = r.snapshot().ok()?;
    Some(Realm::encode_snapshot(&snapshot).digest)
}

fn call(r: &mut Realm, call: &Call, limit: Option<Limit>, imaged: bool) -> Reading {
    let limits = r.state.limits;
    match limit {
        Some(Limit::Fuel(fuel)) => r.state.limits.call_fuel = fuel,
        Some(Limit::Heap(bytes)) => r.state.limits.heap_bytes = bytes,
        None => {}
    }
    r.cut = None;
    r.collections.set((0, false));
    r.asked.clear();
    let (name, numbers, text) = call;
    let args: Vec<Value> = numbers.iter().map(|&n| Value::Number(n)).collect();
    let shapes = vec![Shape::Number; args.len()];
    let answer = match (*name, text) {
        ("__init__", _) => Shape::Unit,
        (_, true) => Shape::String,
        (_, false) => Shape::Number,
    };
    let mut host = Echo::default();
    let outcome = r.start_call(name, &args, &shapes, &answer, &mut host);
    let spent = r.state.limits.call_fuel - r.remaining;
    r.state.limits = limits;
    let answer = match outcome {
        CallOutcome::Settled(Ok(v)) => format!("{v:?}"),
        other => format!("{other:?}"),
    };
    Reading {
        answer,
        spent,
        counter: r.state.fuel,
        charge: r.charged(),
        retired: r.is_retired(),
        cut: r.cut.take().map(|(frames, registers)| {
            (
                frames,
                registers.len(),
                fnv(registers.iter().flat_map(|v| v.to_le_bytes())),
            )
        }),
        posted: host.0,
        image: if imaged { image(r) } else { None },
    }
}

/// The budgets of every realm here: a call that a seeded defect sends
/// round a loop ends within two million units.
fn limits() -> Limits {
    Limits {
        call_fuel: 2_000_000,
        ..Limits::default()
    }
}

/// The budgets of a realm with `seed`: a seeded window sends recursions
/// astray, and its calls are bounded near what the sound ones cost so that
/// its readings are soon made.
fn limits_of(seed: u8) -> Limits {
    Limits {
        call_fuel: if seed > WINDOW_SEEDS {
            40_000
        } else {
            limits().call_fuel
        },
        ..limits()
    }
}

fn fresh(code: &VerifiedBytecode, seed: u8) -> Realm {
    let mut r = Realm::new(limits_of(seed), SessionInputs::default());
    seeded(&mut r, seed);
    r.load(code.clone()).unwrap();
    r
}

/// Sets a seeded defect on `r`: of the words (`Realm::word_seed`) from 1,
/// of the windows and the value word (`Realm::window_seed`) from 11.
fn seeded(r: &mut Realm, seed: u8) {
    match seed.checked_sub(WINDOW_SEEDS) {
        Some(window) => r.window_seed = window,
        None => r.word_seed = seed,
    }
}

/// One less than the first seed of the windows.
const WINDOW_SEEDS: u8 = 10;

/// A program's calls: its initializer first, where it has one.
fn sequence(program: &Program, code: &VerifiedBytecode) -> Vec<Call> {
    let mut calls = vec![];
    if code.0.exports.contains_key("__init__") {
        calls.push(("__init__", vec![], false));
    }
    calls.extend(program.calls.iter().cloned());
    calls
}

/// What a realm is made from again and again: the calls themselves, an
/// image's bytes, or a snapshot to fork.
enum Base {
    Live,
    Image(EncodedSnapshot),
    Fork(Snapshot),
}

/// The realm that has made `calls[..upto]`, and what makes another like it
/// as `reach` says.
fn reached(
    code: &VerifiedBytecode,
    calls: &[Call],
    upto: usize,
    reach: Reach,
    seed: u8,
) -> (Realm, Base) {
    let mut r = fresh(code, seed);
    for c in &calls[..upto] {
        call(&mut r, c, None, false);
    }
    if reach == Reach::Live || r.is_retired() {
        return (r, Base::Live);
    }
    let Ok(snapshot) = r.snapshot() else {
        return (r, Base::Live);
    };
    let base = match reach {
        Reach::Restored => Base::Image(Realm::encode_snapshot(&snapshot)),
        _ => Base::Fork(snapshot),
    };
    (again(code, calls, upto, &base, seed), base)
}

fn again(code: &VerifiedBytecode, calls: &[Call], upto: usize, base: &Base, seed: u8) -> Realm {
    let mut r = match base {
        Base::Live => return reached(code, calls, upto, Reach::Live, seed).0,
        Base::Image(encoded) => Realm::from_checkpoint(encoded, limits_of(seed)).unwrap(),
        Base::Fork(snapshot) => Realm::fork(snapshot).unwrap(),
    };
    seeded(&mut r, seed);
    r
}

const REACHES: [Reach; 3] = [Reach::Live, Reach::Restored, Reach::Forked];

/// Every reading of one program, as text.
fn transcript(program: &Program, index: usize, seed: u8, every: bool) -> String {
    let every = every || read_at_every_limit(&program.name);
    let code = Realm::verify_bytecode(&program.artifact.encode()).unwrap();
    let calls = sequence(program, &code);
    let mut text = format!("{}\n", program.name);
    // Each call whole: on the live realm, on one restored from the image
    // before it, and on a fork.
    let mut costs = vec![];
    for i in 0..calls.len() {
        for reach in REACHES {
            let (mut r, _) = reached(&code, &calls, i, reach, seed);
            if r.is_retired() {
                continue;
            }
            let reading = call(&mut r, &calls[i], None, true);
            let _ = writeln!(text, " whole {i} {reach:?} {reading:?}");
            if reach == Reach::Live {
                costs.push(reading.spent);
            }
        }
    }
    for (i, &cost) in costs.iter().enumerate() {
        // A call a seeded defect sent round a loop has no limits to run.
        if cost > 100_000 {
            continue;
        }
        // An initializer's limits run on a realm that has made nothing. A
        // later call's run on one restored or forked by turns and, since a
        // live one makes every earlier call again for each limit, on a
        // live one at the limits an initializer is read at. A program with
        // no initializer takes the three in turn, and a loop that holds a
        // call or a property site all three at every call.
        let looped = program.name.starts_with("loop-");
        let reaches: &[Reach] = match calls[0].0 {
            "__init__" if i == 0 => &REACHES[..1],
            "__init__" if looped => &REACHES,
            "__init__" => std::slice::from_ref(&REACHES[1 + (index + i) % 2]),
            _ => std::slice::from_ref(&REACHES[(index + i) % 3]),
        };
        for &reach in reaches {
            limits_of_call(&mut text, &code, &calls, i, cost, reach, seed, every, false);
        }
        if calls[0].0 == "__init__" && i > 0 && !looped {
            limits_of_call(
                &mut text,
                &code,
                &calls,
                i,
                cost,
                Reach::Live,
                seed,
                every,
                true,
            );
        }
    }
    text
}

/// Call `i` of `calls`, whose whole cost is `cost`, at each fuel budget and
/// each heap limit, from a realm that reached it as `reach` says; `sparse`
/// reads a call at the limits an initializer is read at.
#[allow(clippy::too_many_arguments)]
fn limits_of_call(
    text: &mut String,
    code: &VerifiedBytecode,
    calls: &[Call],
    i: usize,
    cost: u64,
    reach: Reach,
    seed: u8,
    every: bool,
    sparse: bool,
) {
    let (_, base) = reached(code, calls, i, reach, seed);
    let limited = |limit: Limit| {
        let mut r = again(code, calls, i, &base, seed);
        let reading = call(&mut r, &calls[i], Some(limit), true);
        (reading, std::mem::take(&mut r.asked), r.collections.get())
    };
    // Every budget of a call and every 53rd of an initializer, whose
    // calls install the realm's families at a cost of thousands of
    // units, and of a call read sparsely; the ordinary pass runs every
    // 13th of those.
    let initializer = sparse || calls[i].0 == "__init__";
    let stride = if initializer { 53 } else { 1 } * if every { 1 } else { 13 };
    for fuel in (0..=cost + 1).step_by(stride) {
        let (cut, _, _) = limited(Limit::Fuel(fuel));
        let _ = writeln!(text, " {reach:?} {i} fuel {fuel} {cut:?}");
    }
    // The heap limits from zero upward, each step to the next charge a
    // reservation asked for and, while the call collects with a filled
    // mark stack, to the next limit that moves the mark reserve.
    let mut bytes = 0;
    loop {
        let (cut, asked, collections) = limited(Limit::Heap(bytes));
        let _ = writeln!(text, " {reach:?} {i} heap {bytes} {cut:?}");
        let marked = (collections.0 > 0
            && collections.1
            && gc::mark_reserve(bytes) < gc::mark_reserve(usize::MAX))
        .then(|| (bytes / 256 + 1) * 256);
        // Every heap limit of a call, and of an initializer one in each
        // 4 KiB; the ordinary pass runs one in each 1 KiB and 64 KiB.
        let skip = match (initializer, every) {
            (false, true) => 0,
            (false, false) => 1 << 10,
            (true, true) => 4 << 10,
            (true, false) => 64 << 10,
        };
        match asked.into_iter().chain(marked).filter(|&w| w > bytes).min() {
            Some(next) => bytes = next + skip,
            None => break,
        }
    }
}

/// FNV-1a.
fn fnv(bytes: impl Iterator<Item = u8>) -> u64 {
    bytes.fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn digest(texts: &[String]) -> u64 {
    fnv(texts.iter().flat_map(|text| text.bytes()))
}

/// Every program's transcript, each on a thread of its own turn: at every
/// limit, or at the ordinary pass's sample of them.
fn transcripts(programs: &[Program], seed: u8, every: bool) -> Vec<String> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(24));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let texts = std::sync::Mutex::new(vec![String::new(); programs.len()]);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(program) = programs.get(n) else {
                    break;
                };
                let text = transcript(program, n, seed, every);
                texts.lock().unwrap()[n] = text;
            });
        }
    });
    let texts = texts.into_inner().unwrap();
    // With `EXACT_JS_WORDS_TRANSCRIPTS` naming a directory, each program's
    // transcript is left there for two builds' to be compared line by line.
    if let Some(dir) = std::env::var_os("EXACT_JS_WORDS_TRANSCRIPTS") {
        for (program, text) in programs.iter().zip(&texts) {
            let path = std::path::Path::new(&dir).join(&program.name);
            std::fs::write(path, text).unwrap();
        }
    }
    texts
}

/// The opcodes a program's functions hold.
fn opcodes(artifact: &BytecodeArtifact, seen: &mut BTreeSet<u8>) {
    use exact_js_vm_api::bytecode::WIDE;
    for function in &artifact.functions {
        let (code, mut at) = (&function.code, 0);
        while at < code.len() {
            let wide = code[at] == WIDE;
            at += usize::from(wide);
            let op = Op::decode(code[at]).unwrap();
            seen.insert(op as u8);
            at += 1 + op.operands().len() * if wide { 4 } else { 1 };
        }
    }
}

const DRAWN: usize = 12;
const ITERATIONS: usize = 4;

/// The readings every build computes.
const READINGS: u64 = 0x62d6_adc7_b13a_972d;

fn stressed() -> bool {
    std::env::var_os("EXACT_JS_GC_STRESS").is_some()
}

#[test]
fn every_build_computes_the_pinned_readings() {
    if stressed() {
        return;
    }
    let programs = programs(DRAWN, ITERATIONS);
    let computed = digest(&transcripts(&programs, 0, false));
    assert_eq!(computed, READINGS, "computed {computed:#018x}");
}

/// The readings hold where a block is charged, where a jump lands and what
/// a word that leaves its block gives back: under each seeded defect of
/// the paid blocks (`Realm::word_seed`, 1 to 3) these kernels compute
/// others at some fuel budget, every budget being read.
#[test]
fn seeded_defects_of_the_paid_blocks_compute_other_readings() {
    if stressed() {
        return;
    }
    let mut programs = programs(0, ITERATIONS);
    programs.retain(|p| MARKED.contains(&p.name.as_str()));
    assert_eq!(programs.len(), MARKED.len());
    let sound = transcripts(&programs, 0, true);
    for seed in 1..=3 {
        let seeded = transcripts(&programs, seed, true);
        let moved: Vec<&str> = programs
            .iter()
            .zip(sound.iter().zip(&seeded))
            .filter(|(_, (a, b))| a != b)
            .map(|(p, _)| p.name.as_str())
            .collect();
        eprintln!("seed {seed}: {moved:?} compute other readings");
        assert!(!moved.is_empty(), "seed {seed}");
    }
}

/// The readings hold what a call gives back and what it and a return take,
/// a read's and a store's surcharge, and the charge a call asks after a
/// constructor's record has left: under each seeded defect of the arms that
/// hold the realm (`Realm::word_seed` from 4) the loops that hold calls and
/// property sites compute others, every limit being read.
#[test]
fn seeded_defects_of_the_realm_arms_compute_other_readings() {
    if stressed() {
        return;
    }
    let programs = loop_cases::programs(&[3]);
    let sound = transcripts(&programs, 0, true);
    let mut unmoved = vec![];
    for seed in 4..=8 {
        let seeded = transcripts(&programs, seed, true);
        let moved: Vec<&str> = programs
            .iter()
            .zip(sound.iter().zip(&seeded))
            .filter(|(_, (a, b))| a != b)
            .map(|(p, _)| p.name.as_str())
            .collect();
        eprintln!("realm seed {seed}: {moved:?} compute other readings");
        if moved.is_empty() {
            unmoved.push(seed);
        }
    }
    assert!(
        unmoved.is_empty(),
        "realm seeds {unmoved:?} move no reading"
    );
}

/// Kernels with a loop each of whose words the paid blocks run, the last
/// with a word that leaves its block each turn.
const MARKED: [&str; 4] = ["kernel-loop", "kernel-add", "kernel-arith", "kernel-text"];

/// A loop of a million turns runs in the stack it began with and spends
/// what a unit an instruction spends: where the build runs words through
/// the table of handlers, a handler that kept its frame for the next would
/// need more than this thread has, since the loop's turns are one run.
#[test]
fn a_long_run_keeps_no_frame_for_a_word() {
    let long = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(|| {
            let program = kernel(&KERNELS[0], 1_000_000);
            let code = Realm::verify_bytecode(&program.artifact.encode()).unwrap();
            let mut r = fresh(&code, 0);
            call(&mut r, &program.calls[0], Some(Limit::Fuel(1 << 40)), false)
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(long.answer, "Number(500000.0)");
    assert_eq!(long.spent, LONG_RUN);
}

/// The fuel of that call, pinned like `READINGS`.
const LONG_RUN: u64 = 5_003_204;

/// Every word a run of paid blocks has an arm for runs in a stack of two
/// mebibytes: the judge's programs as it runs them, which between them
/// hold each such opcode (asserted here), and every kernel at 2,000
/// turns. The bound on a descent's frames is a slice's
/// (`dispatch::words::SLICE`) and no compiler's: an hourly unit runs this
/// and the million turns above in a build that keeps the table of handlers
/// and optimizes nothing, where a call in tail position keeps its frame.
/// There the fuel spent is the pinned sum too; a slice without bound
/// overflows the million turns' stack, and a surcharge that went on with
/// all the run's fuel overflows this one.
#[test]
fn a_long_run_through_every_handler_keeps_a_bounded_stack() {
    let mut all = programs(DRAWN, ITERATIONS);
    all.extend(KERNELS.iter().map(|k| kernel(k, 2_000)));
    let mut seen = BTreeSet::new();
    for program in &all {
        opcodes(&program.artifact, &mut seen);
    }
    let unheld: Vec<Op> = Op::ALL
        .iter()
        .copied()
        .filter(|op| dispatch::has_arm(*op as u8) && !seen.contains(&(*op as u8)))
        .collect();
    assert_eq!(unheld, [], "arms no program here reaches");
    let spent = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let mut spent = 0;
            for program in &all {
                let code = Realm::verify_bytecode(&program.artifact.encode()).unwrap();
                let mut r = fresh(&code, 0);
                for c in &program.calls {
                    spent += call(&mut r, c, Some(Limit::Fuel(1 << 40)), false).spent;
                }
            }
            spent
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(spent, EVERY_HANDLER, "spent {spent}");
}

/// The fuel of those calls, pinned like `READINGS`.
const EVERY_HANDLER: u64 = 21_922_595;

/// The drawn programs hold every opcode but the ones `UNDRAWN` names.
#[test]
fn the_drawn_programs_hold_every_opcode() {
    let mut seen = BTreeSet::new();
    for program in programs(DRAWN, ITERATIONS) {
        opcodes(&program.artifact, &mut seen);
    }
    let missing: Vec<Op> = Op::ALL
        .iter()
        .copied()
        .filter(|op| !seen.contains(&(*op as u8)))
        .collect();
    assert_eq!(
        missing,
        UNDRAWN,
        "{} of {} drawn",
        seen.len(),
        Op::ALL.len()
    );
}

#[test]
#[ignore = "the hourly pass"]
fn many_drawn_programs_compute_the_pinned_readings() {
    let programs = programs(MANY, MANY_ITERATIONS);
    let computed = digest(&transcripts(&programs, 0, true));
    assert_eq!(computed, MANY_READINGS, "computed {computed:#018x}");
}

const MANY: usize = 96;
const MANY_ITERATIONS: usize = 9;
const MANY_READINGS: u64 = 0x6cd1_b2a1_84bf_e28c;

/// The readings hold what a window holds and how a value's tag is read:
/// under each seeded defect of the windows and the value word
/// (`Realm::window_seed`) the programs of calls and of values compute
/// others, at the ordinary pass's sample of limits.
#[test]
fn seeded_defects_of_the_windows_compute_other_readings() {
    if stressed() {
        return;
    }
    let mut programs = window_cases::programs(&[2], 2);
    programs.retain(|p| p.name != "window-edges");
    let readings = |seed: u8| transcripts(&programs, seed, false);
    let sound = readings(0);
    let mut unmoved = vec![];
    for seed in 1..=5 {
        let seeded = readings(WINDOW_SEEDS + seed);
        let moved: Vec<&str> = programs
            .iter()
            .zip(sound.iter().zip(&seeded))
            .filter(|(_, (a, b))| a != b)
            .map(|(p, _)| p.name.as_str())
            .collect();
        eprintln!("window seed {seed}: {moved:?} compute other readings");
        if moved.is_empty() {
            unmoved.push(seed);
        }
    }
    assert!(
        unmoved.is_empty(),
        "window seeds {unmoved:?} move no reading"
    );
}

/// What a realm that collects before every reservation, or before every
/// seventh, answers, throws and posts, call by call, is what one that
/// collects when its threshold says answers: the ordinary pass's programs,
/// the kernels among them.
#[test]
fn collecting_at_every_allocation_answers_the_same() {
    let programs = programs(DRAWN, ITERATIONS);
    // A call that nests to the frame limit collects once a frame with every
    // frame below it a root, so the calls that cost more than the bound of
    // the every-limit pass are left out of both realms' sequences.
    let outcomes = |program: &Program, collecting: Option<u64>, costly: &[bool]| {
        let code = Realm::verify_bytecode(&program.artifact.encode()).unwrap();
        let mut r = fresh(&code, 0);
        match collecting {
            Some(1) => r.collect_at_every_allocation(),
            Some(period) => r.collect_at_allocations(period),
            None => {}
        }
        let calls = sequence(program, &code);
        let kept = calls
            .iter()
            .enumerate()
            .filter(|(i, _)| !costly.get(*i).copied().unwrap_or(false));
        kept.map(|(_, c)| {
            let reading = call(&mut r, c, None, false);
            (
                reading.answer,
                reading.retired,
                reading.posted,
                reading.spent,
            )
        })
        .collect::<Vec<_>>()
    };
    std::thread::scope(|scope| {
        for program in &programs {
            scope.spawn(move || {
                let costly: Vec<bool> = outcomes(program, None, &[])
                    .iter()
                    .map(|reading| reading.3 > 100_000)
                    .collect();
                let answers = |collecting: Option<u64>| -> Vec<(String, bool, Vec<String>)> {
                    let readings = outcomes(program, collecting, &costly);
                    readings.into_iter().map(|r| (r.0, r.1, r.2)).collect()
                };
                let plain = answers(None);
                assert_eq!(plain, answers(Some(1)), "{}", program.name);
                assert_eq!(plain, answers(Some(7)), "{} at every seventh", program.name);
            });
        }
    });
}
