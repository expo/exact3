//! Counted laws at the production lookup sites. Each runs a compiled program
//! through the realm and reads the development counts the VM keeps where the
//! work happens; each seed switches the production site to its general path.
#![cfg(debug_assertions)]
use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_vm::{Counts, Realm, Seed};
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

/// One call of `main(size)` on a warm realm: its development counts and time.
fn warm_counts(source: &str, size: usize, seed: Option<Seed>) -> (Counts, std::time::Duration) {
    let (counts, time, _) = warm_call(source, size, seed);
    (counts, time)
}

/// One call of `main(size)` on a warm realm: its development counts, its
/// time and its answer.
fn warm_call(source: &str, size: usize, seed: Option<Seed>) -> (Counts, std::time::Duration, f64) {
    warm_call_seeded(source, size, seed.as_slice())
}

/// The same under several seeds.
fn warm_call_seeded(
    source: &str,
    size: usize,
    seeds: &[Seed],
) -> (Counts, std::time::Duration, f64) {
    let limits = Limits {
        call_fuel: 1 << 32,
        ..Default::default()
    };
    let (_, code) = compile_and_verify::<Realm>(source, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(limits, Default::default());
    realm.load(code).unwrap();
    for &seed in seeds {
        realm.seed(seed);
    }
    let n = Value::Number(size as f64);
    let call = |realm: &mut Realm| match realm.start_call(
        "main",
        &[n.clone()],
        &[Shape::Number],
        &Shape::Number,
        &mut Local,
    ) {
        CallOutcome::Settled(Ok(Value::Number(answer))) => answer,
        other => panic!("{other:?}"),
    };
    call(&mut realm);
    realm.reset_counts();
    let start = std::time::Instant::now();
    let answer = call(&mut realm);
    (realm.counts(), start.elapsed(), answer)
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

const CALLS: &str = "export function main(n) {
    const f = function (a, b, c) { return c; };
    let s = 0;
    for (let i = 0; i < n; i++) s += f(0, 0, 1);
    return s;
}";

const SPAN: &str = "let sink = 0;
export function main(n) {
    let c = 5000;
    const o = {};
    const run = () => {
        let s = 0;
        let odd = 0;
        for (let i = 0; i < n; i++) {
            sink = i;
            if (!(sink === i) || sink == null || !o || 'key' !== 'key') s = -n;
            if (i & 1) odd = odd + 1;
            s = (s + c - 4999) | 0;
        }
        return s + odd;
    };
    return run();
}";

/// Instructions a warm call sends down the general path when its loop
/// stores a module binding, reads captured variables through upvalues and
/// cells, negates, compares strictly and loosely with `null`, tests an
/// object's truth, reads a string constant the turn has made, applies a
/// bitwise operator, branches on a number and loads integers past 12 bits,
/// with the answer the program computes: those of the call's
/// entry and exit and the constant's first evaluation, none an iteration. The
/// seed sends those opcodes and wide immediates down the general path.
#[test]
fn seeded_span_cases_never_leave_the_span() {
    for size in [64, 512] {
        let (direct, time, answer) = warm_call(SPAN, size, None);
        let (seeded, _, seeded_answer) = warm_call(SPAN, size, Some(Seed::GeneralDispatch));
        // Every iteration adds one, and every odd one branches on a number.
        let expected = (size + size / 2) as f64;
        assert_eq!((answer, seeded_answer), (expected, expected), "{size}");
        let general_path = |c: &Counts| c.general.iter().map(|n| n.get()).sum::<u64>();
        let (general, before) = (general_path(&direct), general_path(&seeded));
        eprintln!(
            "{size} iterations: {general} general-path instructions in {time:?}, seeded {before}"
        );
        assert!(general <= 32, "{size}: {general} general-path instructions");
        assert!(
            before >= 6 * size as u64,
            "{size}: the seeded dispatch sends {before}"
        );
    }
}

/// A realm seeded to read record words one at a time sends every captured
/// read down the general path, where the seed applies: at least one an
/// iteration, where the span keeps them all.
#[test]
fn seeded_record_words_leave_the_span_for_captured_reads() {
    use exact_js_vm_api::bytecode::Op;
    for size in [64, 512] {
        let captured = |c: &Counts| {
            c.general[Op::LoadUpvalue as usize].get() + c.general[Op::LoadCell as usize].get()
        };
        let (direct, _, answer) = warm_call(SPAN, size, None);
        let (seeded, _, seeded_answer) = warm_call(SPAN, size, Some(Seed::RecordWord));
        assert_eq!(answer, seeded_answer);
        eprintln!(
            "{size}: captured reads on the general path {} direct, {} seeded",
            captured(&direct),
            captured(&seeded)
        );
        assert!(captured(&direct) <= 8, "{size}: {}", captured(&direct));
        assert!(
            captured(&seeded) >= size as u64,
            "{size}: {}",
            captured(&seeded)
        );
    }
}

const GARBAGE: &str = "const kept = [];
for (let i = 0; i < 2000; i++) kept.push({i});
export function main(n) {
    let k = 0;
    for (let i = 0; i < n; i++) {
        const o = {a: i, b: [i, i, i]};
        k += o.b.length;
    }
    return k + kept.length;
}";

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

const RESULTS: &str = "export function main(n) {
    const xs = [1, 2, 3, 4];
    let k = 0;
    for (let i = 0; i < n; i++) {
        const it = xs.values();
        k += it.next().value;
    }
    return k;
}";

