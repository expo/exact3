//! G6: the collector. Copying, run only when an allocation would pass the
//! collection threshold (a function of the program and the budget), and
//! inside the timed loops of every kernel that allocates.
mod common;
use common::*;
use exact_js_spike::kernels::KERNELS;
use exact_js_spike::realm::*;

const ALLOCATING: &[&str] = &[
    "alloc-object4",
    "array4",
    "alloc-closure",
    "call-new",
    "call-generator-next",
    "alloc-iterator-result",
    "k-schema",
    "k-effect",
];

#[test]
fn allocating_kernels_collect_inside_their_loop() {
    for name in ALLOCATING {
        let k = kernel(name);
        let (mut vm, _) = (k.build)(true);
        let m = main_of(&vm);
        // Warm, as the timed call is warm, then count the timed call's work.
        assert!(matches!(vm.start(m, BIG), Outcome::Done(_)));
        let before = vm.stats.gcs;
        let m = main_of(&vm);
        assert!(matches!(vm.start(m, BIG), Outcome::Done(_)));
        let gcs = vm.stats.gcs - before;
        println!("{name}: {gcs} collections in one warm call");
        assert!(gcs >= 1, "{name}");
    }
}

#[test]
fn collecting_at_every_allocation_changes_no_answer_or_fuel() {
    for k in KERNELS.iter().filter(|k| k.name != "k-schema") {
        let (answer, fuel) = whole(k);
        let (mut vm, _) = (k.build)(true);
        vm.h.stress = true;
        let m = main_of(&vm);
        assert_eq!(vm.start(m, BIG), Outcome::Done(answer), "{}", k.name);
        assert_eq!(vm.fuel_spent(), fuel, "{}", k.name);
    }
}

#[test]
fn collections_happen_at_the_same_points_every_run() {
    for name in ALLOCATING {
        let k = kernel(name);
        let run = || {
            let (mut vm, _) = (k.build)(true);
            let m = main_of(&vm);
            assert!(matches!(vm.start(m, BIG), Outcome::Done(_)));
            (vm.stats.clone(), vm.image())
        };
        assert_eq!(run(), run(), "{name}");
    }
}
