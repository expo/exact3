//! The development censuses: handle and page lookups by the instruction that
//! made them, with the lookups that repeat one the instruction already made;
//! and inline-cache misses by reason and by site.
#![cfg(debug_assertions)]
use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_vm::Realm;
use exact_js_vm_api::{bytecode::Op, *};

struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected effect")
    }
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}

// A captured, reassigned binding is a cell: each `k += i` loads it once and
// stores it once, and the store checks the cell's kind before writing it.
const CELLS: &str = "export function main(n) {
    let k = 0;
    const add = (i) => { k += i; };
    for (let i = 0; i < n; i++) add(1);
    return k;
}";

fn census(size: usize) -> (Vec<(u8, [u64; 4])>, u64, u64) {
    let (_, code) = compile_and_verify::<Realm>(CELLS, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(Default::default(), Default::default());
    realm.load(code).unwrap();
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
    let counts = realm.counts();
    (
        realm.lookup_census(),
        counts.handle_lookups.get(),
        counts.page_lookups.get(),
    )
}

fn row(rows: &[(u8, [u64; 4])], op: Op) -> [u64; 4] {
    rows.iter()
        .find(|(byte, _)| *byte == op as u8)
        .map_or([0; 4], |(_, row)| *row)
}

/// The census accounts for every lookup the counts hold, and a cell store,
/// which looks its handle up for the kind check and again to write, shows one
/// repeat a store at every size.
#[test]
fn census_holds_every_lookup_and_finds_the_cell_store_repeat() {
    for size in [64, 512] {
        let (rows, handles, pages) = census(size);
        let sum = |i: usize| rows.iter().map(|(_, r)| r[i]).sum::<u64>();
        assert_eq!(sum(0), handles, "{size}: handle lookups");
        assert_eq!(sum(2), pages, "{size}: page lookups");
        assert!(sum(1) <= sum(0) && sum(3) <= sum(2));
        let store = row(&rows, Op::StoreCell);
        eprintln!("{size}: {handles} handle and {pages} page lookups; StoreCell {store:?}");
        // One store a call and the initial binding's.
        assert_eq!(
            store[0],
            2 * (size as u64 + 1),
            "{size}: cell store lookups"
        );
        assert_eq!(store[1], size as u64 + 1, "{size}: cell store repeats");
        let load = row(&rows, Op::LoadCell);
        assert_eq!(load[1], 0, "{size}: a cell load looks its handle up once");
    }
}

// One site reads a property no object has; another reads an own property of
// an object that also holds a symbol key.
const MISSES: &str = "const tag = Symbol('tag');
export function main(n) {
    let k = 0;
    const plain = { a: 1 };
    const tagged = { a: 1 };
    tagged[tag] = true;
    for (let i = 0; i < n; i++) {
        if (plain.absent === undefined) k += tagged.a;
    }
    return k;
}";

fn misses(size: usize) -> Vec<(String, u64)> {
    let (_, code) = compile_and_verify::<Realm>(MISSES, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(Default::default(), Default::default());
    realm.load(code).unwrap();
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
    let (reasons, sites) = realm.miss_census();
    let total: u64 = reasons.iter().map(|(_, n)| n).sum();
    assert_eq!(
        total,
        sites
            .iter()
            .flat_map(|(.., r)| r.iter().map(|(_, n)| n))
            .sum::<u64>(),
        "every miss belongs to one site"
    );
    reasons
        .into_iter()
        .map(|((pre, outcome), n)| {
            let text = format!(
                "{} / {}",
                exact_js_vm::MISS_REASONS[pre as usize],
                exact_js_vm::MISS_OUTCOMES[outcome as usize]
            );
            (text, n)
        })
        .collect()
}

/// An absent property is never cached, and an object holding a symbol key is
/// in dictionary mode: each read of either misses for that reason.
#[test]
fn miss_census_names_absent_and_dictionary_reads() {
    for size in [64, 512] {
        let reasons = misses(size);
        eprintln!("{size}: {reasons:?}");
        let count = |text: &str| reasons.iter().find(|(t, _)| t == text).map_or(0, |r| r.1);
        assert_eq!(count("first sight at the site / absent"), size as u64);
        assert_eq!(
            count("first sight at the site / object in dictionary mode, not cacheable"),
            size as u64
        );
    }
}

// An object with more fields than its record holds inline keeps the rest in
// an overflow record; a cached read of one of those leaves the inline path.
const OVERFLOW: &str = "export function main(n) {
    let k = 0;
    const wide = { a: 0, b: 0, c: 0, d: 0, e: 0, f: 1 };
    for (let i = 0; i < n; i++) k += wide.f + wide.a;
    return k;
}";

#[test]
fn cold_hits_name_slots_beyond_inline_storage() {
    for size in [64, 512] {
        let (_, code) =
            compile_and_verify::<Realm>(OVERFLOW, Mode::Module, &Default::default()).unwrap();
        let mut realm = Realm::new(Default::default(), Default::default());
        realm.load(code).unwrap();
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
        let cold = realm.cold_hits();
        eprintln!("{size}: cold hits {cold:?}");
        // One overflow read an iteration, and a few made while a site is
        // first filled or after a collection invalidates its slots.
        let overflow = cold[1];
        assert!(
            (size as u64..=size as u64 + 8).contains(&overflow),
            "{size}: {cold:?}"
        );
        assert!(
            cold[0] == 0 && cold[2] == 0 && cold[3] <= 8,
            "{size}: {cold:?}"
        );
    }
}

/// Every attribute probe is filed under the source line that made it, and a
/// named read loop probes from more than one line and more than one file.
#[test]
fn attribute_probes_are_filed_by_source_line() {
    for size in [64, 512] {
        let (_, code) =
            compile_and_verify::<Realm>(OVERFLOW, Mode::Module, &Default::default()).unwrap();
        let mut realm = Realm::new(Default::default(), Default::default());
        realm.load(code).unwrap();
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
        let sites = realm.attribute_probe_sites();
        let total = realm.counts().attribute_probes.get();
        eprintln!("{size}: {total} probes, {sites:?}");
        assert_eq!(sites.iter().map(|(_, n)| n).sum::<u64>(), total);
        assert!(total >= size as u64, "{size}: a cold read probes the table");
        assert!(sites.len() >= 2, "{size}: {sites:?}");
        // A prototype read is filed where the object code reads it, not
        // inside the table.
        assert!(
            sites
                .iter()
                .any(|(site, _)| !site.contains("properties.rs")),
            "{size}: {sites:?}"
        );
    }
}
