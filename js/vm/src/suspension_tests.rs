use super::*;
use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op};
use std::time::Instant;
use suspension::{Resume, Segment};

struct Local;

impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request")
    }
}

fn roundtrip(registers: u32, duplicate: bool) -> [usize; 2] {
    let mut function = Function::new("resume", registers);
    function.emit(Op::Return, &[registers - 1]);
    let artifact = BytecodeArtifact::new(vec![function]);
    let mut realm = Realm::new(Default::default(), Default::default());
    realm
        .load(Realm::verify_bytecode(&artifact.encode()).unwrap())
        .unwrap();
    realm.remaining = 1 << 20;
    let closure = realm.record(K::Closure, &[V::int(0)], None).unwrap();
    realm.frame(0, closure, &[], 0).unwrap();
    let retained = realm.empty_object().unwrap();
    realm.regs[0] = retained;
    let destination = V::number(f64::from(registers - 1));
    let start = Instant::now();
    if duplicate {
        realm.suspend(destination).unwrap();
    }
    let capsule = realm.suspend(destination).unwrap();
    realm.frames.clear();
    realm.regs.clear();
    realm.roots.clear();
    realm.root(capsule).unwrap();
    realm.collect().unwrap();
    assert!(realm.kind_matches(retained, K::Object));
    assert!(matches!(
        realm.resume_frame(capsule, Resume::Next, V::int(18), &mut Local),
        Ok(Segment::Returned(value)) if value == V::int(18)
    ));
    println!(
        "suspension registers={registers} seed={duplicate} words={:?} elapsed={:?}",
        realm.suspension_words,
        start.elapsed()
    );
    realm.suspension_words
}

#[test]
fn seeded_suspension_copies_each_register_once_per_transition() {
    for registers in [16, 128] {
        let bound = |words: [usize; 2]| words.into_iter().all(|n| n == registers as usize);
        assert!(bound(roundtrip(registers, false)));
        assert!(!bound(roundtrip(registers, true)));
    }
}
