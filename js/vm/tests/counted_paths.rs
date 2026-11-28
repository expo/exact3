//! Counted laws at the production lookup sites. Each runs a compiled program
//! through the realm and reads the development counts the VM keeps where the
//! work happens; each seed switches the production site to its general path.
#![cfg(debug_assertions)]
use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_vm::Realm;
use exact_js_vm_api::*;

struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected effect")
    }
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}

const OBJECTS: &str = "export function main(n) {
    let k = 0;
    for (let i = 0; i < n; i++) {
        const o = {};
        if (Object.getPrototypeOf(o) === Object.prototype) k += Object.keys(o).length + 1;
    }
    return k;
}";

/// Attribute-table probes made by one call of `main(size)`.
fn attribute_probes(size: usize, slow: bool) -> u64 {
    let (_, code) =
        compile_and_verify::<Realm>(OBJECTS, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(Default::default(), Default::default());
    realm.load(code).unwrap();
    if slow {
        realm.seed_slow_paths();
    }
    let n = Value::Number(size as f64);
    let call = |realm: &mut Realm| match realm.start_call(
        "main",
        &[n.clone()],
        &[Shape::Number],
        &Shape::Number,
        &mut Local,
    ) {
        CallOutcome::Settled(Ok(v)) => assert_eq!(v, Value::Number(size as f64)),
        other => panic!("{other:?}"),
    };
    call(&mut realm);
    realm.reset_counts();
    call(&mut realm);
    realm.counts().attribute_probes.get()
}

/// An ordinary object's own storage is itself and its default prototype
/// takes one attribute probe: a warm iteration that creates an object, reads
/// its prototype and lists its keys probes the table at most twice.
#[test]
fn seeded_ordinary_storage_and_prototype_probe_once_each() {
    let bound = |size: usize, probes: u64| probes <= 2 * size as u64 + 8;
    for size in [64, 512] {
        let direct = attribute_probes(size, false);
        let seeded = attribute_probes(size, true);
        eprintln!("{size} objects: {direct} attribute probes, general path {seeded}");
        assert!(bound(size, direct), "{size}: {direct} probes");
        assert!(
            !bound(size, seeded),
            "{size}: the general path must exceed the bound"
        );
    }
}

/// One call of `main(size)` on a warm realm: its development counts and time.
fn warm_counts(
    source: &str,
    size: usize,
    seed: fn(&mut Realm),
) -> (exact_js_vm::Counts, std::time::Duration) {
    let (_, code) = compile_and_verify::<Realm>(source, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(Default::default(), Default::default());
    realm.load(code).unwrap();
    seed(&mut realm);
    let n = Value::Number(size as f64);
    let mut call = |realm: &mut Realm| match realm.start_call(
        "main",
        &[n.clone()],
        &[Shape::Number],
        &Shape::Number,
        &mut Local,
    ) {
        CallOutcome::Settled(Ok(Value::Number(_))) => {}
        other => panic!("{other:?}"),
    };
    call(&mut realm);
    realm.reset_counts();
    let start = std::time::Instant::now();
    call(&mut realm);
    (realm.counts(), start.elapsed())
}

const STRINGS: &str = "export function main(n) {
    let k = 0;
    for (let i = 0; i < n; i++) {
        const s = 'alpha';
        const o = {a: i};
        o.b = 2;
        o.c = 3;
        k += (typeof s).length + Object.keys(o).length + s.length;
    }
    return k;
}";

/// Strings a warm turn makes: a string constant, a typeof answer, the keys
/// listed for Object.keys and the keys of a shaped object a property is
/// added to are made once a turn, not once an iteration. The seed makes
/// each of them at every evaluation, as fuel schedule 5 does.
#[test]
fn seeded_a_turn_makes_each_constant_and_engine_name_once() {
    // The string record kind's index in the counts (HandleKind::String).
    const STRING: usize = 2;
    for size in [64, 512] {
        let (direct, time) = warm_counts(STRINGS, size, |_| {});
        let (seeded, _) = warm_counts(STRINGS, size, Realm::seed_fresh_strings);
        let (made, general) = (
            direct.allocations[STRING].get(),
            seeded.allocations[STRING].get(),
        );
        eprintln!("{size} iterations: {made} strings in {time:?}, general path {general}");
        assert!(made <= 16, "{size}: {made} strings");
        assert!(
            general >= 4 * size as u64,
            "{size}: the general path makes {general}"
        );
    }
}

const CALLS: &str = "export function main(n) {
    const f = function (a, b, c) { return c; };
    let s = 0;
    for (let i = 0; i < n; i++) s += f(0, 0, 1);
    return s;
}";

/// Handle-table lookups an ordinary call of a closure makes: one for its
/// function index. The seed checks the closure's kind before reading it.
#[test]
fn seeded_an_ordinary_call_reads_its_closure_once() {
    for size in [64, 512] {
        let (direct, time) = warm_counts(CALLS, size, |_| {});
        let (seeded, _) = warm_counts(CALLS, size, Realm::seed_slow_paths);
        let (lookups, general) = (direct.handle_lookups.get(), seeded.handle_lookups.get());
        eprintln!("{size} calls: {lookups} handle lookups in {time:?}, general path {general}");
        assert!(lookups <= size as u64 + 32, "{size}: {lookups} lookups");
        assert!(
            general >= 2 * size as u64,
            "{size}: the general path makes {general}"
        );
    }
}

const GARBAGE: &str = "const kept = [];
for (let i = 0; i < 2000; i++) kept.push({i});
export function main(n) {
    let k = 0;
    for (let i = 0; i < n; i++) {
        const o = {a: i, b: [i, i]};
        k += o.b.length;
    }
    return k + kept.length;
}";

