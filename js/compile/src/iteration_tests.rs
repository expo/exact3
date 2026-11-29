//! A `for`-`of` loop over one of the engine's own iterators whose `next` is
//! the engine's original steps it without a call or a result object. Each
//! answer is the answer the form that always calls `next` gives.
use super::Compiler;
use exact_js_syntax::Mode;
use exact_js_vm::Realm;
use exact_js_vm_api::*;

struct Quiet;
impl Host for Quiet {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        unreachable!()
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> std::result::Result<HostValue, String> {
        unreachable!()
    }
}

fn realm(source: &str, seed: Option<bool>) -> Realm {
    let module = exact_js_syntax::parse(source, Mode::Module, &Default::default()).unwrap();
    let mut compiler = Compiler::new(&module);
    compiler.native_iteration_seed = seed;
    let artifact = compiler.module().unwrap();
    let limits = Limits {
        call_fuel: 1 << 32,
        ..Default::default()
    };
    let mut realm = Realm::new(limits, Default::default());
    realm
        .load(Realm::verify_bytecode(&artifact.encode()).unwrap())
        .unwrap();
    realm
}

fn answer(realm: &mut Realm) -> CallOutcome {
    realm.start_call("main", &[], &[], &Shape::String, &mut Quiet)
}

/// Iterators the loop may step itself, beside ones whose `next` it must call.
const CASES: &str = "const all = it => { const out = []; for (const v of it) out.push(v); return out.join(''); };
function own() { const it = [1, 2, 3].values(); it.next = () => ({ done: true }); return all({ [Symbol.iterator]: () => it }); }
function borrowed() {
    const next = [].values().next;
    try { return all({ [Symbol.iterator]: () => ({ next }) }); } catch (e) { return e.name; }
}
function onArray() {
    const next = [].values().next;
    const a = [7, 8]; a.next = next;
    try { return all({ [Symbol.iterator]: () => a }); } catch (e) { return e.name; }
}
function custom() { let n = 0; return all({ [Symbol.iterator]: () => ({ next: () => ({ done: n >= 3, value: n++ }) }) }); }
function grown() { const a = [1, 2]; const out = []; for (const v of a) { if (v === 1) a.push(3); out.push(v); } return out.join(''); }
function closed() {
    const seen = []; const it = [1, 2, 3].values(); it.return = () => { seen.push('r'); return {}; };
    for (const v of { [Symbol.iterator]: () => it }) { seen.push(v); if (v === 2) break; }
    return seen.join('');
}
function shared() { const it = [1, 2, 3, 4].values(); const out = []; for (const v of it) { out.push(v); out.push(it.next().value); } return out.join(''); }
function* gen() { yield 1; yield 2; }
function patched() {
    const proto = Object.getPrototypeOf([].values()); const original = proto.next; let calls = 0;
    proto.next = function () { calls++; return original.call(this); };
    try { return all([5, 6]) + ':' + calls; } finally { proto.next = original; }
}
export function main() {
    return [all([1, 2, 3]), all('ab'), all(new Set([4, 5])), all(new Map([[1, 2]]).keys()), all([1, 2].entries()),
        all(gen()), own(), borrowed(), onArray(), custom(), grown(), closed(), shared(), patched(), all([9])].join(' | ');
}";
const EXPECTED: &str =
    "123 | ab | 45 | 1 | 0,11,2 | 12 |  | TypeError | TypeError | 012 | 123 | 12r | 1234 | 56:3 | 9";

/// The asking form and the form that always calls `next` give the expected
/// answers; stepping every iterator as the engine's own gives a wrong one.
#[test]
fn seeded_a_native_iterator_steps_as_its_next_would() {
    let expected = CallOutcome::Settled(Ok(Value::str(EXPECTED)));
    assert_eq!(answer(&mut realm(CASES, None)), expected);
    assert_eq!(answer(&mut realm(CASES, Some(false))), expected);
    assert_ne!(answer(&mut realm(CASES, Some(true))), expected);
}

const LOOP: &str = "const items = Array.from({ length: 100 }, (_, i) => i);
export function main() { let s = 0; for (const v of items) s += v; return String(s); }";

/// A loop over an array makes no result object: 100 elements make under 16
/// records, and the form that calls `next` makes one a step.
#[test]
fn seeded_a_native_step_makes_no_result_object() {
    let expected = CallOutcome::Settled(Ok(Value::str("4950")));
    let records = |seed| {
        let mut realm = realm(LOOP, seed);
        assert_eq!(answer(&mut realm), expected);
        realm.reset_counts();
        assert_eq!(answer(&mut realm), expected);
        realm
            .counts()
            .allocations
            .iter()
            .map(|c| c.get())
            .sum::<u64>()
    };
    let (stepped, called) = (records(None), records(Some(false)));
    assert!(stepped < 16, "{stepped} records");
    assert!(called >= 100, "{called} records");
}
