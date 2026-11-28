//! The two composite kernels, shaped like the library workloads.

use crate::asm::{Asm, Kind, Op};
use crate::kernels::{kernel, main_loop, set, B};
use crate::realm::*;
use crate::value::Value;

/// K-schema: 10,000 records of three nested levels of four fields; each
/// field checked by a closure reached through a table of validators, and a
/// result object built at each level.
pub const SCHEMA_JS: &str = "let sink;
const opaqueCells=[];
function opaque(x){opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}
opaque(()=>sink);
const checks=opaque([
  function(v){return v>=0?v:-1},
  function(v){return v<1000000?v+1:-1},
  function(v){return v!==7?v*2:-1},
  function(v){return v-1},
]);
function leaf(r){const a=checks[0](r.a),b=checks[1](r.b),c=checks[2](r.c),d=checks[3](r.d);if(a<0||b<0||c<0)return null;return {a:a,b:b,c:c,d:d}}
function mid(r){const x=leaf(r.x),y=leaf(r.y),z=leaf(r.z),n=checks[0](r.n);if(x===null||y===null||z===null||n<0)return null;return {x:x,y:y,z:z,n:n}}
function top(r){const p=mid(r.p),q=mid(r.q),u=mid(r.u),n=checks[1](r.n);if(p===null||q===null||u===null||n<0)return null;return {p:p,q:q,u:u,n:n}}
const input=[];
for(let k=0;k<10000;k++){const l=()=>({a:k,b:1,c:2,d:3});const m=()=>({x:l(),y:l(),z:l(),n:k});input.push({p:m(),q:m(),u:m(),n:k})}
function main(){let s=0;for(let i=0;i<10000;i++){const r=top(input[i]);if(r===null)return -1;s+=r.p.x.a+r.n}return s===100000000?CODE:-1}
";

// Module slots.
const CHECKS: u8 = 1;
const INPUT: u8 = 2;
const LEAF: u8 = 3;
const MID: u8 = 4;
const TOP: u8 = 5;

/// `checks[j](r.<key>)` into `d`: r3 holds `checks`, the call window is r10.
fn check_call(a: &mut Asm, site: u16, j: u8, d: u8) {
    check_call_at(a, 1, 10, site, j, d);
}

/// The same with the record in register `o` and the window at `win`.
fn check_call_at(a: &mut Asm, o: u8, win: u8, site: u16, j: u8, d: u8) {
    a.op(Op::GetIdxI { d: win + 2, o: 3, i: j })
        .op(Op::Mov { d: win, s: 3 })
        .op(Op::GetProp { d: win + 1, o, site })
        .op(Op::CallM { d, f: win + 2, s: win, argc: 1 });
}

/// `leaf(r.<key>)` inlined into `d`: r4 the leaf record, a..d in r10..r13,
/// r5 zero, the window at r14.
fn inline_leaf(a: &mut Asm, p: &mut crate::asm::Program, rec: u8, key: &'static str, d: u8, lit: u16) {
    let (null, done) = (a.label(), a.label());
    let site = p.site(key);
    a.op(Op::GetProp { d: 4, o: rec, site });
    for (j, k) in ["a", "b", "c", "d"].into_iter().enumerate() {
        let site = p.site(k);
        check_call_at(a, 4, 14, site, j as u8, 10 + j as u8);
    }
    a.op(Op::LoadI { d: 5, i: 0 });
    for r in 10..13 {
        a.jump(Op::JLt { a: r, b: 5, t: 0 }, null);
    }
    a.op(Op::NewObj { d, lit, first: 10 });
    a.jump(Op::Jmp { t: 0 }, done);
    a.bind(null);
    a.op(Op::LoadNull { d });
    a.bind(done);
}

