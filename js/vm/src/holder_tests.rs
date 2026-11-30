//! A snapshot or fork pays at admission for what it holds: no write in a
//! later turn copies a block it shares, and its clone of every table is
//! within the holder's reservation.
use super::*;

struct NoHost;
impl Host for NoHost {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request");
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host request");
    }
}

fn realm() -> Realm {
    use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op};
    let mut f = Function::new("noop", 1);
    f.emit(Op::Return, &[0]);
    let p = BytecodeArtifact::new(vec![f]);
    let mut r = Realm::new(Default::default(), Default::default());
    r.load(Realm::verify_bytecode(&p.encode()).unwrap())
        .unwrap();
    r
}

#[test]
fn seeded_a_held_snapshot_shares_no_block_a_live_write_would_copy() {
    let mut r = realm();
    let buffer = r.allocate_buffer(1 << 16).unwrap();
    r.kept.push(buffer);
    r.sync_aux_charge();
    let live = r.state.heap.bytes(buffer).unwrap().as_ptr();
    let snapshot = r.snapshot().unwrap();
    assert_ne!(
        snapshot.block(buffer),
        live,
        "the snapshot holds its own copy"
    );
    // The first live write after admission writes in place and costs no
    // copy fuel.
    assert_eq!(r.state.heap.copy_cost(buffer), Ok(0));
    r.writable_buffer(buffer).unwrap()[0] = 1;
    assert_eq!(r.state.heap.bytes(buffer).unwrap().as_ptr(), live);
    // A fork owns its blocks too, apart from the snapshot's.
    let mut fork = Realm::fork(&snapshot).unwrap();
    let forked = fork.state.heap.bytes(buffer).unwrap().as_ptr();
    assert_ne!(forked, snapshot.block(buffer));
    fork.writable_buffer(buffer).unwrap()[0] = 2;
    assert_eq!(fork.state.heap.bytes(buffer).unwrap().as_ptr(), forked);
}

#[test]
fn seeded_page_copies_are_admitted_before_a_write() {
    use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op::*};

    for stores in [1, 8] {
        let mut init = Function::new("init", 2);
        init.emit(LoadInt, &[0, 4]);
        for slot in 0..stores {
            init.emit(NewCell, &[1, 0]);
            init.emit(StoreGlobal, &[slot + 5, 1]);
        }
        init.emit(Return, &[0]);
        let mut write = Function::new("write", 2);
        write.emit(LoadInt, &[0, 8]);
        for slot in 0..stores {
            write.emit(LoadGlobal, &[1, slot + 5]);
            write.emit(StoreCell, &[1, 0]);
        }
        write.emit(Return, &[0]);
        let mut artifact = BytecodeArtifact::new(vec![init, write]);
        artifact.globals = stores + 5;
        let mut live = Realm::new(Default::default(), Default::default());
        live.load(Realm::verify_bytecode(&artifact.encode()).unwrap())
            .unwrap();
        assert_eq!(
            live.start_call("init", &[], &[], &Shape::Number, &mut NoHost),
            CallOutcome::Settled(Ok(Value::Number(4.)))
        );
        let cell = live.state.globals[5];
        let snapshot = live.snapshot().unwrap();
        let mut fork = Realm::fork(&snapshot).unwrap();
        let image = Realm::encode_snapshot(&snapshot);
        let mut restored = Realm::from_checkpoint(&image, Default::default()).unwrap();
        let mut costs = Vec::new();
        let started = std::time::Instant::now();
        for current in [&mut live, &mut fork, &mut restored] {
            let fuel = current.fuel_spent();
            let bytes = current.charged_bytes();
            let before = current.state.heap.bytes(cell).unwrap().as_ptr();
            assert_ne!(before, snapshot.block(cell), "copy at admission");
            assert_eq!(
                current.start_call("write", &[], &[], &Shape::Number, &mut NoHost),
                CallOutcome::Settled(Ok(Value::Number(8.)))
            );
            assert_eq!(current.state.heap.bytes(cell).unwrap().as_ptr(), before);
            assert_eq!(current.charged_bytes(), bytes);
            costs.push(current.fuel_spent() - fuel);
        }
        assert_eq!(costs, vec![11 + 2 * u64::from(stores); 3]);
        assert_eq!(Realm::encode_snapshot(&snapshot).digest, image.digest);
        println!("{stores} stores: {costs:?} fuel in {:?}", started.elapsed());
    }
}

