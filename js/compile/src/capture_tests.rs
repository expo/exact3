//! A captured binding that nothing assigns after its declaration, and whose
//! capturing closures are all made after the declaration, is held by value:
//! the function makes no cell for it. Each answer is the answer the form
//! with every captured binding in a cell gives.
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
    compiler.capture_seed = seed;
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

/// Bindings the analysis must leave in cells, beside bindings it holds by value.
const CASES: &str = "const out = [];
function reassigned() { let x = 1; const f = () => x; x = 2; return f(); }
function hoisted() { const r = g(); const x = 5; function g() { try { return x; } catch (e) { return e.name; } } return r + ':' + g(); }
function written(a) { const set = () => { a = 7; }; set(); return a; }
function parameter(a, b) { return (() => a + b)(); }
function later(a, f = () => a + b, b = 3) { return f(); }
function early(f = () => b, b = 3) { return f(); }
function loop() { const fs = []; for (const v of [1, 2, 3]) fs.push(() => v); return fs.map(f => f()).join(''); }
function counter() { const fs = []; for (let i = 0; i < 3; i++) fs.push(() => i); return fs.map(f => f()).join(''); }
function skipped(k) { let f; switch (k) { case 0: const x = 1; f = () => x; break; case 1: f = () => x; } try { return f(); } catch (e) { return e.name; } }
function deep(a) { const b = a + 1; return () => () => a + b; }
function receiver() { return [1, 2].map(n => n + this.k).join(','); }
function generator() { function* g(a) { const b = a * 2; yield () => a + b; yield () => b; } return [...g(2)].map(f => f()).join(','); }
function block() { const fs = []; { const y = 1; fs.push(() => y); } { const y = 2; fs.push(() => y); } return fs[0]() + ':' + fs[1](); }
function self() { const f = () => typeof f; return f(); }
function destructured({ a, b }) { const [c] = [a + b]; return (() => a + b + c)(); }
function caught() { try { throw 4; } catch (e) { return (() => e)(); } }
export function main() {
    return [reassigned(), hoisted(), written(1), parameter(1, 2), later(1), early(), loop(), counter(),
        skipped(0), skipped(1), deep(1)()(), receiver.call({ k: 10 }), generator(), block(), self(),
        destructured({ a: 1, b: 2 }), caught()].join(' | ');
}";
const EXPECTED: &str =
    "2 | ReferenceError:5 | 7 | 3 | 4 | 3 | 123 | 012 | 1 | ReferenceError | 3 | 11,12 | 6,4 | 1:2 | function | 6 | 4";

/// The analysed form and the form with every capture in a cell give the
/// expected answers; holding every capture by value, whatever assigns it,
/// gives a wrong one.
#[test]
fn seeded_captures_held_by_value_answer_as_cells_do() {
    let expected = CallOutcome::Settled(Ok(Value::str(EXPECTED)));
    assert_eq!(answer(&mut realm(CASES, None)), expected);
    assert_eq!(answer(&mut realm(CASES, Some(true))), expected);
    assert_ne!(answer(&mut realm(CASES, Some(false))), expected);
}

const HELD: &str = "function make(a, b) { const c = a + b; return () => a + b + c; }
export function main() { let s = 0; for (let i = 0; i < 100; i++) s += make(i, 1)(); return String(s); }";

/// A function whose captured bindings are never reassigned makes no cell:
/// 100 calls make at most 100 closures and a few strings, and the cell form
/// makes three cells a call beside them.
#[test]
fn seeded_a_binding_held_by_value_makes_no_cell() {
    let expected = CallOutcome::Settled(Ok(Value::str("10100")));
    let records = |seed| {
        let mut realm = realm(HELD, seed);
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
    let (held, cells) = (records(None), records(Some(true)));
    assert!(cells >= held + 300, "cells {cells}, held {held}");
}