pub fn k_schema(fuse: bool) -> (Vm, Value) {
    let mut b = B::new(fuse);
    // function(v){return v>=0?v:-1}
    let c0 = b.func("c0", 1, 3, Kind::Normal, |a, _| {
        let neg = a.label();
        a.op(Op::LoadI { d: 2, i: 0 });
        a.jump(Op::JLt { a: 1, b: 2, t: 0 }, neg);
        a.op(Op::Ret { s: 1 });
        a.bind(neg);
        a.op(Op::LoadI { d: 1, i: -1 }).op(Op::Ret { s: 1 });
    });
    // function(v){return v<1000000?v+1:-1}
    let c1 = b.func("c1", 1, 3, Kind::Normal, |a, _| {
        let neg = a.label();
        a.k(2, 1e6);
        a.jump(Op::JNLt { a: 1, b: 2, t: 0 }, neg);
        a.op(Op::Inc { d: 1, s: 1 }).op(Op::Ret { s: 1 });
        a.bind(neg);
        a.op(Op::LoadI { d: 1, i: -1 }).op(Op::Ret { s: 1 });
    });
    // function(v){return v!==7?v*2:-1}
    let c2 = b.func("c2", 1, 3, Kind::Normal, |a, _| {
        let neg = a.label();
        a.op(Op::LoadI { d: 2, i: 7 });
        a.jump(Op::JStrictEq { a: 1, b: 2, t: 0 }, neg);
        a.op(Op::LoadI { d: 2, i: 2 }).op(Op::Mul { d: 1, a: 1, b: 2 }).op(Op::Ret { s: 1 });
        a.bind(neg);
        a.op(Op::LoadI { d: 1, i: -1 }).op(Op::Ret { s: 1 });
    });
    // function(v){return v-1}
    let c3 = b.func("c3", 1, 3, Kind::Normal, |a, _| {
        a.op(Op::AddI { d: 1, a: 1, i: -1 }).op(Op::Ret { s: 1 });
    });
    // leaf(r): r1 r, r2 module, r3 checks, a..d in r6..r9, window r10.
    let leaf = b.func("leaf", 1, 13, Kind::Normal, |a, p| {
        let lit = p.lit(&["a", "b", "c", "d"]);
        let null = a.label();
        a.op(Op::GetEnv { d: 2 }).op(Op::LoadEnv { d: 3, e: 2, i: CHECKS });
        for (j, key) in ["a", "b", "c", "d"].into_iter().enumerate() {
            let site = p.site(key);
            check_call(a, site, j as u8, 6 + j as u8);
        }
        a.op(Op::LoadI { d: 5, i: 0 });
        for r in 6..9 {
            a.jump(Op::JLt { a: r, b: 5, t: 0 }, null);
        }
        a.op(Op::NewObj { d: 10, lit, first: 6 }).op(Op::Ret { s: 10 });
        a.bind(null);
        a.op(Op::LoadNull { d: 10 }).op(Op::Ret { s: 10 });
    });
    // mid(r) and top(r): three calls of the level below, one check.
    let level = |b: &mut B, name: &'static str, below: u8, keys: [&'static str; 4], check: u8| {
        b.func(name, 1, 13, Kind::Normal, |a, p| {
            let lit = p.lit(&keys);
            let null = a.label();
            a.op(Op::GetEnv { d: 2 }).op(Op::LoadEnv { d: 4, e: 2, i: below });
            for (j, key) in keys[..3].iter().enumerate() {
                let site = p.site(key);
                a.op(Op::GetProp { d: 11, o: 1, site }).op(Op::Call { d: 6 + j as u8, f: 4, s: 10, argc: 1 });
            }
            a.op(Op::LoadEnv { d: 3, e: 2, i: CHECKS });
            let site = p.site("n");
            check_call(a, site, check, 9);
            a.op(Op::LoadNull { d: 5 });
            for r in 6..9 {
                a.jump(Op::JStrictEq { a: r, b: 5, t: 0 }, null);
            }
            a.op(Op::LoadI { d: 5, i: 0 });
            a.jump(Op::JLt { a: 9, b: 5, t: 0 }, null);
            a.op(Op::NewObj { d: 10, lit, first: 6 }).op(Op::Ret { s: 10 });
            a.bind(null);
            a.op(Op::LoadNull { d: 10 }).op(Op::Ret { s: 10 });
        })
    };
    // SPIKE_INLINE=1: leaf inlined into mid and top into main, as a compiler
    // that inlines module functions called once a site would emit.
    let inline = std::env::var("SPIKE_INLINE").is_ok_and(|v| v == "1");
    let mid = if inline {
        b.func("mid", 1, 20, Kind::Normal, |a, p| {
            let lit = p.lit(&["a", "b", "c", "d"]);
            let mlit = p.lit(&["x", "y", "z", "n"]);
            let null = a.label();
            a.op(Op::GetEnv { d: 2 }).op(Op::LoadEnv { d: 3, e: 2, i: CHECKS });
            for (j, key) in ["x", "y", "z"].into_iter().enumerate() {
                inline_leaf(a, p, 1, key, 6 + j as u8, lit);
            }
            let site = p.site("n");
            check_call_at(a, 1, 14, site, 0, 9);
            a.op(Op::LoadNull { d: 5 });
            for r in 6..9 {
                a.jump(Op::JStrictEq { a: r, b: 5, t: 0 }, null);
            }
            a.op(Op::LoadI { d: 5, i: 0 });
            a.jump(Op::JLt { a: 9, b: 5, t: 0 }, null);
            a.op(Op::NewObj { d: 14, lit: mlit, first: 6 }).op(Op::Ret { s: 14 });
            a.bind(null);
            a.op(Op::LoadNull { d: 14 }).op(Op::Ret { s: 14 });
        })
    } else {
        level(&mut b, "mid", LEAF, ["x", "y", "z", "n"], 0)
    };
    let top = level(&mut b, "top", MID, ["p", "q", "u", "n"], 1);
    // main: r3 i, r4 n, r5 input, r6 top, r7 null, window r10.
    let k = kernel("k-schema").unwrap();
    let mut a = Asm::new(fuse);
    let p = &mut b.p;
    let (sp, sx, sa, sn) = (p.site("p"), p.site("x"), p.site("a"), p.site("n"));
    let st = [p.site("p"), p.site("q"), p.site("u"), p.site("n")];
    let a_lit_top = p.lit(&["p", "q", "u", "n"]);
    main_loop(
        &mut a,
        3,
        4,
        k.iters,
        k.answer,
        k.code(),
        |a| {
            a.op(Op::LoadNull { d: 7 });
        },
        |a, bad| {
            if inline {
                // top(input[i]) inlined: r5 the record, p,q,u,n in r10..r13,
                // the window at r14; the result in r8.
                let tlit = a_lit_top;
                a.op(Op::LoadEnv { d: 5, e: 1, i: INPUT }).op(Op::GetIdx { d: 5, o: 5, i: 3 }).op(Op::LoadEnv { d: 6, e: 1, i: MID });
                for (j, site) in st[..3].iter().enumerate() {
                    a.op(Op::GetProp { d: 15, o: 5, site: *site }).op(Op::Call { d: 10 + j as u8, f: 6, s: 14, argc: 1 });
                }
                a.op(Op::LoadEnv { d: 6, e: 1, i: CHECKS })
                    .op(Op::GetIdxI { d: 16, o: 6, i: 1 })
                    .op(Op::Mov { d: 14, s: 6 })
                    .op(Op::GetProp { d: 15, o: 5, site: st[3] })
                    .op(Op::CallM { d: 13, f: 16, s: 14, argc: 1 });
                for r in 10..13 {
                    a.jump(Op::JStrictEq { a: r, b: 7, t: 0 }, bad);
                }
                a.op(Op::LoadI { d: 6, i: 0 });
                a.jump(Op::JLt { a: 13, b: 6, t: 0 }, bad);
                a.op(Op::NewObj { d: 8, lit: tlit, first: 10 });
            } else {
                a.op(Op::LoadEnv { d: 6, e: 1, i: TOP })
                    .op(Op::LoadEnv { d: 5, e: 1, i: INPUT })
                    .op(Op::GetIdx { d: 11, o: 5, i: 3 })
                    .op(Op::Call { d: 8, f: 6, s: 10, argc: 1 });
                a.jump(Op::JStrictEq { a: 8, b: 7, t: 0 }, bad);
            }
            a.op(Op::GetProp { d: 9, o: 8, site: sp })
                .op(Op::GetProp { d: 9, o: 9, site: sx })
                .op(Op::GetProp { d: 9, o: 9, site: sa })
                .op(Op::GetProp { d: 10, o: 8, site: sn })
                .op(Op::Add { d: 9, a: 9, b: 10 })
                .op(Op::Add { d: 2, a: 2, b: 9 });
        },
    );
    b.funcs.push(a.finish("main", 0, 20, Kind::Normal));
    let main = (b.funcs.len() - 1) as u16;
    let (mut vm, env, m) = b.realm(6, main, &[]);
    let checks: Vec<Value> = [c0, c1, c2, c3].iter().map(|f| vm.closure(*f as usize, env)).collect();
    let checks = vm.array(&checks);
    set(&mut vm, env, CHECKS, checks);
    for (slot, f) in [(LEAF, leaf), (MID, mid), (TOP, top)] {
        let c = vm.closure(f as usize, env);
        set(&mut vm, env, slot, c);
    }
    let mut input = Vec::with_capacity(10_000);
    for k in 0..10_000 {
        let n = Value::num(k as f64);
        let mut mids = [Value::UNDEFINED; 3];
        for mm in mids.iter_mut() {
            let mut ls = [Value::UNDEFINED; 3];
            for l in ls.iter_mut() {
                *l = vm.setup_object(None, &[("a", n), ("b", Value::num(1.)), ("c", Value::num(2.)), ("d", Value::num(3.))]);
            }
            *mm = vm.setup_object(None, &[("x", ls[0]), ("y", ls[1]), ("z", ls[2]), ("n", n)]);
        }
        input.push(vm.setup_object(None, &[("p", mids[0]), ("q", mids[1]), ("u", mids[2]), ("n", n)]));
    }
    let input = vm.array(&input);
    set(&mut vm, env, INPUT, input);
    (vm, m)
}

