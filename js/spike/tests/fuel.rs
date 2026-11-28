//! G2: fuel. A run given N units stops at a point that is a function of the
//! program and N alone, and resumes to the same answer and the same total.
//! Rule (default build): one unit an instruction (a fused pair costs two),
//! checked before the instruction; a run stops before the first instruction
//! it cannot pay for, having spent N, or N-1 before a fused pair. Rule (`block-fuel`): a basic
//! block's length is charged when control enters it; a run stops at the entry
//! of the first block it cannot pay for, having spent at most N. Rule
//! (`edge-fuel`): a call or a backward jump costs one unit, paid before it
//! runs; a run stops before the first it cannot pay for, having spent N.
mod common;
use common::*;
use exact_js_spike::asm::{Asm, Kind, Op};
use exact_js_spike::kernels::{B, KERNELS};
use exact_js_spike::realm::*;
use exact_js_spike::value::Value;

#[test]
fn every_kernel_resumes_to_the_same_answer_and_fuel() {
    for k in KERNELS {
        let (answer, fuel) = whole(k);
        assert_eq!(answer.as_num(), Some(k.code()), "{}", k.name);
        // A slice that does not divide any loop evenly.
        let slice = (fuel / 37).max(1) as i64 | 1;
        let (a, f, stops) = sliced(k, slice, |_| {});
        assert_eq!((a, f), (answer, fuel), "{}", k.name);
        assert!(stops >= 30, "{}: {stops} stops", k.name);
    }
}

#[test]
fn a_stop_is_a_function_of_the_program_and_n() {
    for name in ["k-effect", "k-schema", "call-getter", "call-generator-next", "alloc-closure"] {
        let k = kernel(name);
        let total = whole(k).1 as i64;
        for n in [1i64, 2, 3, 977, 123_457, 300_001].into_iter().filter(|n| *n < total) {
            let image = |n: i64| {
                let (mut vm, _) = (k.build)(true);
                let m = main_of(&vm);
                assert_eq!(vm.start(m, n), Outcome::Fuel, "{name} {n}");
                let spent = vm.fuel_spent();
                if cfg!(feature = "edge-fuel") {
                    assert_eq!(spent, n as u64, "{name}");
                } else if cfg!(feature = "block-fuel") {
                    assert!(spent <= n as u64 && n as u64 - spent < max_block(&vm), "{name} {n}: {spent}");
                } else {
                    // Before a fused pair (two units) one unit may remain.
                    assert!(spent <= n as u64 && n as u64 - spent < 2, "{name} {n}: {spent}");
                }
                (vm.image(), spent)
            };
            assert_eq!(image(n), image(n), "{name} {n}");
        }
    }
}

/// A seed of the rule: a VM that charged nothing for a fused pair would stop
/// elsewhere. The fused and unfused programs must spend the same.
#[test]
fn fusion_changes_no_fuel_count() {
    for k in KERNELS {
        let (mut a, _) = (k.build)(true);
        let (mut b, _) = (k.build)(false);
        let (ma, mb) = (main_of(&a), main_of(&b));
        assert!(matches!(a.start(ma, BIG), Outcome::Done(_)));
        assert!(matches!(b.start(mb, BIG), Outcome::Done(_)));
        assert_eq!(a.fuel_spent(), b.fuel_spent(), "{}", k.name);
    }
}

struct Log(Vec<u64>);
impl Host for Log {
    fn call(&mut self, _: u8, args: &[Value], spent: u64) -> Value {
        self.0.push(spent);
        args[0]
    }
}

#[test]
fn a_host_call_observes_the_exact_fuel_spent() {
    let mut b = B::new(false);
    // i=0; n=5; do { host(i); i++ } while (i<n); return i
    let main = b.func("main", 0, 6, Kind::Normal, |a: &mut Asm, _| {
        let top = a.label();
        a.op(Op::LoadI { d: 1, i: 0 }).op(Op::LoadI { d: 2, i: 5 });
        a.bind(top);
        a.op(Op::Host { d: 3, op: 1, s: 1, argc: 1 }).op(Op::Inc { d: 1, s: 1 });
        a.jump(Op::JLt { a: 1, b: 2, t: 0 }, top);
        a.op(Op::Ret { s: 1 });
    });
    let (mut vm, _, m) = b.realm(1, main, &[]);
    let mut log = Log(vec![]);
    assert_eq!(vm.start_with(m, 1000, &mut log), Outcome::Done(Value::num(5.)));
    // The assembler puts a jump before the loop head (straight-line code
    // never falls into a block). Per instruction, the k-th host call has
    // paid for LoadI, LoadI, Jmp, then k loop bodies and itself; by block, it
    // has paid for the entry block and k+1 whole loop blocks.
    // By edge, it has paid for the k backward jumps before it.
    let expect: Vec<u64> = (0..5)
        .map(|k| if cfg!(feature = "edge-fuel") { k } else if cfg!(feature = "block-fuel") { 3 + 3 * (k + 1) } else { 4 + 3 * k })
        .collect();
    assert_eq!(log.0, expect);
    assert_eq!(vm.fuel_spent(), if cfg!(feature = "edge-fuel") { 5 } else { 3 + 15 + 1 });
}
