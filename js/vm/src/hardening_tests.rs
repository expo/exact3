use super::*;

#[test]
fn seeded_numeric_indices_require_a_round_trip_through_u32() {
    let values = [
        (f64::NEG_INFINITY, None),
        (-1., None),
        (-0., Some(0)),
        (0., Some(0)),
        (1., Some(1)),
        (1_f64.next_up(), None),
        (f64::from(u32::MAX), Some(u32::MAX as usize)),
        (f64::from(u32::MAX).next_up(), None),
        (f64::INFINITY, None),
        (f64::NAN, None),
    ];
    for (number, expected) in values {
        assert_eq!(Realm::index(V::number(number)), expected, "{number:?}");
    }
    let unguarded = |number: f64| Some(number as u32 as usize);
    assert!(values
        .into_iter()
        .any(|(number, expected)| unguarded(number) != expected));
    assert_eq!(Realm::index(V::UNDEFINED), None);
    assert_eq!(Realm::index(V::int(3)), Some(3));
}
use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op};
struct Door;
impl Host for Door {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected post")
    }

    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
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
/// A realm whose program declares `slots` globals, all undefined.
fn realm_with_globals(slots: u32) -> Realm {
    let mut f = Function::new("noop", 1);
    f.emit(Op::Return, &[0]);
    let mut artifact = BytecodeArtifact::new(vec![f]);
    artifact.globals = slots;
    let mut r = Realm::new(Default::default(), Default::default());
    r.load(Realm::verify_bytecode(&artifact.encode()).unwrap())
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
    r.load(Realm::verify_bytecode(&artifact.encode()).unwrap())
        .unwrap();
    r.remaining = 1 << 20;
    let error = V::builtin("errors", b"Error").unwrap();
    let type_error = V::builtin("errors", b"TypeError").unwrap();
    for (slot, identity) in [error, type_error].into_iter().enumerate() {
        r.state.globals[slot] = r.error_class(identity).unwrap();
    }
    for identity in [error, type_error] {
        r.state
            .intrinsics
            .remove(&u32::from(identity.core_id().unwrap()));
    }
    r.roots.clear();
    let mut bytes = image(&r).bytes;
    bytes[4..8].copy_from_slice(&7u32.to_le_bytes());
    bytes.truncate(bytes.len() - 4);
    let saved = EncodedSnapshot {
        digest: Sha256::digest(&bytes).into(),
        bytes,
    };
    let mut restored = Realm::from_checkpoint(&saved, Default::default()).unwrap();
    restored.remaining = 1 << 20;
    let original = restored.state.globals[1];
    assert_eq!(restored.error_class(type_error).unwrap(), original);
}
#[test]
fn seeded_middle_delete_repackages_and_keeps_descriptors() {
    let mut r = realm();
    let obj = r.empty_object().unwrap();
    r.root(obj).unwrap();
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

#[test]
fn array_index_search_reads_array_like_receivers() {
    use exact_js_builtins_core::Operation as Op;

    let mut r = realm();
    let object = r.empty_object().unwrap();
    r.root(object).unwrap();
    r.named(object, b"length", V::int(4)).unwrap();
    r.named(object, b"0", V::int(9)).unwrap();
    r.named(object, b"3", V::int(9)).unwrap();
    for (method, arguments, expected) in [
        (Op::LastIndexOf, vec![V::int(9)], 3),
        (Op::LastIndexOf, vec![V::int(9), V::UNDEFINED], 0),
        (Op::IndexOf, vec![V::int(9), V::int(1)], 3),
        (Op::IndexOf, vec![V::UNDEFINED], -1),
    ] {
        assert_eq!(
            r.array_method(method, object, &arguments, &mut Door)
                .unwrap()
                .as_number(),
            Some(f64::from(expected))
        );
    }
}

#[test]
fn seeded_array_search_visits_each_dense_index_once() {
    use exact_js_builtins_core::Operation as Op;

    for length in [16, 128] {
        // `scale` 0 is the seeded implementation whose debits are removed.
        let measure = |scale| {
            let mut r = realm();
            let array = r.record(K::Array, &vec![V::int(1); length], None).unwrap();
            r.root(array).unwrap();
            let start = std::time::Instant::now();
            r.debit_scale = scale;
            let fuel = r.state.fuel;
            {
                assert_eq!(
                    r.array_method(Op::LastIndexOf, array, &[V::int(2)], &mut Door),
                    Ok(V::int(-1))
                );
            }
            let visits = r.state.fuel - fuel;
            println!(
                "lastIndexOf length={length} visits={visits} elapsed={:?}",
                start.elapsed()
            );
            visits
        };
        let within_bound = |visits| visits == length as u64;
        assert!(within_bound(measure(1)));
        assert!(!within_bound(measure(0)));
    }
}

#[test]
fn seeded_to_spliced_copies_each_published_word_once() {
    for length in [16, 128] {
        // `scale` 0 is the seeded implementation whose debits are removed.
        let measure = |scale| {
            let mut r = realm();
            let array = r.record(K::Array, &vec![V::int(4); length], None).unwrap();
            r.root(array).unwrap();
            let builtin = V::builtin("array", b"toSpliced").expect("array method");
            let start = std::time::Instant::now();
            r.debit_scale = scale;
            let fuel = r.state.fuel;
            {
                let answer = r
                    .callback(
                        builtin,
                        array,
                        &[V::int(1), V::int(2), V::int(5)],
                        &mut Door,
                    )
                    .unwrap();
                assert_eq!(r.array_length(answer), Ok(length - 1));
                assert_eq!(r.array_element(answer, 1), Ok(V::int(5)));
                assert_eq!(r.array_length(array), Ok(length));
                assert_eq!(r.array_element(array, 1), Ok(V::int(4)));
            }
            let count = r.state.fuel - fuel;
            println!(
                "toSpliced length={length} counted={count} elapsed={:?}",
                start.elapsed()
            );
            count
        };
        let within_bound = |count| count == (3 + (length - 2) + (length - 1)) as u64;
        assert!(within_bound(measure(1)));
        assert!(!within_bound(measure(0)));
    }
}

#[test]
fn seeded_string_parts_cost_one_pass() {
    for length in [16, 128] {
        // `scale` 0 is the seeded implementation whose debits are removed.
        let measure = |scale, raw| {
            let mut r = realm();
            let letter = r.text(b"a").unwrap();
            r.root(letter).unwrap();
            let (builtin, receiver, args, answer_len) = if raw {
                let template = r.empty_object().unwrap();
                r.root(template).unwrap();
                let segments = r.record(K::Array, &vec![letter; length], None).unwrap();
                r.named(template, b"raw", segments).unwrap();
                let mut args = vec![letter; length];
                args[0] = template;
                (
                    V::builtin("String", b"raw").unwrap(),
                    V::UNDEFINED,
                    args,
                    2 * length - 1,
                )
            } else {
                (
                    V::builtin("string", b"concat").unwrap(),
                    letter,
                    vec![letter; length],
                    length + 1,
                )
            };
            let start = std::time::Instant::now();
            r.debit_scale = scale;
            let fuel = r.state.fuel;
            {
                let result = r.callback(builtin, receiver, &args, &mut Door).unwrap();
                assert_eq!(r.state.heap.bytes(result).unwrap(), vec![b'a'; answer_len]);
            }
            let work = r.state.fuel - fuel;
            println!(
                "string parts length={length} raw={raw} work={work} elapsed={:?}",
                start.elapsed()
            );
            work
        };
        for (raw, expected) in [
            (false, length + 4 * (length + 1)),
            (true, 2 * length + 3 * (2 * length - 1) + 2),
        ] {
            let within_bound = |work| work == expected as u64;
            assert!(within_bound(measure(1, raw)));
            assert!(!within_bound(measure(0, raw)));
        }
    }
}

#[test]
fn seeded_a_boxed_bigint_restores_from_its_checkpoint() {
    // `Object(1n)` boxes a BigInt; the checkpoint holding it must restore.
    let mut r = realm_with_globals(1);
    let limbs = [0, 0, 0, 0, 1, 0, 0, 0];
    let big = r
        .state
        .heap
        .put(K::BigInt, Payload::Bytes(&limbs), None)
        .unwrap();
    r.root(big).unwrap();
    let boxed = r.box_primitive(big).unwrap();
    r.root(boxed).unwrap();
    r.state.globals[0] = boxed;
    let encoded = image(&r);
    let restored = Realm::from_checkpoint(&encoded, Limits::default())
        .unwrap_or_else(|e| panic!("a boxed BigInt was refused at restore: {e:?}"));
    assert_eq!(image(&restored).bytes, encoded.bytes);
}

#[test]
fn seeded_a_class_whose_parent_chain_is_a_cycle_is_refused_at_restore() {
    let mut r = realm_with_globals(2);
    let [a, b] = [0, 1].map(|_| {
        let prototype = r.instance(r.state.object_proto).unwrap();
        r.root(prototype).unwrap();
        let class = r
            .record(K::Class, &[V::UNDEFINED, V::NULL, prototype], None)
            .unwrap();
        r.root(class).unwrap();
        class
    });
    r.state.globals[..2].copy_from_slice(&[a, b]);
    let acyclic = image(&r);
    if let Err(e) = Realm::from_checkpoint(&acyclic, Limits::default()) {
        panic!("{e:?}");
    }
    r.state.heap.set_word(a, 1, b).unwrap();
    r.state.heap.set_word(b, 1, a).unwrap();
    let cyclic = image(&r);
    let refused = Realm::from_checkpoint(&cyclic, Limits::default());
    let message = refused.err().map(|e| e.message).unwrap_or_default();
    assert!(message.contains("prototype cycle"), "{message}");
}

#[test]
fn seeded_a_refused_shape_registration_publishes_no_transition() {
    let field = |name: &str| (name.to_string(), Shape::Number);
    // A duplicate found late leaves the transitions of the earlier fields
    // unpublished.
    let mut r = realm();
    let nodes = r.state.shapes.node_count();
    let late = Shape::Record(vec![field("first"), field("second"), field("first")]);
    assert!(r.register_shape(&late).is_err());
    assert_eq!(r.state.shapes.node_count(), nodes);
    // Registration with no task fuel is refused before any work.
    let mut limits = Limits::default();
    limits.task_fuel = 0;
    let mut r = Realm::new(limits, Default::default());
    let nodes = r.state.shapes.node_count();
    let layout = Shape::Record(vec![field("first"), field("second")]);
    assert!(r.register_shape(&layout).is_err());
    assert_eq!(r.state.shapes.node_count(), nodes);
}

/// From fuel schedule 7 a shape may name a symbol: the image carries it as a
/// reference, the symbol survives a collection while only the shape names it,
/// and restore refuses a shape node naming a handle that is not a live symbol.
#[test]
fn seeded_an_image_whose_shape_names_no_live_symbol_is_refused() {
    use sha2::{Digest, Sha256};
    let mut r = realm_with_globals(1);
    let description = r.text(b"named by a shape").unwrap();
    r.root(description).unwrap();
    let symbol = r.record(K::Symbol, &[description], None).unwrap();
    r.root(symbol).unwrap();
    let object = r.empty_object().unwrap();
    r.root(object).unwrap();
    r.store_property(object, symbol, V::int(7)).unwrap();
    assert_ne!(r.object_shape(object).unwrap(), shape::DICTIONARY);
    let slot = r.state.globals.len() - 1;
    r.state.globals[slot] = object;
    r.roots.clear();
    r.collect().unwrap();
    assert!(
        r.state.heap.get(symbol).is_ok(),
        "the shape keeps its symbol"
    );
    let good = image(&r);
    let restored = Realm::from_checkpoint(&good, Default::default()).unwrap();
    assert_eq!(
        restored.state.shapes.symbols().collect::<Vec<_>>(),
        [symbol]
    );
    let needle = symbol.bits().to_le_bytes();
    let at = good
        .bytes
        .windows(12)
        .position(|w| w[3] & 0x80 != 0 && w[4..] == needle)
        .expect("a tagged shape node");
    let other = V::handle(K::Symbol, symbol.handle_id(K::Symbol).unwrap() + 1000);
    for wrong in [description, other, V::int(3)] {
        let mut bytes = good.bytes.clone();
        bytes[at + 4..at + 12].copy_from_slice(&wrong.bits().to_le_bytes());
        let bad = EncodedSnapshot {
            digest: Sha256::digest(&bytes).into(),
            bytes,
        };
        let refusal = Realm::from_checkpoint(&bad, Default::default()).err();
        assert!(
            refusal
                .as_ref()
                .is_some_and(|r| r.message.contains("shape symbol")),
            "{wrong:?}: {refusal:?}"
        );
    }
}

/// The image as one whose program names fuel schedule 6.
fn as_schedule(image: &EncodedSnapshot, schedule: u32) -> EncodedSnapshot {
    use sha2::{Digest, Sha256};
    let mut bytes = image.bytes.clone();
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let start = if version == 21 { 20 } else { 12 };
    let len = u32::from_le_bytes(bytes[start + 32..start + 36].try_into().unwrap()) as usize;
    let code = start + 36;
    bytes[code + 8..code + 12].copy_from_slice(&schedule.to_le_bytes());
    let digest = Sha256::digest(&bytes[code..code + len]);
    bytes[start..start + 32].copy_from_slice(&digest);
    EncodedSnapshot {
        digest: Sha256::digest(&bytes).into(),
        bytes,
    }
}

/// A realm holding, through a global, an object keyed by a symbol, after
/// `names` string keys.
fn symbol_keyed(names: usize, bounded: bool) -> Realm {
    let mut r = realm_with_globals(1);
    let description = r.text(b"key").unwrap();
    r.root(description).unwrap();
    let symbol = r.record(K::Symbol, &[description], None).unwrap();
    r.root(symbol).unwrap();
    let object = r.empty_object().unwrap();
    r.root(object).unwrap();
    let mut shape = shape::ShapeId(0);
    for i in 0..names {
        shape = r.transition(shape, format!("k{i}").as_bytes()).unwrap();
    }
    let symbol_shape = if bounded {
        r.store_property(object, symbol, V::int(7)).unwrap();
        r.object_shape(object).unwrap()
    } else {
        r.transition_key(shape, shape::ShapeKey::Symbol(symbol.bits()))
            .unwrap()
    };
    assert_ne!(symbol_shape, shape::DICTIONARY);
    let slot = r.state.globals.len() - 1;
    let pair = r.record(K::Array, &[object, symbol], None).unwrap();
    r.state.globals[slot] = pair;
    r.roots.clear();
    r
}

/// Restore admits a shape node keyed by a symbol only where the schedule the
/// image names could write it: from schedule 7, under a parent of fewer than
/// 16 properties.
#[test]
fn seeded_a_symbol_shape_node_the_schedule_could_not_write_is_refused() {
    let written = image(&symbol_keyed(0, true));
    assert!(Realm::from_checkpoint(&written, Default::default()).is_ok());
    let refusal = Realm::from_checkpoint(&as_schedule(&written, 6), Default::default()).err();
    assert!(
        refusal.is_some_and(|r| r.message.contains("shape symbol")),
        "a schedule-6 image naming a symbol in a shape"
    );
    let crowded = image(&symbol_keyed(shape::SYMBOL_FIELDS, false));
    let refusal = Realm::from_checkpoint(&crowded, Default::default()).err();
    assert!(
        refusal.is_some_and(|r| r.message.contains("shape symbol")),
        "a symbol node under a parent of 16 properties"
    );
    let below = image(&symbol_keyed(shape::SYMBOL_FIELDS - 1, false));
    assert!(Realm::from_checkpoint(&below, Default::default()).is_ok());
}

/// A generated straight-line program moves and adds numeric words through
/// register zero, the last register and random interior registers. One
/// mutation per program addresses the first word beyond its window.
#[test]
fn core_trial_verified_windows() {
    let mut seed = 0x2ac1_3075_u32;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed
    };
    for width in [2, 15, 16, 17, 255, 256, 257, 4095, 4096, 4097, 65535] {
        let repetitions = if cfg!(miri) { 1 } else { 32 };
        for _ in 0..repetitions {
            let mut f = Function::new("test", width);
            let mut sum = 7.;
            f.emit(Op::LoadInt, &[0, 7]);
            for _ in 0..16 {
                let tmp = 1 + next() % (width - 1);
                let number = next() as i32;
                f.emit(Op::LoadInt, &[tmp, number as u32]);
                f.emit(Op::Add, &[width - 1, 0, tmp]);
                f.emit(Op::Move, &[0, width - 1]);
                sum += f64::from(number);
            }
            f.emit(Op::Return, &[0]);
            let mut bad = f.clone();
            bad.emit(Op::Move, &[width, 0]);
            bad.emit(Op::Return, &[0]);
            assert!(Realm::verify_bytecode(&BytecodeArtifact::new(vec![bad]).encode()).is_err());

            let p = Realm::verify_bytecode(&BytecodeArtifact::new(vec![f]).encode()).unwrap();
            let mut r = Realm::new(Default::default(), Default::default());
            r.state.program = Some(p);
            let before = r.fuel_spent();
            assert_eq!(
                r.run(0, V::UNDEFINED, &[], &mut Door).unwrap().as_number(),
                Some(sum)
            );
            assert_eq!(r.fuel_spent() - before, 50 + u64::from(width / 4096));
        }
    }
}

