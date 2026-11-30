//! A suspended generator's state in an image (LLP 1189, fuel schedule 11):
//! generated generators are suspended at each of their points, and each
//! word of a generator and of its state record is changed alone to every
//! value of its kind's small range, then each two delegation words together
//! to every pair of generators. Restore must refuse every image whose words
//! no longer agree with each other and with the function's points, or whose
//! delegations do not end, by a statement of that agreement kept apart from
//! the validator's. Every image it restores must run `next`, `throw` and
//! `return`, each on its own restored realm, to an answer or a thrown value
//! within the fuel rule: the bodies have no loop, so a resumption runs each
//! generator of the image for at most one stretch of its body, walks each
//! chain a bounded number of times, pays for every step of a walk before it
//! is taken, and leaves no generator listed as delegating.
use super::*;
use exact_js_compile::compile_artifact;
use exact_js_syntax::{parse, Mode};
use exact_js_vm_api::bytecode::SUSPEND_START;

struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request")
    }
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}

/// Generator bodies, each made and advanced `n` times by `start(n)`.
const BODIES: [&str; 7] = [
    "function* subject(a, b) { const x = yield a; const y = yield x + b; return y; }",
    "function* subject(a, b) { try { yield a; } finally { yield b; } }",
    "function* subject(...rest) { yield rest.length; yield arguments.length; }",
    "function* inner() { yield 1; yield 2; } function* subject() { const r = yield* inner(); yield r; }",
    "function* inner() { try { yield 1; } finally { yield 2; } } function* middle() { yield* inner(); } function* subject() { try { yield* middle(); } finally { yield 3; } }",
    "function* a() { yield 1; yield 2; } function* b() { yield* a(); } function* c() { try { yield* b(); } catch (e) { yield e; } } function* subject() { yield* c(); yield 9; }",
    "function* leaf() { yield 1; yield 2; } function* wrap(g) { yield* g; yield 3; } const other = wrap(leaf()); other.next(); function* subject() { yield* wrap(leaf()); }",
];

/// The bodies whose generators delegate.
const DELEGATING: std::ops::Range<usize> = 3..7;

fn suspended(body: &str, advances: usize) -> Realm {
    let source = format!(
        "{body}\nlet held;\nfunction one() {{ return 1; }}\nfunction two() {{ return one(); }}\nfunction settle(run) {{ let r; try {{ r = run(); }} catch (e) {{ r = e; }} return JSON.stringify([r]) + two(); }}\nexport function start() {{ held = subject(4, 5, 6); for (let i = 0; i < {advances}; i++) held.next(i); return 'made'; }}\nexport function next() {{ return settle(() => held.next(1)); }}\nexport function fail() {{ return settle(() => held.throw(8)); }}\nexport function close() {{ return settle(() => [held.return(7), held.next(), held.next()]); }}"
    );
    let module = parse(&source, Mode::Module, &Default::default()).unwrap();
    let bytes = compile_artifact(&module).unwrap().encode();
    let mut realm = Realm::new(limits(), SessionInputs::default());
    realm.load(Realm::verify_bytecode(&bytes).unwrap()).unwrap();
    let made = realm.start_call("start", &[], &[], &Shape::String, &mut Local);
    assert!(matches!(made, CallOutcome::Settled(Ok(_))), "{made:?}");
    realm
}

/// Fuel enough for each call here many times over, so a resumption that
/// never ends is seen quickly.
fn limits() -> Limits {
    Limits {
        call_fuel: 1 << 20,
        ..Limits::default()
    }
}

fn restores(realm: &Realm) -> bool {
    restored(realm).is_some()
}

/// The image of `realm` when restore accepts it.
fn restored(realm: &Realm) -> Option<EncodedSnapshot> {
    let encoded = Realm::encode_snapshot(&realm.snapshot().ok()?);
    Realm::from_checkpoint(&encoded, limits()).ok()?;
    Some(encoded)
}

