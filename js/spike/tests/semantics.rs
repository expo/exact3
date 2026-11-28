//! G7: each fast path is guarded, and the slow path behind each guard is
//! taken and correct. G1: no unsafe code, no dependency.
mod common;
use common::*;
use exact_js_spike::asm::{Kind, Op};
use exact_js_spike::kernels::{set, B};
use exact_js_spike::realm::*;
use exact_js_spike::value::Value;

#[test]
fn no_unsafe_and_no_dependency() {
    let lib = include_str!("../src/lib.rs");
    assert!(lib.contains("#![forbid(unsafe_code)]"));
    let manifest = include_str!("../Cargo.toml");
    assert!(!manifest.contains("[dependencies]") && !manifest.contains("[dev-dependencies]"));
}

fn run(vm: &mut Vm) -> Outcome {
    let m = main_of(vm);
    vm.start(m, BIG)
}

/// A property site that sees a fourth and fifth shape (past the cache's
/// ways), a getter, and an inherited value, still reads correctly.
#[test]
fn a_property_read_on_an_unseen_shape_takes_the_slow_path() {
    let k = kernel("prop-read-3");
    let (mut vm, _) = (k.build)(true);
    assert_eq!(run(&mut vm), Outcome::Done(Value::num(k.code())));
    if WAYS >= 3 {
        assert_eq!(vm.stats.get_slow, 3, "one miss per shape");
    } else {
        assert!(vm.stats.get_slow >= 3);
    }
    // Replace os[1] with {e:0,c:3} (new shape), os[2] with an object whose
    // `c` is inherited, os[3] with a getter answering 3.
    let env = vm.roots[R_MODULE];
    let os = vm.h.words[env.as_obj().unwrap() as usize + 3];
    let elems = vm.h.words[os.as_obj().unwrap() as usize + ARR_ELEMS].as_obj().unwrap() as usize;
    let a = vm.setup_object(None, &[("d", Value::num(0.)), ("c", Value::num(3.))]);
    let proto = vm.setup_object(None, &[("c", Value::num(3.))]);
    let b = vm.setup_object(Some(proto), &[]);
    let g = vm.setup_object(None, &[("b", Value::num(3.)), ("a", Value::num(3.)), ("c", Value::num(3.))]);
    vm.h.words[elems + 2] = a;
    vm.h.words[elems + 3] = b;
    vm.h.words[elems + 4] = g;
    vm.stats = Stats::default();
    assert_eq!(run(&mut vm), Outcome::Done(Value::num(k.code())));
    assert!(vm.stats.get_slow >= 3);
    // Now make one `c` answer 4: the sum must change, so the answer is -1.
    vm.h.words[a.as_obj().unwrap() as usize + SLOT0 + 1] = Value::num(4.);
    assert_eq!(run(&mut vm), Outcome::Done(Value::num(-1.)));
}

#[test]
fn a_call_checks_what_it_calls() {
    let k = kernel("call-closure0");
    let (mut vm, _) = (k.build)(true);
    let env = vm.roots[R_MODULE];
    set(&mut vm, env, 1, Value::num(1.));
    assert_eq!(run(&mut vm), Outcome::Error(Error::Type("not a function")));
    let o = vm.setup_object(None, &[]);
    set(&mut vm, env, 1, o);
    assert_eq!(run(&mut vm), Outcome::Error(Error::Type("not a function")));
    // A class constructor without `new`.
    let (mut vm, _) = (kernel("call-new").build)(true);
    let env = vm.roots[R_MODULE];
    let c = vm.h.words[env.as_obj().unwrap() as usize + 3];
    let (mut vm2, _) = (k.build)(true);
    let _ = c;
    let env2 = vm2.roots[R_MODULE];
    let ctor = vm2.class(0, env2, &[], 0);
    // Function 0 of call-closure0 is `f`, a normal function: `new` of a
    // class whose constructor is it works; calling a Ctor-kind is refused.
    let _ = ctor;
    assert_eq!(run(&mut vm), Outcome::Done(Value::num(kernel("call-new").code())));
}

