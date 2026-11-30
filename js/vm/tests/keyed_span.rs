//! Counted laws of the span's keyed and receiver-kind answers (LLP 1189
//! §12.4, I1.9): on a warm realm, a loop of computed reads and `in` on
//! ordinary objects, computed stores that add a field, symbol-keyed reads on
//! arrays, and named reads on arrays, maps, sets and built-in functions
//! takes the general path a fixed number of times, whatever its length;
//! each seed sends its own operations down the general path at every
//! iteration, so each law is seen to fail.
#![cfg(debug_assertions)]
use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_vm::{Realm, Seed};
use exact_js_vm_api::bytecode::Op;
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

const KEYED: &str = "const keys = ['a', 'b', 'c'];
const sy = Symbol('sy');
const p = {c: 3};
export function main(n) {
    let k = 0;
    const o = Object.create(p); o.a = 1; o.b = 2; o[sy] = 4;
    for (let i = 0; i < n; i++) {
        const key = keys[i % 3];
        k += o[key] + o[sy];
        if (key in o) k++;
        if ('zz' in o) k--;
    }
    return k;
}";

const ADDS: &str = "const keys = ['a', 'b', 'c'];
export function main(n) {
    let k = 0;
    for (let i = 0; i < n; i++) {
        const o = {x: i};
        o[keys[0]] = 1; o[keys[1]] = 2; o[keys[2]] = 3;
        k += o.x + o.c;
    }
    return k;
}";

const KINDS: &str = "export function main(n) {
    let k = 0;
    const a = [1, 2, 3], m = new Map(), s = new Set();
    for (let i = 0; i < n; i++) {
        if (a.push && a.pop && m.has && s.add && Array.isArray) k += a.length;
        if (a[Symbol.iterator]) k++;
    }
    return k;
}";

/// The general path's count of `ops` in one warm call of `main(size)`.
fn general(source: &str, size: usize, seed: Option<Seed>, ops: &[Op]) -> u64 {
    let limits = Limits {
        call_fuel: 1 << 32,
        ..Default::default()
    };
    let (_, code) = compile_and_verify::<Realm>(source, Mode::Module, &Default::default()).unwrap();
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
        CallOutcome::Settled(Ok(Value::Number(answer))) => answer,
        other => panic!("{other:?}"),
    };
    let answer = call(&mut realm);
    realm.reset_counts();
    assert_eq!(call(&mut realm), answer);
    let counts = realm.counts();
    ops.iter()
        .map(|&op| counts.general[op as usize].get())
        .sum()
}

/// A law: at 64 and 512 iterations the general path takes `ops` at most
/// `fixed` times unseeded, and at least once an iteration under `seed`.
fn law(source: &str, ops: &[Op], fixed: u64, seed: Seed) {
    for size in [64, 512] {
        let taken = general(source, size, None, ops);
        let seeded = general(source, size, Some(seed), ops);
        eprintln!("{ops:?} {size}: {taken} general, {seeded} under {seed:?}");
        for &op in ops {
            eprintln!("  {op:?}: {}", general(source, size, None, &[op]));
        }
        assert!(taken <= fixed, "{ops:?} at {size}: {taken} left the span");
        assert!(
            seeded >= size as u64,
            "{ops:?} at {size}: {seeded} under {seed:?}"
        );
    }
}

#[test]
fn seeded_computed_reads_and_in_stay_in_the_span() {
    law(KEYED, &[Op::GetElem, Op::HasProperty], 8, Seed::KeyedWords);
}

#[test]
fn seeded_computed_adds_stay_in_the_span() {
    law(ADDS, &[Op::SetElem], 6, Seed::KeyedAdds);
}

#[test]
fn seeded_receiver_kind_reads_stay_in_the_span() {
    law(KINDS, &[Op::GetProp], 8, Seed::KindReads);
    law(KINDS, &[Op::GetElem], 4, Seed::KindReads);
}