/// What `next`, `throw` and `return` spend and step on an image, each on
/// its own restored realm; an error when one does not answer (the callers
/// catch what a resumption throws, then make a call two frames deep),
/// leaves a generator listed as delegating, or takes a step unpaid.
fn resumed(image: &EncodedSnapshot) -> Result<[(u64, u64); 3], String> {
    let mut readings = [(0, 0); 3];
    for (reading, export) in readings.iter_mut().zip(["next", "fail", "close"]) {
        let mut realm = Realm::from_checkpoint(image, limits()).unwrap();
        let start = realm.state.fuel;
        #[cfg(debug_assertions)]
        realm.work_reading.set(Some(work::Reading {
            start,
            ..Default::default()
        }));
        let outcome = realm.start_call(export, &[], &[], &Shape::String, &mut Local);
        let CallOutcome::Settled(Ok(_)) = outcome else {
            return Err(format!("{export}: {outcome:?}"));
        };
        if !realm.delegating.is_empty() {
            let left = realm.delegating.len();
            return Err(format!("{export} leaves {left} delegating"));
        }
        reading.0 = realm.state.fuel - start;
        #[cfg(debug_assertions)]
        {
            let walked = realm.work_reading.get().unwrap();
            if walked.unpaid != 0 {
                return Err(format!("{export} walks {walked:?}"));
            }
            reading.1 = walked.done;
        }
    }
    Ok(readings)
}

/// The fuel rule of an accepted image: beyond what the image no word of
/// which is changed spends and steps (`unchanged`), a resumption spends at
/// most `FUEL` and steps at most `STEPS` for each generator the image
/// holds. A stretch of these bodies spends under 100, and under 1,000 when
/// a changed register makes it print a function's source or an error; a
/// walk around a cycle to the frame limit pays 4,999 for 19,996 steps.
const FUEL: u64 = 1_200;
const STEPS: u64 = 16;

fn resumes(image: &EncodedSnapshot, unchanged: &[(u64, u64); 3]) -> Result<(), String> {
    let realm = Realm::from_checkpoint(image, limits()).unwrap();
    let generators = records(&realm, K::Generator).len() as u64;
    let readings = resumed(image)?;
    for ((spent, steps), (fuel, walked)) in readings.into_iter().zip(unchanged) {
        if spent > fuel + FUEL * generators || steps > walked + STEPS * generators {
            return Err(format!(
                "a resumption spends {spent} in {steps} steps, unchanged {fuel} in {walked}"
            ));
        }
    }
    Ok(())
}

fn records(realm: &Realm, kind: K) -> Vec<V> {
    (0..realm.state.heap.entries.len() as u32)
        .filter(|&id| realm.state.heap.entry_for(id, kind).is_some())
        .map(|id| V::handle(kind, id))
        .collect()
}

fn words(realm: &Realm, record: V) -> Vec<V> {
    realm.state.heap.words(record).unwrap().collect()
}

/// Whether a state record's words agree: a closure of a function with
/// suspension points, a point of it, the argument count its length holds,
/// the register its point writes (none at a start, and only there), and at
/// a delegation point a generator to delegate to.
fn record_agrees(realm: &Realm, record: V) -> bool {
    let words = words(realm, record);
    let program = realm.program_ref().unwrap();
    let Some(function) = realm
        .kind_matches(words[0], K::Closure)
        .then(|| realm.function(words[0]).ok())
        .flatten()
    else {
        return false;
    };
    let body = &program.functions[function as usize];
    let Some(argc) = Realm::index(words[2]) else {
        return false;
    };
    let kept = if body.preserve_args { argc } else { 0 };
    // A function without points suspends whole, as an async generator's
    // does under every schedule: an instruction of it, its registers, and
    // one of them or none to write.
    if body.resume.is_empty() {
        return Realm::index(words[1]).is_some_and(|pc| pc < body.code.len())
            && words.len() == 4 + body.registers as usize + kept
            && (words[3] == V::UNDEFINED
                || Realm::index(words[3]).is_some_and(|d| d < body.registers as usize))
            && delegations_end(realm);
    }
    let Some(point) = Realm::index(words[1]).and_then(|index| body.resume.get(index)) else {
        return false;
    };
    let start = body.unpack(body.code[point.pc as usize - 1].word).args[4] == SUSPEND_START;
    let written = if start {
        V::UNDEFINED
    } else {
        V::int(point.dest as i32)
    };
    words.len() == 4 + body.slots as usize + kept
        && words[3] == written
        && point
            .delegate
            .is_none_or(|slot| realm.kind_matches(words[4 + slot as usize], K::Generator))
        && delegations_end(realm)
}

/// Whether every generator's delegations end: followed from each, they
/// reach a generator that delegates to none within as many steps as the
/// realm has generators.
fn delegations_end(realm: &Realm) -> bool {
    let generators = records(realm, K::Generator);
    generators.iter().all(|&from| {
        let mut at = from;
        for _ in 0..generators.len() {
            match delegation(realm, at) {
                Some((record, word)) => at = words(realm, record)[word],
                None => return true,
            }
        }
        false
    })
}

