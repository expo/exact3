//! The kernels: for each, the JavaScript body the baselines run and the
//! bytecode a good compiler would emit for it, assembled by hand.
//!
//! Per-kind bodies are `micro.rs`'s template: module bindings `sink` and the
//! kernel's own, and `main` looping a million times. `main` answers a code
//! (`8192 * (19 + id)`) when its sum is the checked answer and -1 otherwise,
//! so every engine's runner checks the same number.

use crate::asm::{Asm, Func, Kind, Label, Op, Program};
use crate::realm::*;
use crate::value::Value;
use std::rc::Rc;

pub struct Kernel {
    pub name: &'static str,
    /// The harness job id: `j1-<id>`.
    pub id: u32,
    pub iters: u32,
    pub answer: f64,
    /// Per-kind: module prelude and loop step in `micro.rs`'s template.
    pub prelude: &'static str,
    pub step: &'static str,
    /// Composite kernels: the whole body (with `CODE` for the code).
    pub body: &'static str,
    pub build: fn(bool) -> (Vm, Value),
}

impl Kernel {
    pub fn code(&self) -> f64 {
        8192. * (19. + self.id as f64)
    }
    /// The body every engine runs.
    pub fn js(&self) -> String {
        let code = self.code() as u64;
        if !self.body.is_empty() {
            return self.body.replace("CODE", &code.to_string());
        }
        format!(
            "let sink;
const opaqueCells=[];
function opaque(x){{opaqueCells.push(x);return opaqueCells[opaqueCells.length-1]}}
opaque(()=>sink);
{}
function main(){{let s=0;for(let i=0;i<{};i++){{{}}}return s==={}?{}:-1}}
",
            self.prelude, self.iters, self.step, self.answer, code
        )
    }
}

const N: u32 = 1_000_000;
const SINK: u8 = 0;

/// `main`'s frame: r0 this, r1 module environment, r2 s, `i` and `n` where
/// the kernel puts them; `pre` runs once, `body` each iteration.
#[allow(clippy::too_many_arguments)]
pub(crate) fn main_loop(a: &mut Asm, i: u8, n: u8, iters: u32, answer: f64, code: f64, pre: impl FnOnce(&mut Asm), body: impl FnOnce(&mut Asm, Label)) {
    let (done, top, bad) = (a.label(), a.label(), a.label());
    a.op(Op::GetEnv { d: 1 }).op(Op::LoadI { d: 2, i: 0 }).op(Op::LoadI { d: i, i: 0 });
    a.k(n, iters as f64);
    pre(a);
    a.jump(Op::JNLt { a: i, b: n, t: 0 }, done);
    a.bind(top);
    body(a, bad);
    a.inc_jlt(i, n, top);
    a.bind(done);
    a.k(15, answer);
    a.jump(Op::JStrictNe { a: 2, b: 15, t: 0 }, bad);
    a.k(15, code);
    a.op(Op::Ret { s: 15 });
    a.bind(bad);
    a.op(Op::LoadI { d: 15, i: -1 }).op(Op::Ret { s: 15 });
}

