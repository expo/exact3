//! Restore admission by mutation: each index word of a map or set record
//! changed in turn is refused, or the restored collection's `has`, `get`,
//! size and iteration agree.
use super::*;
use exact_js_builtins_core::Operation as Op;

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

/// Iteration yields each live key once, every yielded key is found by a
/// probe at its own row, and the size counts what iteration yields.
fn consistent(r: &mut Realm, obj: V) -> Result<(), String> {
    let mut index = 0;
    let mut seen = Vec::new();
    loop {
        let (key, next) = r.next_row(obj, index, 0).map_err(|e| format!("{e:?}"))?;
        let Some(key) = key else { break };
        let (_, slot) = r.probe(obj, key).map_err(|e| format!("{e:?}"))?;
        let slot = slot.ok_or("an iterated key is not found")?;
        let found = r.state.heap.words(obj).unwrap().nth(slot).unwrap();
        if found.bits() != key.bits() {
            return Err("a probe finds another row".into());
        }
        if seen.contains(&key.bits()) {
            return Err("a key iterates twice".into());
        }
        seen.push(key.bits());
        index = next;
    }
    let size = r.collection_size(obj).map_err(|e| format!("{e:?}"))?;
    if size != seen.len() {
        return Err(format!("size {size} with {} rows iterated", seen.len()));
    }
    Ok(())
}

#[test]
fn seeded_a_changed_collection_index_is_refused_or_consistent() {
    let mut refused = 0;
    let mut admitted = 0;
    let mut failures = Vec::new();
    for kind in [Op::NewMap, Op::NewSet] {
        let mut base = realm();
        let obj = base
            .collection_new(kind, V::UNDEFINED, &mut NoHost)
            .unwrap();
        base.kept.push(obj);
        base.sync_aux_charge();
        for i in 0..5 {
            let key = if i == 2 {
                base.text(b"two").unwrap()
            } else {
                V::int(i)
            };
            base.root(key).unwrap();
            base.insert_row(obj, key, V::int(10 + i)).unwrap();
        }
        let words = base.state.heap.words(obj).unwrap().count();
        let replacements = [
            V::UNDEFINED,
            V::HOLE,
            V::int(0),
            V::int(1),
            V::int(3),
            V::int(7),
        ];
        for at in 0..words {
            for &value in &replacements {
                let original = base.state.heap.words(obj).unwrap().nth(at).unwrap();
                if original.bits() == value.bits() {
                    continue;
                }
                base.state.heap.set_word(obj, at, value).unwrap();
                let image = Realm::encode_snapshot(&base.snapshot().unwrap());
                base.state.heap.set_word(obj, at, original).unwrap();
                match Realm::from_checkpoint(&image, Limits::default()) {
                    Err(_) => refused += 1,
                    Ok(mut restored) => {
                        admitted += 1;
                        restored.remaining = u64::MAX;
                        if let Err(e) = consistent(&mut restored, obj) {
                            failures.push(format!("{kind:?} word {at} = {value:?}: {e}"));
                        }
                    }
                }
            }
        }
        consistent(&mut base, obj).unwrap();
    }
    println!("{refused} refused, {admitted} admitted and consistent");
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(refused > 0 && admitted > 0);
}

#[test]
fn seeded_a_lifetime_of_insertions_does_not_exhaust_a_small_map() {
    let mut r = realm();
    let obj = r
        .collection_new(Op::NewMap, V::UNDEFINED, &mut NoHost)
        .unwrap();
    r.kept.push(obj);
    r.sync_aux_charge();
    // The insertion counter of an empty table that has seen 2**32 - 2
    // insertions, as `clear` leaves it.
    r.state
        .heap
        .set_word(obj, 3, V::number(f64::from(u32::MAX) - 1.))
        .unwrap();
    for i in 0..4 {
        r.insert_row(obj, V::int(i), V::int(i)).unwrap();
    }
    consistent(&mut r, obj).unwrap();
    let image = Realm::encode_snapshot(&r.snapshot().unwrap());
    let mut restored = Realm::from_checkpoint(&image, Limits::default()).unwrap();
    assert_eq!(
        Realm::encode_snapshot(&restored.snapshot().unwrap()).bytes,
        image.bytes
    );
    restored.remaining = u64::MAX;
    consistent(&mut restored, obj).unwrap();
    assert_eq!(restored.collection_size(obj).unwrap(), 4);
}