/// Whether a generator's words agree: parked with a state record, or done
/// with none, and an object for its prototype.
fn generator_agrees(realm: &Realm, generator: V) -> bool {
    let words = words(realm, generator);
    let state = if words[0] == V::int(0) {
        realm.kind_matches(words[1], K::Suspended)
    } else {
        words[0] == V::int(2) && words[1] == V::UNDEFINED
    };
    words.len() == 3 && state && words[2].is_object()
}

/// The values a word is changed to: none, each small integer, a fraction,
/// and a record of each kind a word of these records can hold.
fn range(realm: &mut Realm) -> Vec<V> {
    let mut values = vec![V::UNDEFINED, V::number(0.5), V::int(-1)];
    values.extend((0..12).map(V::int));
    for kind in [K::Closure, K::Suspended, K::Generator, K::Object] {
        values.extend(records(realm, kind).into_iter().take(6));
    }
    values
}

/// The findings of one body: its images, those refused, and each image
/// restored though its words disagree or resumed outside the fuel rule.
fn single_words(body: &str) -> (usize, usize, Vec<String>) {
    let (mut findings, mut images, mut refused) = (Vec::new(), 0, 0);
    for advances in 0..4 {
        let mut realm = suspended(body, advances);
        let unchanged = resumed(&restored(&realm).expect(body)).expect(body);
        let values = range(&mut realm);
        for (kind, agrees) in [
            (K::Suspended, record_agrees as fn(&Realm, V) -> bool),
            (K::Generator, generator_agrees),
        ] {
            for record in records(&realm, kind) {
                assert!(agrees(&realm, record), "{body} advanced {advances}");
                let original = words(&realm, record);
                for (at, &was) in original.iter().enumerate() {
                    for &value in values.iter().filter(|&&value| value != was) {
                        realm.state.heap.set_word(record, at, value).unwrap();
                        let (accepted, agreed) = (restored(&realm), agrees(&realm, record));
                        realm.state.heap.set_word(record, at, was).unwrap();
                        images += 1;
                        refused += usize::from(accepted.is_none());
                        let resumed = match accepted {
                            Some(_) if !agreed => Err("it is restored".to_owned()),
                            Some(image) => resumes(&image, &unchanged),
                            None => Ok(()),
                        };
                        if let Err(why) = resumed {
                            findings.push(format!(
                                "{kind:?} word {at}: {was:?} to {value:?}: {why}; advanced {advances}: {body}"
                            ));
                        }
                    }
                }
            }
        }
    }
    (images, refused, findings)
}

#[test]
fn restore_refuses_each_suspended_word_that_disagrees() {
    let (mut findings, mut images, mut refused) = (Vec::new(), 0, 0);
    std::thread::scope(|scope| {
        let bodies: Vec<_> = BODIES
            .iter()
            .map(|body| scope.spawn(move || single_words(body)))
            .collect();
        for body in bodies {
            let (of, held, found) = body.join().unwrap();
            images += of;
            refused += held;
            findings.extend(found);
        }
    });
    println!(
        "{images} images, {refused} refused, {} findings",
        findings.len()
    );
    assert!(refused > 0 && images > 1000);
    assert!(
        findings.is_empty(),
        "{} of {images} images:\n{}",
        findings.len(),
        findings.join("\n")
    );
}

/// A generator whose prototype is itself: a property read of it would walk
/// that chain until the call's fuel is spent.
#[test]
fn a_generator_that_is_its_own_prototype_is_refused() {
    let mut realm = suspended(BODIES[0], 1);
    let generator = records(&realm, K::Generator)[0];
    realm.state.heap.set_word(generator, 2, generator).unwrap();
    assert!(!restores(&realm));
}

/// A yield inside `try` marked as a start: its `return` would skip the
/// finalizer.
#[test]
fn a_suspended_yield_marked_as_a_start_is_refused() {
    let mut realm = suspended(BODIES[1], 1);
    let record = records(&realm, K::Suspended)[0];
    assert_ne!(words(&realm, record)[3], V::UNDEFINED);
    realm.state.heap.set_word(record, 3, V::UNDEFINED).unwrap();
    assert!(!restores(&realm));
}

/// The record word holding the generator `generator` delegates to, when it
/// is parked at a delegation point: its state record and the word's index.
fn delegation(realm: &Realm, generator: V) -> Option<(V, usize)> {
    if !realm.kind_matches(generator, K::Generator) {
        return None;
    }
    let record = words(realm, generator)[1];
    if !realm.kind_matches(record, K::Suspended) {
        return None;
    }
    let state = words(realm, record);
    if !realm.kind_matches(state[0], K::Closure) {
        return None;
    }
    let body = &realm.program_ref().unwrap().functions[realm.function(state[0]).ok()? as usize];
    let at = 4 + body.resume.get(Realm::index(state[1])?)?.delegate? as usize;
    (at < state.len()).then_some((record, at))
}