/// A kernel's program under construction.
pub struct B {
    pub p: Program,
    pub funcs: Vec<Func>,
    fuse: bool,
}
impl B {
    pub fn new(fuse: bool) -> B {
        B { p: Program::base(), funcs: vec![], fuse }
    }
    pub fn func(&mut self, name: &'static str, np: u8, nr: u8, kind: Kind, f: impl FnOnce(&mut Asm, &mut Program)) -> u16 {
        let mut a = Asm::new(self.fuse);
        f(&mut a, &mut self.p);
        self.funcs.push(a.finish(name, np, nr, kind));
        (self.funcs.len() - 1) as u16
    }
    /// The realm, its module environment of `slots` and `main`'s closure.
    pub fn realm(mut self, slots: usize, main: u16, atoms: &[&'static str]) -> (Vm, Value, Value) {
        for a in atoms {
            self.p.atom(a);
        }
        self.p.funcs = self.funcs;
        let mut vm = Vm::new(Rc::new(self.p), 64 << 20);
        let env = vm.env(Value::UNDEFINED, &vec![Value::UNDEFINED; slots]);
        vm.roots[R_MODULE] = env;
        let m = vm.closure(main as usize, env);
        assert_eq!(vm.roots.len(), R_MAIN);
        vm.roots.push(m);
        (vm, env, m)
    }
}

pub fn set(vm: &mut Vm, env: Value, slot: u8, v: Value) {
    let h = env.as_obj().unwrap() as usize;
    vm.h.words[h + ENV_SLOT0 + slot as usize] = v;
}

/// The checked tail of a per-kind kernel.
fn kind_main(b: &mut B, k: &Kernel, i: u8, pre: impl FnOnce(&mut Asm), body: impl FnOnce(&mut Asm, &mut Program)) -> u16 {
    let (iters, answer, code) = (k.iters, k.answer, k.code());
    let mut a = Asm::new(b.fuse);
    let p = &mut b.p;
    main_loop(&mut a, i, 4, iters, answer, code, pre, |a, _| body(a, p));
    b.funcs.push(a.finish("main", 0, 16, Kind::Normal));
    (b.funcs.len() - 1) as u16
}

fn by_name(name: &str) -> &'static Kernel {
    KERNELS.iter().find(|k| k.name == name).unwrap()
}

// ---- Per-kind kernels ----

/// `sink=i;s++`
fn k_loop(fuse: bool) -> (Vm, Value) {
    let mut b = B::new(fuse);
    let m = kind_main(&mut b, by_name("loop"), 3, |_| {}, |a, _| {
        a.op(Op::StoreEnv { e: 1, i: SINK, s: 3 }).op(Op::Inc { d: 2, s: 2 });
    });
    let (vm, _, m) = b.realm(1, m, &[]);
    (vm, m)
}

/// `sink=f(...);s++` with `f` of 0, 1 or 3 parameters.
fn call_closure(fuse: bool, name: &str, argc: u8) -> (Vm, Value) {
    let mut b = B::new(fuse);
    // function(){return 1} / function(a){return a} / function(a,b,c){return c}
    let f = b.func("f", argc, 4, Kind::Normal, |a, _| {
        if argc == 0 {
            a.op(Op::LoadI { d: 1, i: 1 }).op(Op::Ret { s: 1 });
        } else {
            a.op(Op::Ret { s: argc });
        }
    });
    let m = kind_main(&mut b, by_name(name), 3, |_| {}, |a, _| {
        a.op(Op::LoadEnv { d: 5, e: 1, i: 1 });
        for j in 0..argc {
            a.op(Op::LoadI { d: 7 + j, i: if j + 1 == argc { 1 } else { 0 } });
        }
        a.op(Op::Call { d: 5, f: 5, s: 6, argc }).op(Op::StoreEnv { e: 1, i: SINK, s: 5 }).op(Op::Inc { d: 2, s: 2 });
    });
    let (mut vm, env, m) = b.realm(2, m, &[]);
    let fc = vm.closure(f as usize, env);
    set(&mut vm, env, 1, fc);
    (vm, m)
}

/// `sink=o.m();s++` with `m` on the class prototype.
fn k_call_method(fuse: bool) -> (Vm, Value) {
    let mut b = B::new(fuse);
    let meth = b.func("m", 0, 2, Kind::Normal, |a, _| {
        a.op(Op::LoadI { d: 1, i: 1 }).op(Op::Ret { s: 1 });
    });
    let ctor = b.func("C", 0, 2, Kind::Ctor, |a, _| {
        a.op(Op::LoadUndef { d: 1 }).op(Op::Ret { s: 1 });
    });
    let m = kind_main(&mut b, by_name("call-method"), 3, |_| {}, |a, p| {
        let site = p.site("m");
        a.op(Op::LoadEnv { d: 6, e: 1, i: 1 })
            .op(Op::GetProp { d: 5, o: 6, site })
            .op(Op::CallM { d: 5, f: 5, s: 6, argc: 0 })
            .op(Op::StoreEnv { e: 1, i: SINK, s: 5 })
            .op(Op::Inc { d: 2, s: 2 });
    });
    let (mut vm, env, m) = b.realm(2, m, &[]);
    let mc = vm.closure(meth as usize, env);
    let c = vm.class(ctor as usize, env, &[("m", mc)], 0);
    let proto = vm.h.words[c.as_obj().unwrap() as usize + CL_PROTO];
    let o = vm.setup_object(Some(proto), &[]);
    set(&mut vm, env, 1, o);
    (vm, m)
}