/// A dictionary object or an array changed in one word, or an array in its
/// element kind: refused, or restored to a record whose reads agree with its
/// words and which encodes back to the image it came from.
#[test]
fn seeded_a_changed_dictionary_or_array_is_refused_or_consistent() {
    let mut refused = 0;
    let mut admitted = 0;
    let mut failures = Vec::new();
    let mut base = realm();
    let dict = base
        .record(
            K::Object,
            &[V::number(f64::from(shape::DICTIONARY.0))],
            None,
        )
        .unwrap();
    base.kept.push(dict);
    base.sync_aux_charge();
    for name in [&b"a"[..], b"b", b"c"] {
        let key = base.text(name).unwrap();
        base.root(key).unwrap();
        base.append_words(dict, 0, &[key, V::int(i32::from(name[0]))])
            .unwrap();
    }
    let array = base.record(K::Array, &[], None).unwrap();
    base.kept.push(array);
    base.sync_aux_charge();
    for i in 0..4 {
        base.array_set(
            array,
            i,
            if i == 2 {
                V::number(1.5)
            } else {
                V::int(i as i32)
            },
        )
        .unwrap();
    }
    let other = base.text(b"a").unwrap();
    base.kept.push(other);
    base.sync_aux_charge();
    let replacements = [
        V::UNDEFINED,
        V::HOLE,
        V::int(0),
        V::number(2.5),
        other,
        dict,
    ];
    let mut images = Vec::new();
    for obj in [dict, array] {
        let words = base.state.heap.words(obj).unwrap().count();
        for at in 0..words {
            for &value in &replacements {
                let original = base.state.heap.words(obj).unwrap().nth(at).unwrap();
                if original.bits() == value.bits() {
                    continue;
                }
                base.state.heap.set_word(obj, at, value).unwrap();
                let kind = base.state.heap.entry_mut(obj).unwrap().elements;
                images.push((
                    obj,
                    format!("word {at} = {value:?}"),
                    Realm::encode_snapshot(&base.snapshot().unwrap()),
                ));
                base.state.heap.set_word(obj, at, original).unwrap();
                base.state.heap.entry_mut(obj).unwrap().elements = kind;
            }
        }
    }
    let kinds = [
        ElementKind::PackedInt,
        ElementKind::PackedDouble,
        ElementKind::PackedValue,
        ElementKind::Holey,
        ElementKind::Dictionary,
    ];
    for kind in kinds {
        let original = base.state.heap.entry_mut(array).unwrap().elements;
        base.state.heap.entry_mut(array).unwrap().elements = kind;
        images.push((
            array,
            format!("element kind {kind:?}"),
            Realm::encode_snapshot(&base.snapshot().unwrap()),
        ));
        base.state.heap.entry_mut(array).unwrap().elements = original;
    }
    for (obj, change, image) in images {
        match Realm::from_checkpoint(&image, Limits::default()) {
            Err(_) => refused += 1,
            Ok(mut restored) => {
                admitted += 1;
                restored.remaining = u64::MAX;
                let again = Realm::encode_snapshot(&restored.snapshot().unwrap());
                let agree = if obj == array {
                    let words: Vec<V> = restored.state.heap.words(obj).unwrap().collect();
                    restored.state.heap.get(obj).unwrap().elements == ElementKind::Dictionary
                        || words.iter().enumerate().all(|(i, &w)| {
                            restored.element(obj, i).unwrap() == (w != V::HOLE).then_some(w)
                        })
                } else {
                    let words: Vec<V> = restored.state.heap.words(obj).unwrap().skip(1).collect();
                    words.chunks(2).all(|pair| {
                        let name = restored.state.heap.bytes(pair[0]).map(<[u8]>::to_vec);
                        name.is_ok_and(|name| {
                            restored.lookup(obj, seam::Key::Name(&name)).unwrap() == Some(pair[1])
                        })
                    })
                };
                if again.bytes != image.bytes || !agree {
                    failures.push(change);
                }
            }
        }
    }
    println!("{refused} refused, {admitted} admitted and consistent");
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(refused > 0 && admitted > 0);
}
