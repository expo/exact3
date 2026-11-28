//! G4: the image. The whole state serialises to little-endian fixed-width
//! bytes with handles as 32-bit indices, restores, and continues to the same
//! answer with the same fuel; two restores are a fork; inline caches are not
//! in the image and change no answer and no fuel count.
mod common;
use common::*;
use exact_js_spike::kernels::KERNELS;
use exact_js_spike::realm::*;

#[test]
fn a_suspended_run_restores_twice_and_both_finish_alike() {
    for name in ["k-effect", "k-schema", "call-generator-next", "alloc-iterator-result", "call-getter", "array4"] {
        let k = kernel(name);
        let (answer, fuel) = whole(k);
        for cut in [fuel / 3, fuel / 2 + 7, fuel - 5] {
            let (mut vm, _) = (k.build)(true);
            let m = main_of(&vm);
            assert_eq!(vm.start(m, cut as i64), Outcome::Fuel);
            let bytes = vm.image();
            let prog = vm.prog.clone();
            drop(vm);
            let mut forks: Vec<Vm> = (0..2).map(|_| Vm::restore(prog.clone(), &bytes).unwrap()).collect();
            // A restored realm re-images to the same bytes.
            assert_eq!(forks[0].image(), bytes, "{name}");
            // The forks are independent: run one, then the other.
            for f in forks.iter_mut() {
                assert_eq!(f.resume(BIG, &mut NoHost), Outcome::Done(answer), "{name} {cut}");
                assert_eq!(f.fuel_spent(), fuel, "{name}");
            }
            assert_eq!(forks[0].image(), forks[1].image(), "{name}");
        }
    }
}

#[test]
fn caches_change_no_answer_and_no_fuel() {
    for k in KERNELS {
        let (answer, fuel) = whole(k);
        // Every 1,001 units, drop every cache entry.
        let (a, f, _) = sliced(k, 1001, |vm| {
            for c in vm.caches.iter_mut() {
                *c = EMPTY_CACHE;
            }
        });
        assert_eq!((a, f), (answer, fuel), "{}", k.name);
    }
}

#[test]
fn a_corrupt_image_is_refused_by_name() {
    let k = kernel("k-effect");
    let (mut vm, _) = (k.build)(true);
    let m = main_of(&vm);
    assert_eq!(vm.start(m, 50_000), Outcome::Fuel);
    let bytes = vm.image();
    let prog = vm.prog.clone();
    assert!(matches!(Vm::restore(prog.clone(), &bytes[..bytes.len() - 1]), Err(Error::Image(_))));
    let mut bad = bytes.clone();
    // A handle in the first record past the header, made to point nowhere.
    let at = 4 + 4 + 8 + 4 + 8 * 2;
    bad[at..at + 8].copy_from_slice(&(0xfffa_0000_7fff_ffffu64).to_le_bytes());
    assert!(matches!(Vm::restore(prog.clone(), &bad), Err(Error::Image(_))));
    let other = kernel("k-schema");
    let (vm2, _) = (other.build)(true);
    assert!(matches!(Vm::restore(vm2.prog.clone(), &bytes), Err(Error::Image("another program"))));
}