/// `sink=f(-1);s++` with `f` Math.abs.
fn k_call_native(fuse: bool) -> (Vm, Value) {
    let mut b = B::new(fuse);
    let m = kind_main(&mut b, by_name("call-native"), 3, |_| {}, |a, _| {
        a.op(Op::LoadEnv { d: 5, e: 1, i: 1 })
            .op(Op::LoadI { d: 7, i: -1 })
            .op(Op::Call { d: 5, f: 5, s: 6, argc: 1 })
            .op(Op::StoreEnv { e: 1, i: SINK, s: 5 })
            .op(Op::Inc { d: 2, s: 2 });
    });
    let (mut vm, env, m) = b.realm(2, m, &[]);
    let f = vm.native(Native::MathAbs);
    set(&mut vm, env, 1, f);
    (vm, m)
}

/// `sink=o.g;s++` with `g` a getter.
fn k_call_getter(fuse: bool) -> (Vm, Value) {
    let mut b = B::new(fuse);
    let g = b.func("g", 0, 2, Kind::Normal, |a, _| {
        a.op(Op::LoadI { d: 1, i: 1 }).op(Op::Ret { s: 1 });
    });
    let m = kind_main(&mut b, by_name("call-getter"), 3, |_| {}, |a, p| {
        let site = p.site("g");
        a.op(Op::LoadEnv { d: 5, e: 1, i: 1 })
            .op(Op::GetProp { d: 5, o: 5, site })
            .op(Op::StoreEnv { e: 1, i: SINK, s: 5 })
            .op(Op::Inc { d: 2, s: 2 });
    });
    let (mut vm, env, m) = b.realm(2, m, &[]);
    let gc = vm.closure(g as usize, env);
    let o = vm.setup_object_with(None, &[("g", gc, ACCESSOR)]);
    set(&mut vm, env, 1, o);
    (vm, m)
}

/// The four objects of the property kernels: one shape, or three.
fn four_objects(vm: &mut Vm, shapes: usize) -> Value {
    let one = |k: &'static str| -> (&'static str, Value) { (k, Value::num(match k { "a" => 1., "b" => 2., "c" => 3., _ => 4. })) };
    let orders: [[&str; 4]; 3] = [["a", "b", "c", "d"], ["c", "a", "b", "d"], ["d", "b", "a", "c"]];
    let mut os = vec![];
    for j in 0..4 {
        let order = if shapes == 1 || j == 3 { orders[0] } else { orders[j] };
        let props: Vec<_> = order.iter().map(|k| one(k)).collect();
        os.push(vm.setup_object(None, &props));
    }
    vm.array(&os)
}

/// `s+=os[i&3].c`
fn prop_read(fuse: bool, name: &str, shapes: usize) -> (Vm, Value) {
    let mut b = B::new(fuse);
    let m = kind_main(&mut b, by_name(name), 3, |_| {}, |a, p| {
        let site = p.site("c");
        a.op(Op::LoadEnv { d: 5, e: 1, i: 1 })
            .op(Op::BitAndI { d: 6, a: 3, i: 3 })
            .op(Op::GetIdx { d: 5, o: 5, i: 6 })
            .op(Op::GetProp { d: 5, o: 5, site })
            .op(Op::Add { d: 2, a: 2, b: 5 });
    });
    let (mut vm, env, m) = b.realm(2, m, &["a", "b", "c", "d"]);
    let os = four_objects(&mut vm, shapes);
    set(&mut vm, env, 1, os);
    (vm, m)
}