/// The largest charge a warm turn reaches when it makes `size` short-lived
/// objects beside 2,000 kept ones, and the charge after a collection.
fn peak_and_live(size: usize, seed: fn(&mut Realm)) -> (usize, usize) {
    let limits = Limits {
        heap_bytes: 64 << 20,
        call_fuel: 1 << 32,
        ..Default::default()
    };
    let (_, code) =
        compile_and_verify::<Realm>(GARBAGE, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(limits, Default::default());
    realm.load(code).unwrap();
    seed(&mut realm);
    let n = Value::Number(size as f64);
    let mut call = |realm: &mut Realm| match realm.start_call(
        "main",
        &[n.clone()],
        &[Shape::Number],
        &Shape::Number,
        &mut Local,
    ) {
        CallOutcome::Settled(Ok(Value::Number(_))) => {}
        other => panic!("{other:?}"),
    };
    call(&mut realm);
    call(&mut realm);
    let peak = realm.peak_breakdown().charge;
    (peak, realm.charge_after_collection())
}

/// From fuel schedule 6 the heap follows what survives: a turn making 8 or
/// 64 thousand short-lived objects peaks within four times the charge a
/// collection leaves, plus the 256 KiB floor. The seed doubles the
/// threshold instead, and the heap grows past that.
#[test]
fn seeded_the_heap_follows_live_data() {
    for size in [8_000, 64_000] {
        let (peak, live) = peak_and_live(size, |_| {});
        let (seeded, _) = peak_and_live(size, Realm::seed_limit_threshold);
        eprintln!("{size} objects: peak {peak} over {live} live, doubling {seeded}");
        assert!(
            peak <= 4 * live + (256 << 10),
            "{size}: peak {peak}, live {live}"
        );
        assert!(
            seeded > 4 * live + (256 << 10),
            "{size}: the seed peaks at {seeded}"
        );
    }
}

const REWRITES: &str = "export function main(n) {
    let c = 0;
    const read = () => c;
    let k = 0;
    for (let i = 0; i < n; i++) {
        c = i;
        const o = {};
        o.a = 1;
        o.b = 2;
        o.c = 3;
        k += o.c + read() - i;
    }
    return k;
}";

/// Records a turn puts, new or rewritten: from fuel schedule 6 storing a
/// captured variable writes its cell in place and adding a property that
/// fits its record's slot writes the shape and value in place: an
/// iteration puts its new object and moves it once, when its second field
/// outgrows the empty object's slot. The seed rewrites at every store.
#[test]
fn seeded_cells_and_growing_objects_are_written_in_place() {
    for size in [64, 512] {
        let (direct, time) = warm_counts(REWRITES, size, |_| {});
        let (seeded, _) = warm_counts(REWRITES, size, Realm::seed_rewrites);
        let total = |c: &exact_js_vm::Counts| c.allocations.iter().map(|n| n.get()).sum::<u64>();
        let (put, general) = (total(&direct), total(&seeded));
        eprintln!("{size} iterations: {put} records put in {time:?}, general path {general}");
        assert!(put <= 2 * size as u64 + 16, "{size}: {put} records");
        assert!(
            general >= 4 * size as u64,
            "{size}: the general path puts {general}"
        );
    }
}

const ARGUMENTS: &str = "class Box { constructor(v) { this.v = v; this.w = v; } }
export function main(n) {
    let k = 0;
    for (let i = 0; i < n; i++) {
        const f = function () { return arguments.length; };
        k += f(1, 2) + new Box(i).w - i;
    }
    return k;
}";

/// Function records a turn makes for arguments objects and class fields:
/// from fuel schedule 6 the arguments objects of a turn share one `values`
/// function for `@@iterator` between collections, and a field defined on a plain
/// instance is an ordinary add. The seed makes a function for each
/// arguments object and defines each field through the general path.
#[test]
fn seeded_arguments_objects_share_their_iterator_function() {
    // The built-in function record kind's index in the counts.
    const BUILTIN_FN: usize = 22;
    for size in [64, 512] {
        let (direct, time) = warm_counts(ARGUMENTS, size, |_| {});
        let (seeded, _) = warm_counts(ARGUMENTS, size, Realm::seed_rewrites);
        let (made, general) = (
            direct.allocations[BUILTIN_FN].get(),
            seeded.allocations[BUILTIN_FN].get(),
        );
        eprintln!("{size} arguments objects: {made} functions in {time:?}, general path {general}");
        let collections = direct.collections.get();
        assert!(
            made <= 1 + collections,
            "{size}: {made} functions, {collections} collections"
        );
        assert!(
            general >= size as u64,
            "{size}: the general path makes {general}"
        );
    }
}

const RESULTS: &str = "export function main(n) {
    const xs = [1, 2, 3, 4];
    let k = 0;
    for (let i = 0; i < n; i++) {
        const it = xs.values();
        k += it.next().value;
    }
    return k;
}";

/// Records a turn puts for array iterators and their results: from fuel
/// schedule 6 a `{value, done}` result is one record of its final shape,
/// so an iteration puts its iterator and one result. The seed builds each
/// result field by field, rewriting it.
#[test]
fn seeded_an_iterator_result_is_one_record() {
    for size in [64, 512] {
        let (direct, time) = warm_counts(RESULTS, size, |_| {});
        let (seeded, _) = warm_counts(RESULTS, size, Realm::seed_rewrites);
        let total = |c: &exact_js_vm::Counts| c.allocations.iter().map(|n| n.get()).sum::<u64>();
        let (put, general) = (total(&direct), total(&seeded));
        eprintln!("{size} results: {put} records put in {time:?}, general path {general}");
        assert!(put <= 2 * size as u64 + 16, "{size}: {put} records");
        assert!(
            general >= 3 * size as u64,
            "{size}: the general path puts {general}"
        );
    }
}