const ARGUMENTS: &str = "export function main(n) {
    let k = 0;
    for (let i = 0; i < n; i++) {
        const f = function () { const made = arguments; return made.length; };
        k += f(1, 2);
    }
    return k;
}";

// Neither initialiser is a constant, so each field is defined on its own: a
// run of constant fields is one instruction (LLP 1189 §12.5).
const FIELDS: &str = "class Box { v = 1 + 0; w = 2 + 0; }
export function main(n) {
    let k = 0;
    for (let i = 0; i < n; i++) k += new Box().w;
    return k;
}";

const METHODS: &str = "class C { constructor() { this.a = 1; } m() { return this.a; } }
const o = new C();
export function main(n) {
    let k = 0;
    for (let i = 0; i < n; i++) k += o.m() + Object.getPrototypeOf(o).m.length;
    return k;
}";

const KEYS: &str = "const o = {alpha: 1, beta: 2};
export function main(n) {
    const keys = ['alpha', 'beta'];
    let k = 0;
    for (let i = 0; i < n; i++) k += o[keys[i & 1]];
    return k;
}";

/// The largest charge a warm turn reaches when it makes `size` short-lived
/// objects beside 2,000 kept ones, the largest charge a collection left,
/// and the collections that began above four times what the previous left.
fn peak_and_live(size: usize, seed: Option<Seed>) -> (usize, usize, u64) {
    let limits = Limits {
        heap_bytes: 64 << 20,
        call_fuel: 1 << 32,
        ..Default::default()
    };
    let (_, code) =
        compile_and_verify::<Realm>(GARBAGE, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(limits, Default::default());
    realm.load(code).unwrap();
    if let Some(seed) = seed {
        realm.seed(seed);
    }
    let n = Value::Number(size as f64);
    let call = |realm: &mut Realm| match realm.start_call(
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
    let over = realm.counts().collections_over_bound.get();
    let peak = realm.peak_breakdown().charge;
    (peak, realm.charge_after_collection(), over)
}

/// The record kinds' indexes in the counts (HandleKind).
const STRING: usize = 2;
const BUILTIN_FN: usize = 22;

fn records(c: &Counts) -> u64 {
    c.allocations.iter().map(|n| n.get()).sum()
}

/// A counted law: what it measures at a size, and its bound there.
/// Calls a compiled module makes through windows: of 0, 3 and 8 arguments,
/// with fewer and more arguments than parameters, a method and a tail call.
const WINDOWS: &str = "const f0 = function () { return 1; };
const f3 = function (a, b, c) { return c; };
const f8 = function (a, b, c, d, e, g, h, j) { return j; };
const o = { m(a) { return a; } };
function tail(a) { return f3(0, 0, a); }
export function main(n) {
    let s = 0;
    for (let i = 0; i < n; i++) {
        s += f0() + f3(0, 0, 1) + f8(0, 0, 0, 0, 0, 0, 0, 1) + (f3(1) === undefined ? 1 : 0)
            + f3(1, 2, 3, 4, 5) + o.m(1) + tail(1);
    }
    return s;
}";

/// Recursion `n` frames deep.
const RECURSION: &str = "function r(k) { return k ? 1 + r(k - 1) : 0; }
export function main(n) { return r(n); }";

/// Calls that enter script from elsewhere: a bound function, a getter, a
/// native callback and a constructor.
const ENTRIES: &str = "const f3 = function (a, b, c) { return c; };
const b = f3.bind(null, 0, 0);
const g = { get p() { return 1; } };
class K { constructor(v) { this.v = v; } }
export function main(n) {
    let s = 0;
    for (let i = 0; i < n; i++) s += b(1) + g.p + [1, 2, 3].map(f3).length + new K(1).v;
    return s;
}";

/// A reading of `f` on a warm call of `main(n)`, checking the answer.
fn checked(source: &str, n: usize, seed: Option<Seed>, answer: f64, f: fn(&Counts) -> u64) -> u64 {
    let (counts, time, got) = warm_call(source, n, seed);
    assert_eq!(got, answer, "{seed:?} {n}");
    let reading = f(&counts);
    if seed.is_none() || std::env::var_os("COUNTED_PROBE").is_some() {
        eprintln!("  {seed:?} {n}: {reading} in {time:?}");
    }
    reading
}

struct Law {
    name: &'static str,
    sizes: [usize; 2],
    /// The reading at a size under a seed, and the bound it must keep.
    read: fn(usize, Option<Seed>) -> (u64, u64),
    /// The seeds whose production sites this law guards.
    seeds: &'static [Seed],
}

fn counted(source: &str, size: usize, seed: Option<Seed>, f: fn(&Counts) -> u64) -> u64 {
    let (counts, time) = warm_counts(source, size, seed);
    let n = f(&counts);
    if std::env::var_os("COUNTED_PROBE").is_some() {
        eprintln!(
            "  {seed:?} {size}: {n} in {time:?}; lookups {} probes {} records {} fuel checks {}",
            counts.handle_lookups.get(),
            counts.attribute_probes.get(),
            records(&counts),
            counts.fuel_checks.get()
        );
    } else if seed.is_none() {
        eprintln!("  {size}: {n} in {time:?}");
    }
    n
}

const SYMBOLS: &str = "const tag = Symbol('tag');
export function main(n) {
    let k = 0;
    for (let i = 0; i < n; i++) {
        const o = {a: i};
        o[tag] = 1;
        o.b = 2;
        k += o.a + o.b + o[tag];
    }
    return k;
}";

const INSTANCES: &str = "class Base {}
class Leaf extends Base {}
const leaf = new Leaf();
export function main(n) {
    let k = 0;
    for (let i = 0; i < n; i++) {
        if (leaf instanceof Base) k += 1;
        if (leaf instanceof Leaf) k += 1;
        if (i instanceof Base) k += 1;
    }
    return k;
}";

const ABSENT: &str = "class Base { m() { return 1; } }
const instance = new Base();
const plain = {a: 1};
const child = Object.create(plain);
export function main(n) {
    let k = 0;
    for (let i = 0; i < n; i++) {
        if (plain.missing === undefined) k += 1;
        if (instance.absent === undefined) k += 1;
        if (child.gone === undefined) k += child.a;
    }
    return k;
}";

const LAWS: &[Law] = &[
    // From fuel schedule 8 a method call begins its callee's window at its
    // receiver: seven calls an iteration (0, 3 and 8 arguments, fewer and
    // more than the parameters, a method, a tail call) copy no register; the
    // host's entry into `main` copies its own two. Copying takes 29 an
    // iteration.
    Law {
        name: "registers calls through windows copy",
        sizes: [64, 512],
        read: |n, seed| {
            let copied = checked(WINDOWS, n, seed, 9.0 * n as f64, |c| {
                c.copied_registers.get()
            });
            (copied, 16)
        },
        seeds: &[Seed::FrameCopy],
    },
    // The same calls make no record and no argument vector (a window needs
    // neither; the copying route's vector is the short-call law's below).
    Law {
        name: "records and vectors calls through windows make",
        sizes: [64, 512],
        read: |n, seed| {
            let made = checked(WINDOWS, n, seed, 9.0 * n as f64, |c| {
                records(c) + c.argument_vectors.get()
            });
            (made, 16)
        },
        seeds: &[],
    },
    // Recursion copies no register a frame, at 64 and 512 frames deep.
    Law {
        name: "registers recursion copies",
        sizes: [64, 512],
        read: |n, seed| {
            let copied = checked(RECURSION, n, seed, n as f64, |c| c.copied_registers.get());
            (copied, 16)
        },
        seeds: &[Seed::FrameCopy],
    },
    // A bound function, a getter, a native callback and a constructor still
    // copy what they pass into a window at the file's end: 4, 1, 3 times 4
    // and 2 registers an iteration.
    Law {
        name: "registers calls from elsewhere copy",
        sizes: [64, 512],
        read: |n, seed| {
            let copied = checked(ENTRIES, n, seed, 6.0 * n as f64, |c| {
                c.copied_registers.get()
            });
            (copied, 19 * n as u64 + 16)
        },
        seeds: &[],
    },
    // An ordinary object's own storage is itself and its default prototype
    // takes one attribute probe: an iteration that creates an object, reads
    // its prototype and lists its keys probes the table at most twice.
    Law {
        name: "attribute probes of ordinary objects",
        sizes: [64, 512],
        read: |n, seed| {
            let probes = counted(OBJECTS, n, seed, |c| c.attribute_probes.get());
            (probes, 2 * n as u64 + 8)
        },
        seeds: &[Seed::OrdinaryStorage],
    },
    // A string constant, a typeof answer, the keys listed for Object.keys
    // and the keys of a shaped object a property is added to are made once
    // a turn, not once an iteration.
    Law {
        name: "strings a turn makes",
        sizes: [64, 512],
        read: |n, seed| {
            let made = counted(STRINGS, n, seed, |c| c.allocations[STRING].get());
            (made, 16)
        },
        seeds: &[Seed::ConstantStrings, Seed::EngineNames],
    },
    // An ordinary call of a closure looks it up once, for its function index.
    Law {
        name: "handle lookups of an ordinary call",
        sizes: [64, 512],
        read: |n, seed| {
            let lookups = counted(CALLS, n, seed, |c| c.handle_lookups.get());
            (lookups, n as u64 + 32)
        },
        seeds: &[Seed::ClosureRead],
    },
    // From fuel schedule 6 the heap follows what survives: in a turn making
    // 8 or 64 thousand short-lived objects, no collection begins above four
    // times the charge the previous one left, plus the 256 KiB floor.
    Law {
        name: "collections above four times what survived",
        sizes: [8_000, 64_000],
        read: |n, seed| {
            let (peak, live, over) = peak_and_live(n, seed);
            if seed.is_none() || std::env::var_os("COUNTED_PROBE").is_some() {
                eprintln!("  {seed:?} {n}: peak {peak} over {live} live, {over} collections over");
            }
            (over, 0)
        },
        seeds: &[Seed::Threshold],
    },
    // Storing a captured variable writes its cell in place and adding a
    // property that fits its record's slot writes the shape and value in
    // place: an iteration puts its new object and moves it once, when its
    // second field outgrows the empty object's slot.
    Law {
        name: "records a growing object and a cell put",
        sizes: [64, 512],
        read: |n, seed| (counted(REWRITES, n, seed, records), 2 * n as u64 + 16),
        seeds: &[Seed::CellRewrite, Seed::ShapedAddRewrite, Seed::ShapedKeys],
    },
    // An arguments object's @@iterator is the realm's %Array.prototype.values%:
    // no turn makes a function for it.
    Law {
        name: "functions arguments objects make",
        sizes: [64, 512],
        read: |n, seed| {
            let made = counted(ARGUMENTS, n, seed, |c| c.allocations[BUILTIN_FN].get());
            (made, 0)
        },
        seeds: &[Seed::ArgumentsIterator],
    },
    // A `{value, done}` result is one record of its final shape, so an
    // iteration puts its iterator and one result.
    Law {
        name: "records iterator results put",
        sizes: [64, 512],
        read: |n, seed| (counted(RESULTS, n, seed, records), 2 * n as u64 + 16),
        seeds: &[Seed::IteratorResult],
    },
    // A class field defined under a new key on a plain instance is an
    // ordinary add, and from fuel schedule 7 the key found new is not looked
    // up again: constructing an instance with two fields and reading one
    // takes at most 51.5 lookups per instance plus setup. Direct field
    // definitions take 50.4 per instance at size 512. Looking the key up
    // again takes 53.4, and the descriptor path takes 76.4.
    Law {
        name: "handle lookups of two class fields",
        sizes: [64, 512],
        read: |n, seed| {
            let lookups = counted(FIELDS, n, seed, |c| c.handle_lookups.get());
            (lookups, 103 * n as u64 / 2 + 64)
        },
        seeds: &[Seed::FieldDefine, Seed::FieldLookup],
    },
    // A method call on an instance reads its storage and prototype with a
    // lookup each: an iteration takes at most 20.5 lookups (20 measured, the
    // built-in function's own slot read in the run loop; checking the
    // instance's kind first takes 21).
    Law {
        name: "handle lookups of an instance's method call",
        sizes: [64, 512],
        read: |n, seed| {
            let lookups = counted(METHODS, n, seed, |c| c.handle_lookups.get());
            (lookups, 41 * n as u64 / 2 + 16)
        },
        seeds: &[Seed::InstanceRead],
    },
    // A computed string key's bytes are read with one lookup: an iteration
    // takes at most 5.75 lookups (5.1 measured; checking the key's kind
    // first takes 6.1).
    Law {
        name: "handle lookups of a computed string key",
        sizes: [64, 512],
        read: |n, seed| {
            let lookups = counted(KEYS, n, seed, |c| c.handle_lookups.get());
            (lookups, 23 * n as u64 / 4 + 16)
        },
        seeds: &[Seed::KeyBytes],
    },
    // From fuel schedule 7 a symbol key enters a shape transition as a
    // string key does on an object of fewer than 16 properties: an object
    // given a symbol-keyed property and then a string-keyed one stays shaped,
    // so no iteration makes a dictionary.
    Law {
        name: "objects a symbol key sends to dictionary mode",
        sizes: [64, 512],
        read: |n, seed| {
            let made = counted(SYMBOLS, n, seed, |c| c.dictionary_transitions.get());
            (made, 2)
        },
        seeds: &[Seed::SymbolDictionary],
    },
    // From fuel schedule 7 `instanceof` runs OrdinaryHasInstance itself when
    // the handler it finds is the realm's own `Function.prototype[@@hasInstance]`:
    // no iteration of three tests calls a function (the call is 3 an
    // iteration; handle lookups fall from 50 to 47 an iteration).
    Law {
        name: "calls instanceof makes",
        sizes: [64, 512],
        read: |n, seed| {
            let calls = counted(INSTANCES, n, seed, |c| {
                c.calls.iter().map(|c| c.get()).sum()
            });
            (calls, 4)
        },
        seeds: &[Seed::InstanceOfCall],
    },
    // A read site remembers that a property is absent from an object and
    // every prototype, so an iteration reading three absent properties takes
    // no prototype step (the walk takes seven an iteration).
    Law {
        name: "prototype steps of absent reads",
        sizes: [64, 512],
        read: |n, seed| (counted(ABSENT, n, seed, |c| c.prototype_steps.get()), 16),
        seeds: &[Seed::AbsentWalk],
    },
];

/// Every seed that sends a production site down its general path. The
/// matcher's text seed needs the RegExp unit, so its law is the regexp
/// crate's `ascii_input` test.
const SEEDS: &[Seed] = &[
    Seed::FrameCopy,
    Seed::ClosureRead,
    Seed::OrdinaryStorage,
    Seed::InstanceRead,
    Seed::KeyBytes,
    Seed::ConstantStrings,
    Seed::EngineNames,
    Seed::ShapedKeys,
    Seed::Threshold,
    Seed::CellRewrite,
    Seed::ShapedAddRewrite,
    Seed::FieldDefine,
    Seed::IteratorResult,
    Seed::ArgumentsIterator,
    Seed::SymbolDictionary,
    Seed::InstanceOfCall,
    Seed::AbsentWalk,
    Seed::FieldLookup,
];

fn holds(law: &Law, seed: Option<Seed>) -> Result<(), String> {
    let mut over = vec![];
    for size in law.sizes {
        let (reading, bound) = (law.read)(size, seed);
        if reading > bound {
            over.push(format!("{size}: {reading} over {bound}"));
        }
    }
    if over.is_empty() {
        Ok(())
    } else {
        Err(over.join(", "))
    }
}

/// Each law holds on the direct paths at both sizes, and each seed it
/// guards makes it fail.
#[test]
fn seeded_every_counted_law_holds_and_refuses_its_seeds() {
    let mut failures = vec![];
    for law in LAWS {
        eprintln!("{}:", law.name);
        if let Err(why) = holds(law, None) {
            failures.push(format!("{}: {why}", law.name));
        }
        for &seed in law.seeds {
            if holds(law, Some(seed)).is_ok() {
                failures.push(format!("{}: holds under {seed:?}", law.name));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Every production site this pass gave a direct path is noticed by some
/// law when its seed sends it down the general path: the table of which
/// laws each seed fails.
#[test]
fn seeded_every_production_site_fails_a_law() {
    let mut unnoticed = vec![];
    for &seed in SEEDS {
        let failing: Vec<&str> = LAWS
            .iter()
            .filter(|law| holds(law, Some(seed)).is_err())
            .map(|law| law.name)
            .collect();
        eprintln!("{seed:?}: {}", failing.join("; "));
        if failing.is_empty() {
            unnoticed.push(format!("{seed:?}"));
        }
    }
    assert!(
        unnoticed.is_empty(),
        "no law notices {}",
        unnoticed.join(", ")
    );
}

#[test]
fn seeded_instance_reads_and_field_definitions_pay_at_their_sites() {
    for n in [64, 512] {
        for seed in [None, Some(Seed::InstanceRead)] {
            let (c, time) = warm_counts(METHODS, n, seed);
            let (reads, lookups) = (c.instance_reads.get(), c.instance_lookups.get());
            eprintln!("{seed:?} {n}: {reads} instance reads, {lookups} lookups in {time:?}");
            assert!(reads >= n as u64);
            assert_eq!(lookups == reads, seed.is_none());
        }
        for seed in [None, Some(Seed::FieldDefine)] {
            let (c, time) = warm_counts(FIELDS, n, seed);
            let (adds, descriptors) = (c.ordinary_fields.get(), c.descriptor_fields.get());
            eprintln!("{seed:?} {n}: {adds} ordinary adds, {descriptors} descriptor definitions in {time:?}");
            assert_eq!(adds + descriptors, 2 * n as u64);
            assert_eq!(descriptors == 0, seed.is_none());
        }
    }
}

#[test]
fn seeded_short_calls_use_no_vector_and_helpers_need_no_name_search() {
    for (source, seed, read) in [
        (
            CALLS,
            Seed::ArgumentVector,
            (|c: &Counts| c.argument_vectors.get()) as fn(&Counts) -> u64,
        ),
        // Exponentiation calls a cached core helper once per iteration.
        (
            "export function main(n) {
                let k = 0; for (let i = 0; i < n; i++) k += i ** 0; return k;
            }",
            Seed::HelperSearch,
            |c: &Counts| c.helper_searches.get(),
        ),
    ] {
        for n in [64, 512] {
            for mutation in [None, Some(seed)] {
                // From fuel schedule 8 a call through a window copies into no
                // vector at all: the copying route's vector is read with
                // windows seeded off.
                let seeds: Vec<Seed> = [Some(Seed::FrameCopy), mutation]
                    .into_iter()
                    .flatten()
                    .collect();
                let (counts, elapsed, _) = warm_call_seeded(source, n, &seeds);
                let work = read(&counts);
                eprintln!("{mutation:?} {seed:?} {n}: {work} in {elapsed:?}");
                assert_eq!(work == 0, mutation.is_none());
                if mutation.is_some() {
                    assert!(work >= n as u64);
                }
            }
        }
    }
}
