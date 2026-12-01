//! Three faults seeded into a loaded floor realm, each of which the judge
//! must see: its tally moves from the clean realm's. The mutations are made
//! by the test to loaded code, site data and a root map, so the measured
//! dispatch holds no seed branch.
#[allow(dead_code)]
mod support;
use exact_js_floor::{heap::*, load::X_GET_OWN, value::*};
use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op};
use support::*;

fn assembled(mut body: Function, ops: &[(Op, &[u32])]) -> Program {
    for &(op, args) in ops {
        body.emit(op, args);
    }
    let artifact = BytecodeArtifact::new(vec![body]);
    let verified =
        exact_js_vm::verify_with_units(&artifact.encode(), artifact.required_units).unwrap();
    Program { artifact, verified }
}

/// Every word of code in the realm: a site is found by its opcode and the
/// atom in its next word, which no operand word repeats here.
unsafe fn sites(vm: &Vm) -> Vec<*mut u64> {
    let mut out = vec![];
    for body in &vm.bodies {
        for k in 0..body.words as usize - 1 {
            out.push(body.code.add(k));
        }
    }
    out
}

fn moved(clean: &Tally, seeded: &Tally) {
    eprintln!("clean  {clean:?}\nseeded {seeded:?}");
    assert_eq!(clean.answers, clean.calls);
    assert_eq!(clean.heap_agree, clean.heap_points);
    assert_ne!(clean, seeded);
}

/// A block's price charged where it ends rather than where it begins lets
/// a run complete under a budget that should stop it first.
#[test]
fn a_block_charged_where_it_ends() {
    let p = assembled(
        Function::new("main", 1),
        &[(Op::LoadInt, &[0, 7]), (Op::Return, &[0])],
    );
    let case = Case {
        calls: vec![("main", vec![])],
        boundary: (Boundary::None, 0),
    };
    let seed = |vm: &mut Vm, _: usize| {
        let body = vm.bodies.last_mut().unwrap();
        let price = body.entry_cost;
        body.entry_cost = 0;
        // The return takes its continuation price from the word before halt.
        unsafe { *vm.halt.sub(1) = u64::from(price) << 32 };
    };
    let clean = judge(&p, &case, None, 100);
    let seeded = judge(&p, &case, Some(&seed), 100);
    moved(&clean, &seeded);
    assert!(seeded.cuts_agree < clean.cuts_agree);
}

/// A read site answering from an offset cached for another shape.
#[test]
fn a_cache_hit_on_a_changed_shape() {
    let p = Program::new(
        "const A={x:17,y:1};const B={y:31,x:29};
         export function main(k){const o=k?B:A;return o.x}
         export function pick(){return B}",
    );
    let case = Case {
        calls: vec![("main", vec![0]), ("main", vec![1])],
        boundary: (Boundary::None, 0),
    };
    // SAFETY: the site and the record are the test realm's own.
    let seed = |vm: &mut Vm, i: usize| unsafe {
        if i != 1 {
            return;
        }
        let fuel = vm.fuel;
        let b = vm.run_export("pick", &[]).unwrap();
        vm.fuel = fuel;
        let x = u64::from(vm.atom(b"x"));
        for site in sites(vm) {
            if *site as u16 == X_GET_OWN && *site.add(1) as u32 as u64 == x {
                // The cached shape becomes B's; the offset stays A's.
                *site.add(1) = x | (*ptr(b) as u32 as u64) << 32;
            }
        }
    };
    let clean = judge(&p, &case, None, 100);
    let seeded = judge(&p, &case, Some(&seed), 100);
    moved(&clean, &seeded);
    assert!(seeded.answers < clean.answers);
}

/// A collection that moves an object while a register still holds it: the
/// root map loses every live register, so the copy is never reached and
/// the register keeps the old address.
#[test]
fn a_collection_moves_an_object_a_register_holds() {
    let p = Program::new(
        "export function main(n){const keep={v:5,w:6};let s=0;
         for(let i=0;i<n;i++){const t={a:i,b:i,c:i};s+=t.a&1}
         return s+keep.v+keep.w}",
    );
    let case = Case {
        calls: vec![("main", vec![200])],
        boundary: (Boundary::None, 0),
    };
    // The stale address faults; the judge reads the fault, quietly.
    std::panic::set_hook(Box::new(|_| {}));
    let seed = |vm: &mut Vm, _: usize| {
        for body in vm.bodies.iter_mut() {
            body.live.iter_mut().for_each(|w| *w = 0);
            body.after.iter_mut().for_each(|w| *w = 0);
        }
    };
    let clean = judge(&p, &case, None, 50);
    let seeded = judge(&p, &case, Some(&seed), 50);
    moved(&clean, &seeded);
    assert!(seeded.heap_agree < clean.heap_agree);
}