/// The generators parked at a delegation point, outermost first.
fn delegators(realm: &Realm) -> Vec<(V, V, usize)> {
    let mut found: Vec<(V, V, usize)> = records(realm, K::Generator)
        .into_iter()
        .filter_map(|g| delegation(realm, g).map(|(record, at)| (g, record, at)))
        .collect();
    // The one no other delegates to is outermost.
    let inner: Vec<V> = found
        .iter()
        .map(|&(_, record, at)| words(realm, record)[at])
        .collect();
    found.sort_by_key(|(g, ..)| inner.contains(g));
    found
}

/// A generator that delegates to itself, and two that delegate to each
/// other: resuming either would walk the cycle to the frame limit.
#[test]
fn a_delegation_cycle_is_refused() {
    let mut alone = suspended(BODIES[3], 1);
    let (generator, record, at) = delegators(&alone)[0];
    alone.state.heap.set_word(record, at, generator).unwrap();
    assert!(!restores(&alone), "a generator delegating to itself");

    let mut pair = suspended(BODIES[4], 1);
    let chain = delegators(&pair);
    assert_eq!(chain.len(), 2);
    let (outer, _, _) = chain[0];
    let (_, record, at) = chain[1];
    pair.state.heap.set_word(record, at, outer).unwrap();
    assert!(!restores(&pair), "two generators delegating to each other");
}