/// `os[i&3].c=i;s++`
fn prop_write(fuse: bool, name: &str, shapes: usize) -> (Vm, Value) {
    let mut b = B::new(fuse);
    let m = kind_main(&mut b, by_name(name), 3, |_| {}, |a, p| {
        let site = p.site("c");
        a.op(Op::LoadEnv { d: 5, e: 1, i: 1 })
            .op(Op::BitAndI { d: 6, a: 3, i: 3 })
            .op(Op::GetIdx { d: 5, o: 5, i: 6 })
            .op(Op::SetProp { o: 5, s: 3, site })
            .op(Op::Inc { d: 2, s: 2 });
    });
    let (mut vm, env, m) = b.realm(2, m, &["a", "b", "c", "d"]);
    let os = four_objects(&mut vm, shapes);
    set(&mut vm, env, 1, os);
    (vm, m)
}

/// `sink={a:i,b:1,c:2,d:3};s++`: `i` lives in r6 beside the hoisted
/// constants, so the literal's slots are one register run.
fn k_alloc_object4(fuse: bool) -> (Vm, Value) {
    let mut b = B::new(fuse);
    let lit = b.p.lit(&["a", "b", "c", "d"]);
    let m = kind_main(
        &mut b,
        by_name("alloc-object4"),
        6,
        |a| {
            a.op(Op::LoadI { d: 7, i: 1 }).op(Op::LoadI { d: 8, i: 2 }).op(Op::LoadI { d: 9, i: 3 });
        },
        |a, _| {
            a.op(Op::NewObj { d: 5, lit, first: 6 }).op(Op::StoreEnv { e: 1, i: SINK, s: 5 }).op(Op::Inc { d: 2, s: 2 });
        },
    );
    let (vm, _, m) = b.realm(1, m, &[]);
    (vm, m)
}

/// `const a=[i,1,2,3];a[i&3]=a[(i+1)&3];s+=a[i&3]`
fn k_array4(fuse: bool) -> (Vm, Value) {
    let mut b = B::new(fuse);
    let m = kind_main(
        &mut b,
        by_name("array4"),
        6,
        |a| {
            a.op(Op::LoadI { d: 7, i: 1 }).op(Op::LoadI { d: 8, i: 2 }).op(Op::LoadI { d: 9, i: 3 });
        },
        |a, _| {
            a.op(Op::NewArr { d: 5, first: 6, n: 4 })
                .op(Op::BitAndI { d: 10, a: 6, i: 3 })
                .op(Op::AddI { d: 11, a: 6, i: 1 })
                .op(Op::BitAndI { d: 11, a: 11, i: 3 })
                .op(Op::GetIdx { d: 12, o: 5, i: 11 })
                .op(Op::SetIdx { o: 5, i: 10, s: 12 })
                .op(Op::GetIdx { d: 12, o: 5, i: 10 })
                .op(Op::Add { d: 2, a: 2, b: 12 });
        },
    );
    let (vm, _, m) = b.realm(1, m, &[]);
    (vm, m)
}

/// `sink=()=>i;s++`: a fresh environment for the iteration's `i`.
fn k_alloc_closure(fuse: bool) -> (Vm, Value) {
    let mut b = B::new(fuse);
    let f = b.func("arrow", 0, 2, Kind::Normal, |a, _| {
        a.op(Op::GetEnv { d: 1 }).op(Op::LoadEnv { d: 1, e: 1, i: 0 }).op(Op::Ret { s: 1 });
    });
    let m = kind_main(&mut b, by_name("alloc-closure"), 3, |_| {}, |a, _| {
        a.op(Op::NewEnv { d: 7, p: 1, n: 1 })
            .op(Op::StoreEnv { e: 7, i: 0, s: 3 })
            .op(Op::Closure { d: 5, f, e: 7 })
            .op(Op::StoreEnv { e: 1, i: SINK, s: 5 })
            .op(Op::Inc { d: 2, s: 2 });
    });
    let (vm, _, m) = b.realm(1, m, &[]);
    (vm, m)
}