/// K-effect: a generator stepped 10,000 times; each step allocates an
/// iterator result and three closures and calls through six.
pub const EFFECT_JS: &str = "let sink;
function* effect(n){let acc=0;for(let i=0;i<n;i++){const inc=(x)=>x+1;const run=(x)=>inc(x);const step=(x)=>run(x);acc=yield step}return acc}
function apply(f,x){return f(x)}
function check(x){return x>=0?x:-1}
function main(){const it=effect(10000);let acc=0;let r=it.next();while(!r.done){acc=check(apply(r.value,acc));r=it.next(acc)}return r.value===10000?CODE:-1}
";

const EFFECT: u8 = 1;
const APPLY: u8 = 2;
const CHECK: u8 = 3;

pub fn k_effect(fuse: bool) -> (Vm, Value) {
    let mut b = B::new(fuse);
    // (x)=>x+1
    let inc = b.func("inc", 1, 2, Kind::Normal, |a, _| {
        a.op(Op::Inc { d: 1, s: 1 }).op(Op::Ret { s: 1 });
    });
    // (x)=>inc(x) and (x)=>run(x): the callee from the loop's environment.
    let fwd = |b: &mut B, name: &'static str, slot: u8| {
        b.func(name, 1, 6, Kind::Normal, |a, _| {
            a.op(Op::GetEnv { d: 2 })
                .op(Op::LoadEnv { d: 3, e: 2, i: slot })
                .op(Op::Mov { d: 5, s: 1 })
                .op(Op::Call { d: 1, f: 3, s: 4, argc: 1 })
                .op(Op::Ret { s: 1 });
        })
    };
    let run = fwd(&mut b, "run", 0);
    let step = fwd(&mut b, "step", 1);
    // effect(n): r1 n, r2 acc, r3 i, r4 module, r5 loop environment.
    let effect = b.func("effect", 1, 9, Kind::Generator, |a, _| {
        let (top, done) = (a.label(), a.label());
        a.op(Op::GetEnv { d: 4 }).op(Op::LoadI { d: 2, i: 0 }).op(Op::LoadI { d: 3, i: 0 });
        a.jump(Op::JNLt { a: 3, b: 1, t: 0 }, done);
        a.bind(top);
        a.op(Op::NewEnv { d: 5, p: 4, n: 2 })
            .op(Op::Closure { d: 6, f: inc, e: 5 })
            .op(Op::StoreEnv { e: 5, i: 0, s: 6 })
            .op(Op::Closure { d: 7, f: run, e: 5 })
            .op(Op::StoreEnv { e: 5, i: 1, s: 7 })
            .op(Op::Closure { d: 8, f: step, e: 5 })
            .op(Op::Yield { d: 2, s: 8 });
        a.inc_jlt(3, 1, top);
        a.bind(done);
        a.op(Op::Ret { s: 2 });
    });
    // apply(f,x){return f(x)}
    let apply = b.func("apply", 2, 5, Kind::Normal, |a, _| {
        a.op(Op::Mov { d: 4, s: 2 }).op(Op::Call { d: 3, f: 1, s: 3, argc: 1 }).op(Op::Ret { s: 3 });
    });
    // check(x){return x>=0?x:-1}
    let check = b.func("check", 1, 3, Kind::Normal, |a, _| {
        let neg = a.label();
        a.op(Op::LoadI { d: 2, i: 0 });
        a.jump(Op::JLt { a: 1, b: 2, t: 0 }, neg);
        a.op(Op::Ret { s: 1 });
        a.bind(neg);
        a.op(Op::LoadI { d: 1, i: -1 }).op(Op::Ret { s: 1 });
    });
    // main: r2 acc, r3 it, r4 r, r5 temp, r6 apply, r7 check, window r8.
    let k = crate::kernels::kernel("k-effect").unwrap();
    let code = k.code();
    let main = b.func("main", 0, 16, Kind::Normal, |a, p| {
        let (sn1, sdone, svalue, sn2, svalue2) = (p.site("next"), p.site("done"), p.site("value"), p.site("next"), p.site("value"));
        let (top, end, bad) = (a.label(), a.label(), a.label());
        a.op(Op::GetEnv { d: 1 }).op(Op::LoadEnv { d: 6, e: 1, i: EFFECT });
        a.k(9, 10_000.);
        a.op(Op::Call { d: 3, f: 6, s: 8, argc: 1 })
            .op(Op::LoadI { d: 2, i: 0 })
            .op(Op::GetProp { d: 5, o: 3, site: sn1 })
            .op(Op::Mov { d: 8, s: 3 })
            .op(Op::CallM { d: 4, f: 5, s: 8, argc: 0 });
        a.bind(top);
        a.op(Op::GetProp { d: 5, o: 4, site: sdone });
        a.jump(Op::JTrue { c: 5, t: 0 }, end);
        a.op(Op::LoadEnv { d: 7, e: 1, i: CHECK })
            .op(Op::LoadEnv { d: 6, e: 1, i: APPLY })
            .op(Op::GetProp { d: 10, o: 4, site: svalue })
            .op(Op::Mov { d: 11, s: 2 })
            .op(Op::Call { d: 9, f: 6, s: 9, argc: 2 })
            .op(Op::Call { d: 2, f: 7, s: 8, argc: 1 })
            .op(Op::GetProp { d: 5, o: 3, site: sn2 })
            .op(Op::Mov { d: 8, s: 3 })
            .op(Op::Mov { d: 9, s: 2 })
            .op(Op::CallM { d: 4, f: 5, s: 8, argc: 1 });
        a.jump(Op::Jmp { t: 0 }, top);
        a.bind(end);
        a.op(Op::GetProp { d: 5, o: 4, site: svalue2 });
        a.k(6, 10_000.);
        a.jump(Op::JStrictNe { a: 5, b: 6, t: 0 }, bad);
        a.k(5, code);
        a.op(Op::Ret { s: 5 });
        a.bind(bad);
        a.op(Op::LoadI { d: 5, i: -1 }).op(Op::Ret { s: 5 });
    });
    let (mut vm, env, m) = b.realm(4, main, &[]);
    for (slot, f) in [(EFFECT, effect), (APPLY, apply), (CHECK, check)] {
        let c = vm.closure(f as usize, env);
        set(&mut vm, env, slot, c);
    }
    (vm, m)
}
