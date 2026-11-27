use exact_js_value::Shape;
use exact_js_vm::{IcStats, Realm};
use exact_js_vm_api::{bytecode::*, *};
use exact_plan::Value;
struct NoHost;
impl Host for NoHost {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected request")
    }

    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}
fn program() -> Verified {
    let mut read = Function::new("read", 2);
    read.sites = 1;
    read.emit(Op::GetProp, &[1, 0, 0, 0]);
    read.emit(Op::Return, &[1]);
    let mut write = Function::new("write", 3);
    write.sites = 2;
    write.emit(Op::LoadInt, &[1, 19]);
    write.emit(Op::SetProp, &[0, 0, 1, 0]);
    write.emit(Op::GetProp, &[2, 0, 0, 1]);
    write.emit(Op::Return, &[2]);
    let mut p = BytecodeArtifact::new(vec![read, write]);
    p.constants.push(Constant::String(b"x".to_vec()));
    Realm::verify_bytecode(&p.encode()).unwrap()
}
type Verified = exact_js_vm::VerifiedBytecode;
fn call(r: &mut Realm, name: &str, n: usize) {
    let mut fields = (0..n)
        .map(|i| (format!("p{i}"), Shape::Number))
        .collect::<Vec<_>>();
    fields.push(("x".into(), Shape::Number));
    let v = Value::record((0..=n).map(|i| Value::Number(i as f64)).collect::<Vec<_>>());
    assert_eq!(
        r.start_call(
            name,
            &[v],
            &[Shape::Record(fields)],
            &Shape::Number,
            &mut NoHost
        ),
        CallOutcome::Settled(Ok(Value::Number(if name == "write" {
            19.
        } else {
            n as f64
        })))
    );
}
#[test]
fn seeded_register_ic() {
    for count in 1..=5 {
        let mut r = Realm::new(Default::default(), Default::default());
        r.load(program()).unwrap();
        for n in 0..count {
            call(&mut r, "read", n);
            call(&mut r, "write", n)
        }
        let before = r.ic_stats();
        for n in 0..count {
            call(&mut r, "read", n);
            call(&mut r, "write", n)
        }
        let after = r.ic_stats();
        let hits = (count * 3) as u64;
        assert_eq!(after.misses, before.misses);
        assert!(after.shape_comparisons - before.shape_comparisons <= 4 * hits);
        assert_eq!(after.dictionary_lookups, 0);
        assert_eq!(after.shape_tree_walks, before.shape_tree_walks);
        assert_eq!(
            (
                after.monomorphic_hits - before.monomorphic_hits,
                after.polymorphic_hits - before.polymorphic_hits,
                after.megamorphic_hits - before.megamorphic_hits
            ),
            match count {
                1 => (hits, 0, 0),
                2..=4 => (0, hits, 0),
                _ => (0, 0, hits),
            }
        );
        eprintln!("shapes={count} warm_hits={hits} additional_walks=0 dictionary_lookups=0");
        let snapshot = r.snapshot().unwrap();
        let image = Realm::encode_snapshot(&snapshot);
        for mut restored in [
            Realm::from_checkpoint(&image, Default::default()).unwrap(),
            r.restore_in_session(&image, Default::default(), None)
                .unwrap(),
            Realm::fork(&snapshot).unwrap(),
        ] {
            assert_eq!(restored.ic_stats(), IcStats::default());
            call(&mut restored, "read", count - 1);
            assert_eq!(restored.ic_stats().misses, 1);
        }
    }
}
#[test]
fn seeded_dictionary_threshold() {
    let mut r = Realm::new(Default::default(), Default::default());
    r.load(program()).unwrap();
    call(&mut r, "read", 63);
    assert_eq!(r.ic_stats().dictionary_lookups, 0);
    call(&mut r, "read", 64);
    assert!(r.ic_stats().dictionary_lookups > 0);
}

#[test]
fn seeded_feedback_capacity_charged_before_warmup() {
    let mut f = Function::new("main", 1);
    for _ in 0..512 {
        f.emit(Op::Move, &[0, 0]);
    }
    f.sites = 512;
    f.emit(Op::Return, &[0]);
    let p = Realm::verify_bytecode(&BytecodeArtifact::new(vec![f]).encode()).unwrap();
    let mut r = Realm::new(
        Limits {
            heap_bytes: 128 * 1024,
            ..Default::default()
        },
        Default::default(),
    );
    assert!(matches!(r.load(p), Err(Failure::Limit(LimitKind::Heap))));
}
