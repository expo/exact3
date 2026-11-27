use super::*;
use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op};
struct Door;
impl Host for Door {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected post")
    }
}
fn realm() -> Realm {
    let mut f = Function::new("noop", 1);
    f.emit(Op::Return, &[0]);
    let p = BytecodeArtifact::new(vec![f]);
    let mut r = Realm::new(Default::default(), Default::default());
    r.load(Realm::verify_bytecode(&p.encode()).unwrap())
        .unwrap();
    r
}
fn image(r: &Realm) -> EncodedSnapshot {
    Realm::encode_snapshot(&r.snapshot().unwrap())
}

#[test]
fn seeded_legacy_checkpoint_keeps_error_constructor_identity() {
    use sha2::{Digest, Sha256};

    let mut f = Function::new("noop", 1);
    f.emit(Op::Return, &[0]);
    let mut artifact = BytecodeArtifact::new(vec![f]);
    artifact.globals = 2;
    let mut r = Realm::new(Default::default(), Default::default());
    r.load(Realm::verify_bytecode(&artifact.encode()).unwrap()).unwrap();
    r.remaining = 1 << 20;
    let error = V::builtin("errors", b"Error").unwrap();
    let type_error = V::builtin("errors", b"TypeError").unwrap();
    for (slot, identity) in [error, type_error].into_iter().enumerate() {
        r.state.globals[slot] = r.error_class(identity).unwrap();
    }
    for identity in [error, type_error] {
        r.state.intrinsics.remove(&u32::from(identity.core_id().unwrap()));
    }
    r.roots.clear();
    let mut bytes = image(&r).bytes;
    bytes[4..8].copy_from_slice(&7u32.to_le_bytes());
    bytes.truncate(bytes.len() - 4);
    let saved = EncodedSnapshot { digest: Sha256::digest(&bytes).into(), bytes };
    let mut restored = Realm::from_checkpoint(&saved, Default::default()).unwrap();
    restored.remaining = 1 << 20;
    let original = restored.state.globals[1];
    assert_eq!(restored.error_class(type_error).unwrap(), original);
}
#[test]
fn seeded_middle_delete_repackages_and_keeps_descriptors() {
    let mut r = realm();
    let obj = r.empty_object().unwrap();
    for (key, value) in [(b"x", 1), (b"y", 2), (b"z", 3)] {
        r.named(obj, key, V::int(value)).unwrap();
    }
    let shape = r.object_shape(obj).unwrap();
    r.hide_property(obj, 6).unwrap();
    r.delete_slot(obj, 4).unwrap();
    assert_eq!(r.object_shape(obj).unwrap(), shape::DICTIONARY);
    assert_eq!(
        r.property(obj, seam::Key::Name(b"z")).unwrap(),
        Some((4, V::int(3)))
    );
    let keys = r.own_keys(obj, false).unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(r.state.heap.bytes(keys[0]).unwrap(), b"x");
    assert_eq!(r.state.shapes.parent(shape::ShapeId(0)), shape::ShapeId(0));
    assert_eq!(r.state.shapes.parent(shape::DICTIONARY), shape::ShapeId(0));
    assert_eq!(
        r.state.shapes.parent(shape::ShapeId(999)),
        shape::ShapeId(0)
    );
    assert_ne!(r.state.shapes.parent(shape), shape::ShapeId(0));
}

#[test]
fn seeded_host_buffer_copy_fuel_and_retry() {
    let mut r = realm();
    let original: HostBuffer = vec![42; 9000].into();
    let buf = r.buffer(original.clone(), true).unwrap();
    r.remaining = 8193;
    assert!(matches!(
        r.writable_buffer(buf),
        Err(Failure::Limit(LimitKind::Fuel))
    ));
    assert_eq!(r.state.heap.copy_cost(buf), Ok(9000));
    assert_eq!(r.buffer_bytes(buf).unwrap()[0], 42);
    r.remaining = 9000;
    r.writable_buffer(buf).unwrap()[0] = 17;
    assert_eq!(r.remaining, 0);
    assert_eq!(r.state.heap.copy_cost(buf), Ok(0));
    r.writable_buffer(buf).unwrap()[0] = 23;
    assert_eq!(r.buffer_bytes(buf).unwrap()[0], 23);
    assert_eq!(original[0], 42);
}

