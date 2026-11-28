//! The lookup census: handle and page lookups by the instruction that made
//! them, with the lookups that repeat one the instruction already made.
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
        assert_eq!(store[0], 2 * (size as u64 + 1), "{size}: cell store lookups");
        assert_eq!(store[1], size as u64 + 1, "{size}: cell store repeats");
        let load = row(&rows, Op::LoadCell);
        assert_eq!(load[1], 0, "{size}: a cell load looks its handle up once");
    }
}