/// Each two delegation words of an image changed together to every pair of
/// the realm's generators: a cycle through two generators, which no change
/// of one word makes, is among them.
#[test]
fn restore_refuses_each_pair_of_delegations_that_does_not_end() {
    let (mut findings, mut images, mut refused, mut cycles) = (Vec::new(), 0, 0, 0);
    for body in &BODIES[DELEGATING] {
        for advances in 0..4 {
            let mut realm = suspended(body, advances);
            let unchanged = resumed(&restored(&realm).expect(body)).expect(body);
            let generators = records(&realm, K::Generator);
            let slots: Vec<(V, usize)> = delegators(&realm)
                .into_iter()
                .map(|(_, record, at)| (record, at))
                .collect();
            for (i, &(first, first_at)) in slots.iter().enumerate() {
                for &(second, second_at) in &slots[i + 1..] {
                    let was = (
                        words(&realm, first)[first_at],
                        words(&realm, second)[second_at],
                    );
                    for &a in &generators {
                        for &b in &generators {
                            realm.state.heap.set_word(first, first_at, a).unwrap();
                            realm.state.heap.set_word(second, second_at, b).unwrap();
                            let (accepted, ends) = (restored(&realm), delegations_end(&realm));
                            realm.state.heap.set_word(first, first_at, was.0).unwrap();
                            realm.state.heap.set_word(second, second_at, was.1).unwrap();
                            images += 1;
                            refused += usize::from(accepted.is_none());
                            cycles += usize::from(!ends);
                            let resumed = match accepted {
                                Some(_) if !ends => Err("it is restored".to_owned()),
                                Some(image) => resumes(&image, &unchanged),
                                None if ends => Err("it is refused".to_owned()),
                                None => Ok(()),
                            };
                            if let Err(why) = resumed {
                                findings.push(format!(
                                    "delegations to {a:?} and {b:?}: {why}; advanced {advances}: {body}"
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    println!(
        "{images} images, {refused} refused, {cycles} with a cycle, {} findings",
        findings.len()
    );
    assert!(cycles > 0 && refused == cycles && images > 100);
    assert!(
        findings.is_empty(),
        "{} of {images} images:\n{}",
        findings.len(),
        findings.join("\n")
    );
}

/// A realm whose `start` has run: `source` holds the module's own lines.
fn started(source: &str) -> Realm {
    let module = parse(source, Mode::Module, &Default::default()).unwrap();
    let bytes = compile_artifact(&module).unwrap().encode();
    let mut realm = Realm::new(limits(), SessionInputs::default());
    realm.load(Realm::verify_bytecode(&bytes).unwrap()).unwrap();
    let made = realm.start_call("start", &[], &[], &Shape::String, &mut Local);
    assert!(matches!(made, CallOutcome::Settled(Ok(_))), "{made:?}");
    realm
}

/// The records of `kind` whose prototype is their kind's own: those with
/// no attribute row naming another.
fn defaulted(realm: &Realm, kind: K) -> Vec<V> {
    records(realm, kind)
        .into_iter()
        .filter(|v| {
            let id = v.reference().unwrap().1;
            let row = realm.state.attributes.get(&id);
            row.is_none_or(|row| row.prototype.is_none())
        })
        .collect()
}

/// Each kind's own prototype made to inherit from a generator, then the
/// generator's prototype word changed to a value of the kind: the chain
/// from the generator returns to it through the kind's prototype, not
/// through `Object.prototype`, and a property read of it would never end.
#[test]
fn a_cycle_through_the_prototype_of_any_kind_is_refused() {
    for (make, kind) in [
        ("[]", K::Array),
        ("new Map()", K::Map),
        ("new Set()", K::Set),
        ("new Date(0)", K::Date),
        ("Promise.resolve(1)", K::Promise),
        ("new WeakMap()", K::WeakMap),
        ("new WeakSet()", K::WeakSet),
        ("[1].values()", K::Iterator),
        ("Object(1)", K::PrimitiveBox),
        ("Object(true)", K::PrimitiveBox),
        ("Object('s')", K::PrimitiveBox),
        ("Object(Symbol.iterator)", K::PrimitiveBox),
    ] {
        let mut realm = started(&format!(
            "function* subject() {{ yield 1; }}\nlet held, one;\nexport function start() {{ held = subject(); held.next(); one = {make}; Object.setPrototypeOf(Object.getPrototypeOf(one), held); return 'made'; }}"
        ));
        assert!(restores(&realm), "{make}");
        let generator = records(&realm, K::Generator)[0];
        let values = defaulted(&realm, kind);
        assert!(!values.is_empty(), "{make}");
        for value in values {
            realm.state.heap.set_word(generator, 2, value).unwrap();
            assert!(
                !restores(&realm),
                "{make}: a generator inheriting from {kind:?}"
            );
        }
    }
}

/// Instances that inherit from each other, and one from itself: an
/// instance's prototype is a word of its record, with no attribute row.
#[test]
fn a_cycle_of_instances_is_refused() {
    let source = "class C {}\nlet a, b;\nexport function start() { a = new C(); b = new C(); return 'made'; }";
    let mut realm = started(source);
    assert!(restores(&realm));
    let instances = records(&realm, K::Instance);
    // The class's prototype is an instance too; `a` and `b` are made last.
    let (a, b) = (
        instances[instances.len() - 2],
        instances[instances.len() - 1],
    );
    assert_eq!(words(&realm, a)[1], words(&realm, b)[1]);
    let was = words(&realm, a)[1];
    realm.state.heap.set_word(a, 1, a).unwrap();
    assert!(!restores(&realm), "an instance that is its own prototype");
    realm.state.heap.set_word(a, 1, b).unwrap();
    assert!(restores(&realm), "an instance inheriting from another");
    realm.state.heap.set_word(b, 1, a).unwrap();
    assert!(
        !restores(&realm),
        "two instances inheriting from each other"
    );
    realm.state.heap.set_word(b, 1, was).unwrap();
}

/// An array buffer, shared or not, whose prototype the realm keeps by a
/// kind of its own: this crate's tests link no typed arrays, so the buffer
/// is put in the heap and a prototype named for its kind.
#[test]
fn a_cycle_through_a_buffer_prototype_is_refused() {
    for shared in [false, true] {
        let mut realm = started(
            "function* subject() { yield 1; }\nlet held, one;\nexport function start() { held = subject(); held.next(); one = {}; Object.setPrototypeOf(one, held); return 'made'; }",
        );
        let generator = records(&realm, K::Generator)[0];
        let prototype = records(&realm, K::Object)
            .into_iter()
            .find(|v| {
                let row = realm.state.attributes.get(&v.reference().unwrap().1);
                row.is_some_and(|row| row.prototype == Some(generator))
            })
            .unwrap();
        let buffer = realm
            .state
            .heap
            .put(
                K::ArrayBuffer,
                heap::Payload::Buffer(vec![0; 8].into()),
                None,
            )
            .unwrap();
        let id = buffer.reference().unwrap().1;
        realm.state.heap.bounds.entry(id).or_default().shared = shared;
        realm.kept.push(buffer);
        let element = if shared { typed::SHARED_BUFFER_ID } else { 0 };
        let key = intrinsics::PROTOTYPE | intrinsics::TYPED | u32::from(element);
        realm.state.intrinsics.insert(key, prototype);
        assert!(restores(&realm), "shared {shared}");
        realm.state.heap.set_word(generator, 2, buffer).unwrap();
        assert!(
            !restores(&realm),
            "a generator inheriting from a buffer, shared {shared}"
        );
    }
}