#[test]
fn seeded_deep_shape_encode() {
    let mut s = Shape::Unit;
    for _ in 0..64 {
        s = Shape::Option(Box::new(s))
    }
    let mut r = realm();
    let promise = r.promise().unwrap();
    r.state.calls.insert(CallId(1), (promise, s.clone()));
    r.state.next_call = 2;
    assert!(Realm::from_checkpoint(&image(&r), Default::default()).is_ok());
    r.state
        .calls
        .insert(CallId(1), (promise, Shape::List(Box::new(s))));
    assert!(matches!(r.snapshot(),Err(e) if e.code=="InvalidEncoding"));
}
#[test]
fn seeded_closure_and_cleanup_indices() {
    let mut r = realm();
    for n in [-1., 0.5, 4294967296., f64::INFINITY, f64::NAN] {
        let c = r.record(K::Closure, &[V::number(n)], None).unwrap();
        assert!(Realm::from_checkpoint(&image(&r), Default::default()).is_err());
        r.state.heap.remove(c.reference().unwrap().1).unwrap();
    }
    let cb = r.record(K::Closure, &[V::int(0)], None).unwrap();
    r.state.weak.push(WeakRow {
        kind: WeakKind::Cleanup,
        batch: u64::MAX,
        owner: cb,
        key: V::UNDEFINED,
        value: V::int(1),
    });
    assert!(Realm::from_checkpoint(&image(&r), Default::default()).is_err());
}
#[test]
fn seeded_cleanup_releases_callback_and_holdings() {
    let mut r = realm();
    let cb = r.record(K::Closure, &[V::int(0)], None).unwrap();
    let hold = r.empty_object().unwrap();
    r.state.weak.push(WeakRow {
        kind: WeakKind::Cleanup,
        batch: 1,
        owner: cb,
        key: V::UNDEFINED,
        value: hold,
    });
    r.collect().unwrap();
    assert!(r.state.heap.get(hold).is_ok());
    assert_eq!(r.step_task(&mut Door).failed, None);
    assert!(r.state.weak.is_empty());
    r.collect().unwrap();
    assert!(r.state.heap.get(cb).is_err() && r.state.heap.get(hold).is_err());
}
#[test]
fn seeded_partial_record_and_invalid_handles() {
    let mut r = realm();
    let bad = V::handle(K::ArrayBuffer, u32::MAX);
    assert!(r.state.heap.buffer_mut(bad).is_err());
    assert!(r
        .state
        .heap
        .put(K::ArrayBuffer, Payload::Buffer(vec![0].into()), Some(bad))
        .is_err());
    let mut bytes = bad.bits().to_le_bytes().to_vec();
    bytes.push(1);
    let malformed = r
        .state
        .heap
        .put(K::Cell, Payload::Bytes(&bytes), None)
        .unwrap();
    r.root(malformed).unwrap();
    r.collect().unwrap();
    assert!(r.state.heap.get(malformed).is_ok());
    assert!(Realm::from_checkpoint(&image(&r), Default::default()).is_err());
    r.state.heap.committed = usize::MAX;
    assert_eq!(
        r.state
            .heap
            .put(K::ArrayBuffer, Payload::Buffer(vec![1].into()), None),
        Err(oom())
    );
}

#[test]
fn kind_predicate_requires_a_live_handle_of_the_right_kind() {
    let mut r = realm();
    let text = r.text(b"one").unwrap();
    let (_, id) = text.reference().unwrap();
    assert!(r.kind_matches(text, K::String));
    assert!(!r.kind_matches(text, K::Object));
    assert!(!r.kind_matches(V::int(1), K::String));
    assert!(!r.kind_matches(V::handle(K::Object, id), K::Object));
    r.state.heap.remove(id).unwrap();
    assert!(!r.kind_matches(text, K::String));
}

#[test]
fn packed_dispatch_preserves_literal_bits_wide_immediates_and_targets() {
    use exact_js_vm_api::bytecode::Constant;

    let mut candidate = Function::new("main", 302);
    candidate.emit(Op::LoadConst, &[300, 0]);
    candidate.emit(Op::LoadInt, &[299, (-4i32) as u32]);
    candidate.emit(Op::Add, &[301, 300, 299]);
    let jump = candidate.emit_wide(Op::JumpIfTrue, &[301, 0]);
    candidate.emit(Op::LoadInt, &[301, 42]);
    let target = candidate.emit(Op::Return, &[301]);
    candidate.code[jump as usize + 6..jump as usize + 10].copy_from_slice(&target.to_le_bytes());
    let mut artifact = BytecodeArtifact::new(vec![candidate]);
    artifact.constants.push(Constant::Number(7.25));

    let mut r = Realm::new(Default::default(), Default::default());
    r.load(Realm::verify_bytecode(&artifact.encode()).unwrap())
        .unwrap();
    let value = r.run(0, V::UNDEFINED, &[], &mut Door).unwrap();
    assert_eq!(value, V::number(3.25));
    assert_eq!(r.state.fuel, 5);
}

#[test]
fn fuel_blocks_preserve_the_first_unpaid_instruction() {
    let mut f = Function::new("main", 1);
    for i in 1..=16 {
        f.emit(Op::LoadInt, &[0, i]);
    }
    f.emit(Op::Return, &[0]);
    let code = Realm::verify_bytecode(&BytecodeArtifact::new(vec![f]).encode()).unwrap();
    for fuel in 0..=17 {
        let mut r = Realm::new(Default::default(), Default::default());
        r.load(code.clone()).unwrap();
        r.remaining = fuel;
        let result = r.run(0, V::UNDEFINED, &[], &mut Door);
        assert_eq!(r.state.fuel, fuel);
        if fuel == 17 {
            assert_eq!(result, Ok(V::int(16)));
        } else {
            assert_eq!(result, Err(Failure::Limit(LimitKind::Fuel)));
            assert_eq!(r.frames[0].pc as u64, fuel);
            assert_eq!(
                r.regs[0],
                if fuel == 0 {
                    V::UNDEFINED
                } else {
                    V::int(fuel as i32)
                }
            );
        }
    }
}

#[test]
fn a_straight_line_span_debits_once_at_two_sizes() {
    for len in [16, 128] {
        let mut f = Function::new("main", 1);
        for _ in 0..len {
            f.emit(Op::LoadInt, &[0, 1]);
        }
        f.emit(Op::Return, &[0]);
        let code = Realm::verify_bytecode(&BytecodeArtifact::new(vec![f]).encode()).unwrap();
        let mut r = Realm::new(Default::default(), Default::default());
        r.load(code).unwrap();
        let start = std::time::Instant::now();
        assert_eq!(r.run(0, V::UNDEFINED, &[], &mut Door), Ok(V::int(1)));
        println!(
            "{len} writes in {:?}, {} debit",
            start.elapsed(),
            r.block_debits
        );
        assert_eq!(r.state.fuel, len + 1);
        assert_eq!(r.block_debits, 1);
    }
}