#[test]
fn core_trial_record_headers_follow_writes_growth_and_clone() {
    let mut h = Heap::new(1 << 20);
    for n in [0, 1, 2, 4, 15, 255, 512, 513] {
        let original = vec![V::int(-3); n];
        let array = h
            .put(K::Array, heap::Payload::Words(&original), None)
            .unwrap();
        if n == 0 {
            assert!(h.first_word(array, K::Array).is_err());
            h.extend_words(array, 0, &[V::int(-3)]).unwrap();
        }
        let old = h.clone();
        h.set_word(array, 0, V::number(-0.)).unwrap();
        assert_eq!(
            h.first_word(array, K::Array).unwrap().bits(),
            (-0_f64).to_bits()
        );
        assert_eq!(
            h.words(array).unwrap().next().unwrap().bits(),
            (-0_f64).to_bits()
        );
        assert_eq!(
            old.first_word(array, K::Array).unwrap().as_number(),
            Some(-3.)
        );
        assert!(h.record_word(array, K::Array, usize::MAX).is_err());
    }
}

#[test]
fn core_trial_reused_pages_have_only_live_addresses() {
    let mut seed = 47_u32;
    let mut h = Heap::new(1 << 24);
    let mut live = Vec::new();
    let rounds = if cfg!(miri) { 80 } else { 8000 };
    for step in 0..rounds {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let index = seed as usize % live.len().max(1);
        let n = [1, 2, 4, 6, 12, 255, 513][step % 7];
        let value = V::int(seed as i32);
        match seed % 4 {
            0 if !live.is_empty() => {
                let (obj, _, _) = live.swap_remove(index);
                h.remove(V::reference(obj).unwrap().1).unwrap();
                // remove is the sweep primitive. Finish the sweep before
                // making another allocation, as the collector does.
                for free in &mut h.free {
                    free.retain(|&(id, _)| h.pages[id as usize].is_some());
                }
            }
            1 if !live.is_empty() => {
                let (obj, ..) = live[index];
                let record = vec![value; n];
                h.put(K::Slots, heap::Payload::Words(&record), Some(obj))
                    .unwrap();
                live[index] = (obj, value, n);
            }
            _ => {
                let record = vec![value; n];
                let obj = h
                    .put(K::Slots, heap::Payload::Words(&record), None)
                    .unwrap();
                live.push((obj, value, n));
            }
        }
        if step % 29 == 0 {
            let mut other = h.clone();
            for (obj, expected, n) in live.iter().copied().take(32) {
                assert_eq!(other.record_word(obj, K::Slots, n - 1).unwrap(), expected);
                other.set_word(obj, n - 1, V::NULL).unwrap();
                assert_eq!(h.record_word(obj, K::Slots, n - 1).unwrap(), expected);
            }
            h = h.clone();
            h.unshare_mutable();
        }
    }
}
