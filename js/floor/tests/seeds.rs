//! Mutations of loaded code, site data and a root map. They live entirely
//! in the test realm, so the measured dispatch contains no seed branches.
#[allow(dead_code)]
mod support;
use exact_js_floor::{gc, heap::*, load::X_GET_OWN, value::*};
use exact_js_vm_api::{bytecode::{BytecodeArtifact, Constant, Function, Op}, Limits};
use support::*;

fn assembled(mut body: Function, ops: &[(Op,&[u32])], keys: &[&[u8]]) -> Program {
    for &(op, args) in ops { body.emit(op,args); }
    let mut artifact = BytecodeArtifact::new(vec![body]);
    artifact.constants = keys.iter().map(|k| Constant::String(k.to_vec())).collect();
    let verified = exact_js_vm::verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
    Program { artifact, verified }
}

#[test]
fn charging_on_return_runs_past_a_cut() {
    let p = assembled(Function::new("main",1), &[(Op::LoadInt,&[0,7]),(Op::Return,&[0])], &[]);
    let limits = Limits { call_fuel: 1, ..Default::default() };
    let expected = oracle(&mut p.oracle(), "main", &[], limits);
    let mut clean = p.floor();
    assert_eq!(floor(&mut clean,"main",&[],limits).answer, expected.answer);
    let mut seeded = p.floor();
    let body = seeded.bodies.last_mut().unwrap();
    let price = body.entry_cost;
    body.entry_cost = 0;
    // The return takes its continuation price from the word before halt.
    unsafe { *seeded.halt.sub(1) = u64::from(price) << 32; }
    let wrong = floor(&mut seeded,"main",&[],limits);
    // The late charge observes the result already written. The unmodified
    // realm is still in the function and has not performed the return.
    assert_ne!(unsafe { *seeded.result }, unsafe { *clean.result });
    assert!(wrong.answer != expected.answer || seeded.fp == seeded.frames);
}

#[test]
fn a_new_shape_cannot_use_an_old_offset() {
    let mut f = Function::new("main",2);
    f.sites = 1;
    let p = assembled(f,&[(Op::GetProp,&[1,0,0,0]),(Op::Return,&[1])],&[b"x"]);
    unsafe {
        let run = |seed| {
            let mut r = p.floor();
            let x = r.atom(b"x");
            let y = r.atom(b"y");
            let first = r.plain();
            r.add(first,x,0,int(17));
            let other = r.plain();
            r.add(other,y,0,int(31));
            r.add(other,x,0,int(29));
            assert_eq!(r.run_export("main",&[first]).unwrap(),int(17));
            let site = r.bodies.last().unwrap().code;
            assert_eq!(*site as u16,X_GET_OWN);
            if seed { *site.add(1) = u64::from(x) | ((*ptr(other) as u32 as u64) << 32); }
            r.run_export("main",&[other]).unwrap()
        };
        assert_eq!((run(false),run(true)),(int(29),int(31)));
    }
}

#[test]
fn a_moved_alias_in_a_live_register_stays_equal() {
    let p = assembled(Function::new("main",3),&[(Op::StrictEq,&[2,0,1]),(Op::Return,&[2])],&[]);
    unsafe {
        let run = |seed| {
            let mut r = p.floor();
            let f = r.export("main").unwrap();
            let o = r.plain();
            let mut args = [o,o];
            let dst = r.result;
            let halt = r.halt;
            let pc = r.call_value(dst,f,UNDEF,args.as_mut_ptr(),2,false,halt).unwrap();
            r.pc = pc;
            if seed { r.bodies.last_mut().unwrap().live[0] &= !1; }
            gc::collect(&mut r);
            // Compare the alias before dereferencing any stale word.
            *r.regs == *r.regs.add(1)
        };
        assert!(run(false));
        assert!(!run(true));
    }
}