/// `sink=new K();s++`
fn k_call_new(fuse: bool) -> (Vm, Value) {
    let mut b = B::new(fuse);
    let ctor = b.func("C", 0, 2, Kind::Ctor, |a, _| {
        a.op(Op::LoadUndef { d: 1 }).op(Op::Ret { s: 1 });
    });
    let m = kind_main(&mut b, by_name("call-new"), 3, |_| {}, |a, _| {
        a.op(Op::LoadEnv { d: 5, e: 1, i: 1 })
            .op(Op::New { d: 5, f: 5, s: 6, argc: 0 })
            .op(Op::StoreEnv { e: 1, i: SINK, s: 5 })
            .op(Op::Inc { d: 2, s: 2 });
    });
    let (mut vm, env, m) = b.realm(2, m, &[]);
    let c = vm.class(ctor as usize, env, &[], 0);
    set(&mut vm, env, 1, c);
    (vm, m)
}

/// `sink=it.next().value;s++` with `it` of `function*(){for(;;)yield 1}`.
fn k_generator_next(fuse: bool) -> (Vm, Value) {
    let mut b = B::new(fuse);
    // SPIKE_GEN_REGS pads the generator's frame, pricing each word that
    // suspension copies out and resumption copies in.
    let nregs = std::env::var("SPIKE_GEN_REGS").ok().and_then(|v| v.parse().ok()).unwrap_or(3u8);
    let g = b.func("gen", 0, nregs, Kind::Generator, |a, _| {
        let top = a.label();
        a.op(Op::LoadI { d: 1, i: 1 });
        a.bind(top);
        a.op(Op::Yield { d: 2, s: 1 });
        a.jump(Op::Jmp { t: 0 }, top);
    });
    let m = kind_main(&mut b, by_name("call-generator-next"), 3, |_| {}, |a, p| {
        let next = p.site("next");
        let value = p.site("value");
        a.op(Op::LoadEnv { d: 6, e: 1, i: 1 })
            .op(Op::GetProp { d: 5, o: 6, site: next })
            .op(Op::CallM { d: 5, f: 5, s: 6, argc: 0 })
            .op(Op::GetProp { d: 5, o: 5, site: value })
            .op(Op::StoreEnv { e: 1, i: SINK, s: 5 })
            .op(Op::Inc { d: 2, s: 2 });
    });
    let (mut vm, env, m) = b.realm(2, m, &[]);
    let gc = vm.closure(g as usize, env);
    let it = vm.generator(gc);
    set(&mut vm, env, 1, it);
    (vm, m)
}

/// `let r=it.next();if(r.done){it=xs.values();r=it.next()}sink=r;s++`
fn k_iterator_result(fuse: bool) -> (Vm, Value) {
    let mut b = B::new(fuse);
    let m = kind_main(&mut b, by_name("alloc-iterator-result"), 3, |_| {}, |a, p| {
        let (next1, done, values, next2) = (p.site("next"), p.site("done"), p.site("values"), p.site("next"));
        let skip = a.label();
        a.op(Op::LoadEnv { d: 6, e: 1, i: 2 })
            .op(Op::GetProp { d: 5, o: 6, site: next1 })
            .op(Op::CallM { d: 5, f: 5, s: 6, argc: 0 })
            .op(Op::GetProp { d: 7, o: 5, site: done });
        a.jump(Op::JFalse { c: 7, t: 0 }, skip);
        a.op(Op::LoadEnv { d: 6, e: 1, i: 1 })
            .op(Op::GetProp { d: 5, o: 6, site: values })
            .op(Op::CallM { d: 6, f: 5, s: 6, argc: 0 })
            .op(Op::StoreEnv { e: 1, i: 2, s: 6 })
            .op(Op::GetProp { d: 5, o: 6, site: next2 })
            .op(Op::CallM { d: 5, f: 5, s: 6, argc: 0 });
        a.bind(skip);
        a.op(Op::StoreEnv { e: 1, i: SINK, s: 5 }).op(Op::Inc { d: 2, s: 2 });
    });
    let (mut vm, env, m) = b.realm(3, m, &[]);
    let xs = vm.array(&vec![Value::num(1.); 1000]);
    let it = vm.array_values(xs);
    set(&mut vm, env, 1, xs);
    set(&mut vm, env, 2, it);
    (vm, m)
}