#[test]
fn seeded_older_checkpoint_scratch_globals_stay_outside_intrinsics() {
    use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op::*};

    for count in [3, 5, 4096] {
        let mut write = Function::new("write", 1);
        let mut read = Function::new("read", 1);
        for slot in 2..count.min(5) {
            write.emit(LoadInt, &[0, slot]);
            write.emit(StoreGlobal, &[slot, 0]);
            read.emit(LoadGlobal, &[0, slot]);
        }
        write.emit(Return, &[0]);
        read.emit(Return, &[0]);
        let mut artifact = BytecodeArtifact::new(vec![write, read]);
        artifact.globals = count;
        let bytes = artifact.encode();
        assert!(Realm::verify_bytecode(&bytes).is_err());
        let mut live = Realm::new(Limits::default(), Default::default());
        live.load(verify::verify_checkpoint_bytecode(&bytes, verify::LINKED).unwrap())
            .unwrap();
        let call = |realm: &mut Realm, export| {
            realm.start_call(export, &[], &[], &Shape::Number, &mut NoHost)
        };
        let expected = CallOutcome::Settled(Ok(Value::Number(f64::from(count.min(5) - 1))));
        assert_eq!(call(&mut live, "write"), expected);
        let image = Realm::encode_snapshot(&live.snapshot().unwrap());
        let mut restored = Realm::from_checkpoint(&image, Limits::default()).unwrap();
        assert_eq!(
            Realm::encode_snapshot(&restored.snapshot().unwrap()).bytes,
            image.bytes
        );
        assert_eq!(call(&mut restored, "read"), expected);
        assert_eq!(restored.state.globals[2..5], [V::UNDEFINED; 3]);
    }
}

#[test]
fn seeded_repacking_every_append_exceeds_the_word_bound() {
    use exact_js_builtins_core::Operation as Op;
    for kind in [K::Array, K::Object, K::Map, K::Set] {
        for count in [16, 128, 1024] {
            let run = |repack| {
                let mut r = realm();
                let obj = match kind {
                    K::Array => r.record(kind, &[], None),
                    K::Object => r.record(kind, &[V::number(f64::from(shape::DICTIONARY.0))], None),
                    K::Map => r.collection_new(Op::NewMap, V::UNDEFINED, &mut NoHost),
                    _ => r.collection_new(Op::NewSet, V::UNDEFINED, &mut NoHost),
                }
                .unwrap();
                r.root(obj).unwrap();
                let before = r.state.heap.words_published;
                let start = std::time::Instant::now();
                for i in 0..count {
                    let value = V::int(i);
                    match kind {
                        K::Array => r.array_set(obj, i as usize, value),
                        K::Object => {
                            let key = r.text(i.to_string().as_bytes()).unwrap();
                            r.append_words(obj, 0, &[key, value])
                        }
                        _ => r.insert_row(obj, value, value),
                    }
                    .unwrap();
                    if repack {
                        let words = r.state.heap.words(obj).unwrap().collect::<Vec<_>>();
                        r.record(kind, &words, Some(obj)).unwrap();
                    }
                }
                (r.state.heap.words_published - before, start.elapsed())
            };
            let bound = 40 * count as usize;
            let (words, elapsed) = run(false);
            assert!(words <= bound, "{kind:?} {count}: {words} > {bound}");
            if count == 128 {
                let (seed, _) = run(true);
                assert!(
                    seed > bound,
                    "{kind:?} seed repacked {seed} words within {bound}"
                );
            }
            println!("{kind:?}, {count}: {words} published words in {elapsed:?}");
        }
    }
}

#[test]
fn seeded_admission_charges_the_tables_a_snapshot_clones() {
    let admitted = |buffers: usize| {
        let mut r = realm();
        for _ in 0..buffers {
            r.share_buffer(std::sync::Arc::from([])).unwrap();
        }
        let snapshot = r.snapshot().unwrap();
        snapshot.holder_bytes()
    };
    let (none, many) = (admitted(0), admitted(4096));
    // Each empty host buffer adds a handle entry and a host root.
    assert!(
        many >= none + 4096 * 72,
        "admitted {none} then {many} bytes"
    );
}