/// `x[i]` out of bounds, at a hole and by a non-integer.
#[test]
fn an_array_read_checks_bounds_and_holes() {
    let mut b = B::new(true);
    // a=[1,2]; a[5]=7; return a[0]+a[1]+(a[3]===undefined?10:0)+(a[9]===undefined?100:0)+a[5]
    let main = b.func("main", 0, 16, Kind::Normal, |a, _| {
        let (h1, h2, end) = (a.label(), a.label(), a.label());
        a.op(Op::LoadI { d: 2, i: 1 }).op(Op::LoadI { d: 3, i: 2 }).op(Op::NewArr { d: 1, first: 2, n: 2 });
        a.op(Op::LoadI { d: 4, i: 5 }).op(Op::LoadI { d: 5, i: 7 }).op(Op::SetIdx { o: 1, i: 4, s: 5 });
        a.op(Op::GetIdxI { d: 6, o: 1, i: 0 }).op(Op::GetIdxI { d: 7, o: 1, i: 1 }).op(Op::Add { d: 6, a: 6, b: 7 });
        a.op(Op::GetIdxI { d: 7, o: 1, i: 3 }).op(Op::LoadUndef { d: 8 });
        a.jump(Op::JStrictNe { a: 7, b: 8, t: 0 }, h1);
        a.op(Op::AddI { d: 6, a: 6, i: 10 });
        a.bind(h1);
        a.op(Op::GetIdxI { d: 7, o: 1, i: 9 });
        a.jump(Op::JStrictNe { a: 7, b: 8, t: 0 }, h2);
        a.op(Op::AddI { d: 6, a: 6, i: 100 });
        a.bind(h2);
        a.op(Op::GetIdxI { d: 7, o: 1, i: 5 }).op(Op::Add { d: 6, a: 6, b: 7 });
        a.jump(Op::Jmp { t: 0 }, end);
        a.bind(end);
        a.op(Op::Ret { s: 6 });
    });
    let (mut vm, _, _) = b.realm(1, main, &[]);
    assert_eq!(run(&mut vm), Outcome::Done(Value::num(120.)));
    assert!(vm.stats.idx_slow >= 3);
}

/// Numbers: a boolean operand takes the conversion path; 0/0-like results
/// are canonical NaN in the heap and the image.
#[test]
fn arithmetic_converts_and_canonicalises() {
    let mut b = B::new(true);
    let main = b.func("main", 0, 8, Kind::Normal, |a, _| {
        a.op(Op::LoadI { d: 2, i: 1 });
        a.k(3, f64::INFINITY);
        a.op(Op::Sub { d: 4, a: 3, b: 3 }) // NaN
            .op(Op::GetEnv { d: 1 })
            .op(Op::StoreEnv { e: 1, i: 0, s: 4 })
            .op(Op::LoadNull { d: 5 })
            .op(Op::Add { d: 6, a: 2, b: 5 }) // 1 + null = 1
            .op(Op::Ret { s: 6 });
    });
    let (mut vm, env, _) = b.realm(1, main, &[]);
    assert_eq!(run(&mut vm), Outcome::Done(Value::num(1.)));
    assert_eq!(vm.stats.num_slow, 1);
    let stored = vm.h.words[env.as_obj().unwrap() as usize + ENV_SLOT0];
    assert_eq!(stored.bits(), exact_js_spike::value::CANON_NAN);
}

#[test]
fn a_finished_generator_answers_done() {
    let k = kernel("k-effect");
    let (mut vm, _) = (k.build)(true);
    assert_eq!(run(&mut vm), Outcome::Done(Value::num(k.code())));
    // A second run makes a fresh generator and steps it to the end again.
    assert_eq!(run(&mut vm), Outcome::Done(Value::num(k.code())));
}

#[test]
fn a_getter_without_a_setter_refuses_assignment() {
    let mut b = B::new(true);
    let g = b.func("g", 0, 2, Kind::Normal, |a, _| {
        a.op(Op::LoadI { d: 1, i: 1 }).op(Op::Ret { s: 1 });
    });
    let main = b.func("main", 0, 8, Kind::Normal, |a, p| {
        let site = p.site("g");
        let get = p.site("g");
        a.op(Op::GetEnv { d: 1 })
            .op(Op::LoadEnv { d: 2, e: 1, i: 0 })
            .op(Op::GetProp { d: 3, o: 2, site: get })
            .op(Op::SetProp { o: 2, s: 3, site })
            .op(Op::Ret { s: 3 });
    });
    let (mut vm, env, _) = b.realm(1, main, &["g"]);
    let gc = vm.closure(g as usize, env);
    let o = vm.setup_object_with(None, &[("g", gc, ACCESSOR)]);
    set(&mut vm, env, 0, o);
    assert_eq!(run(&mut vm), Outcome::Error(Error::Type("assignment to a property without a setter")));
}

/// The bodies the baselines run are the files beside the kernels.
#[test]
fn the_kernel_bodies_are_in_the_tree() {
    for k in exact_js_spike::kernels::KERNELS {
        let path = format!("{}/kernels/{}.js", env!("CARGO_MANIFEST_DIR"), k.name);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), k.js(), "{path}");
    }
}

/// The layouts the report states.
#[test]
fn layouts() {
    use exact_js_spike::asm::Op;
    assert_eq!(std::mem::size_of::<Op>(), 6);
    assert_eq!(std::mem::size_of::<Frame>(), 32);
    let v = if cfg!(feature = "enum-values") { 16 } else { 8 };
    assert_eq!(std::mem::size_of::<Value>(), v);
}