pub use crate::kernels_composite::{k_effect, k_schema, EFFECT_JS, SCHEMA_JS};

macro_rules! kind {
    ($name:expr, $id:expr, $answer:expr, $prelude:expr, $step:expr, $build:expr) => {
        Kernel { name: $name, id: $id, iters: N, answer: $answer, prelude: $prelude, step: $step, body: "", build: $build }
    };
}

const OS1: &str = "const os=opaque([{a:1,b:2,c:3,d:4},{a:1,b:2,c:3,d:4},{a:1,b:2,c:3,d:4},{a:1,b:2,c:3,d:4}]);";
const OS3: &str = "const os=opaque([{a:1,b:2,c:3,d:4},{c:3,a:1,b:2,d:4},{d:4,b:2,a:1,c:3},{a:1,b:2,c:3,d:4}]);";

pub static KERNELS: &[Kernel] = &[
    kind!("loop", 100, 1e6, "", "sink=i;s++", k_loop),
    kind!("call-closure0", 101, 1e6, "const f=opaque(function(){return 1});", "sink=f();s++", |f| call_closure(f, "call-closure0", 0)),
    kind!("call-closure1", 102, 1e6, "const f=opaque(function(a){return a});", "sink=f(1);s++", |f| call_closure(f, "call-closure1", 1)),
    kind!("call-closure3", 103, 1e6, "const f=opaque(function(a,b,c){return c});", "sink=f(0,0,1);s++", |f| call_closure(f, "call-closure3", 3)),
    kind!("call-method", 104, 1e6, "class C{m(){return 1}} const o=opaque(new C());", "sink=o.m();s++", k_call_method),
    kind!("call-native", 105, 1e6, "const f=opaque(Math.abs);", "sink=f(-1);s++", k_call_native),
    kind!("call-getter", 106, 1e6, "const o=opaque({get g(){return 1}});", "sink=o.g;s++", k_call_getter),
    kind!("prop-read-1", 107, 3e6, OS1, "s+=os[i&3].c", |f| prop_read(f, "prop-read-1", 1)),
    kind!("prop-read-3", 108, 3e6, OS3, "s+=os[i&3].c", |f| prop_read(f, "prop-read-3", 3)),
    kind!("prop-write-1", 109, 1e6, OS1, "os[i&3].c=i;s++", |f| prop_write(f, "prop-write-1", 1)),
    kind!("prop-write-3", 110, 1e6, OS3, "os[i&3].c=i;s++", |f| prop_write(f, "prop-write-3", 3)),
    kind!("alloc-object4", 111, 1e6, "", "sink={a:i,b:1,c:2,d:3};s++", k_alloc_object4),
    kind!("array4", 112, 125001750000.0, "", "const a=[i,1,2,3];a[i&3]=a[(i+1)&3];s+=a[i&3]", k_array4),
    kind!("alloc-closure", 113, 1e6, "", "sink=()=>i;s++", k_alloc_closure),
    kind!("call-new", 114, 1e6, "class C{constructor(){}} const K=opaque(C);", "sink=new K();s++", k_call_new),
    kind!("call-generator-next", 115, 1e6, "const it=opaque(function*(){for(;;)yield 1})();", "sink=it.next().value;s++", k_generator_next),
    kind!(
        "alloc-iterator-result",
        116,
        1e6,
        "const xs=opaque(new Array(1000).fill(1)); let it=xs.values();",
        "let r=it.next();if(r.done){it=xs.values();r=it.next()}sink=r;s++",
        k_iterator_result
    ),
    Kernel { name: "k-schema", id: 117, iters: 10_000, answer: 1e8, prelude: "", step: "", body: SCHEMA_JS, build: k_schema },
    Kernel { name: "k-effect", id: 118, iters: 10_000, answer: 1e4, prelude: "", step: "", body: EFFECT_JS, build: k_effect },
];

pub fn kernel(name: &str) -> Option<&'static Kernel> {
    KERNELS.iter().find(|k| k.name == name)
}

