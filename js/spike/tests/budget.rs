//! G3: the memory budget. Every allocation is charged in 8-byte words; an
//! allocation that would pass the limit after a collection fails, at a point
//! fixed by the program and the budget.
mod common;
use common::*;
use exact_js_spike::asm::{Kind, Op};
use exact_js_spike::kernels::B;
use exact_js_spike::realm::*;

/// `const a=[]; for(let i=0;;i++) a[i]={a:i,b:i,c:i,d:i}`: the live set grows
/// until the budget refuses an allocation.
fn hoarder(limit: usize) -> (Vm, exact_js_spike::value::Value) {
    let mut b = B::new(true);
    let lit = b.p.lit(&["a", "b", "c", "d"]);
    let main = b.func("main", 0, 12, Kind::Normal, |a, _| {
        let top = a.label();
        a.op(Op::NewArr { d: 1, first: 2, n: 0 }).op(Op::LoadI { d: 2, i: 0 });
        a.bind(top);
        a.op(Op::Mov { d: 3, s: 2 })
            .op(Op::Mov { d: 4, s: 2 })
            .op(Op::Mov { d: 5, s: 2 })
            .op(Op::Mov { d: 6, s: 2 })
            .op(Op::NewObj { d: 7, lit, first: 3 })
            .op(Op::SetIdx { o: 1, i: 2, s: 7 })
            .op(Op::Inc { d: 2, s: 2 });
        a.jump(Op::Jmp { t: 0 }, top);
    });
    let (vm, _, m) = b.realm(1, main, &[]);
    let mut vm = vm;
    vm.h.limit = limit / 8;
    (vm, m)
}

fn fail_point(limit: usize, stress: bool) -> (u64, u64, u64) {
    let (mut vm, m) = hoarder(limit);
    vm.h.stress = stress;
    assert_eq!(vm.start(m, BIG), Outcome::Error(Error::Heap));
    assert!(vm.charged_bytes() <= limit as u64, "{} > {limit}", vm.charged_bytes());
    (vm.fuel_spent(), vm.charged_bytes(), vm.stats.gcs)
}

#[test]
fn passing_the_budget_fails_at_a_fixed_allocation() {
    for limit in [1 << 20, 3 << 20, 16 << 20] {
        let a = fail_point(limit, false);
        assert_eq!(a, fail_point(limit, false));
        assert!(a.2 > 0, "collected before failing");
        // With a collection at every allocation the failure can only come
        // earlier or at the same allocation, never later.
        if limit == 1 << 20 {
            let s = fail_point(limit, true);
            assert!(s.0 <= a.0, "{s:?} {a:?}");
        }
        println!("limit {limit}: fails after {} fuel at {} bytes, {} collections", a.0, a.1, a.2);
    }
}

#[test]
fn the_kernels_run_inside_the_design_budget() {
    for k in exact_js_spike::kernels::KERNELS {
        let (mut vm, _) = (k.build)(true);
        let m = main_of(&vm);
        assert!(matches!(vm.start(m, BIG), Outcome::Done(_)), "{}", k.name);
        assert!(vm.charged_bytes() <= 64 << 20);
    }
}
