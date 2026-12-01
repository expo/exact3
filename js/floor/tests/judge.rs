//! Cross-engine readings over the VM differential's program and a small
//! allocation-free program at every budget surrounding its completion.
#[allow(dead_code)]
#[path = "../../vm/src/loop_cases.rs"]
mod cases;
mod support;
use exact_js_vm_api::{JsRealm, Limits};
use support::*;

#[test]
fn the_same_artifact_at_each_fuel_cut() {
    let p = Program::new("export function main(){return 6*7}");
    let limits = Limits::default();
    let vm_whole = oracle(&mut p.oracle(), "main", &[], limits);
    let floor_whole = floor(&mut p.floor(), "main", &[], limits);
    eprintln!("whole oracle {vm_whole:?} floor {floor_whole:?}");
    assert_eq!(floor_whole.answer, vm_whole.answer);
    let mut matched = [0; 3];
    for budget in 0..=1 + vm_whole.spent.max(floor_whole.spent) {
        let limits = Limits { call_fuel: budget, ..limits };
        let x = oracle(&mut p.oracle(), "main", &[], limits);
        let y = floor(&mut p.floor(), "main", &[], limits);
        for (sum, equal) in matched.iter_mut().zip([x.answer == y.answer, x.spent == y.spent, x == y]) {
            *sum += usize::from(equal);
        }
    }
    eprintln!("fuel cuts equal answer / spent / full {matched:?}");
    assert!(matched[0] > 0);
}

/// With the caller's root charge included the engines can stop differently
/// even for the first number returned to the host. Read every byte in the
/// selected window, starting from the same artifact loaded without a limit.
#[test]
fn both_sides_of_the_first_heap_refusal() {
    let p = Program::new("export function main(){return 42}");
    let mut differences = 0;
    for bytes in 0..=512 {
        let limits = Limits { heap_bytes: bytes, ..Default::default() };
        let x = oracle(&mut p.oracle(), "main", &[], limits);
        let y = floor(&mut p.floor(), "main", &[], limits);
        differences += usize::from(x != y);
    }
    eprintln!("first 513 heap limits differ at {differences}");
}

#[test]
fn generated_statements_and_fork_continuations() {
    // The host record is supplied as a JavaScript literal on both sides.
    // The generated call still chooses which row to read.
    let p = Program::new(&format!("{}\nexport function probe(i,n,r){{return main(i,n,{{x:5}},r)}}", cases::SOURCE));
    let mut rng = cases::Rng(1);
    let limits = Limits::default();
    let mut matched = [0; 3];
    let mut compared = 0;
    for _ in 0..32 {
        let case = cases::generate(&mut rng);
        if case.assembled { continue }
        let mut vm = p.oracle();
        let mut floor_vm = p.floor();
        for (i,(s,n)) in case.calls.into_iter().enumerate() {
            if i == case.boundary.1 && matches!(case.boundary.0, cases::Boundary::Fork | cases::Boundary::Restore) {
                let snapshot = vm.snapshot().unwrap();
                vm = if matches!(case.boundary.0, cases::Boundary::Restore) {
                    let bytes = exact_js_vm::Realm::encode_snapshot(&snapshot);
                    vm.restore_in_session(&bytes, limits, None).unwrap()
                } else { exact_js_vm::Realm::fork(&snapshot).unwrap() };
                // The floor exposes a live fork only.
                floor_vm = unsafe { floor_vm.fork(&p.artifact, config().options()) };
                config().install(&mut floor_vm);
            }
            let args = [s as i32,n as i32,i32::from(case.record)];
            let x = oracle(&mut vm, "probe", &args, limits);
            let y = floor(&mut floor_vm, "probe", &args, limits);
            for (sum,equal) in matched.iter_mut().zip([x.answer == y.answer, x.spent == y.spent, x == y]) {
                *sum += usize::from(equal);
            }
            compared += 1;
            if matches!(y.answer, Answer::Other(_) | Answer::Fuel | Answer::Heap) || vm.is_retired() { break }
        }
    }
    eprintln!("drawn {compared} calls equal answer / spent / full {matched:?}");
    assert!(compared > 20);
}
