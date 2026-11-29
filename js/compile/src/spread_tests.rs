//! A spread element of an object literal is one instruction. A new empty
//! literal takes an ordinary source's shape and values in one record; any
//! other pair is copied a property at a time. Each answer is the answer of
//! the helper's call.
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
    compiler.spread_seed = seed;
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

/// Sources the one record copies, beside ones copied a property at a time:
/// more fields than a record holds inline, symbol and index keys, a getter,
/// a hidden property, a frozen object, an instance, a proxy, a string, an
/// array, nothing at all, and a literal that already has a property.
const CASES: &str = "const s = Symbol('s');
const show = o => Object.keys(o).map(k => k + '=' + String(o[k])).join(',') + '/' + Object.getOwnPropertySymbols(o).length;
const plain = { a: 1, b: 'x', c: null };
const big = { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6 };
const keyed = { a: 1, [s]: 2, b: 3 };
const numeric = { b: 1, 2: 'two', a: 3, 1: 'one' };
let calls = 0;
const getter = { get a() { calls++; return 7; }, b: 2 };
const hidden = Object.defineProperty({ a: 1 }, 'h', { value: 9, enumerable: false });
const frozen = Object.freeze({ a: 1, b: 2 });
class Point { x = 1; y = 2; get sum() { return 3; } }
const log = [];
const proxy = new Proxy({ a: 1 }, {
    ownKeys(t) { log.push('keys'); return Reflect.ownKeys(t); },
    get(t, k) { log.push('get'); return t[k]; },
});
export function main() {
    const copy = { ...plain };
    copy.a = 5;
    copy.q = 1;
    const wide = { ...big };
    wide.f = 60;
    delete wide.a;
    const made = { ...new Point() };
    const cold = { ...frozen };
    cold.a = 3;
    return [show({ ...plain }), show({ ...big }), show({ ...keyed }) + ({ ...keyed })[s],
        show({ ...numeric }), show({ ...getter }) + ':' + calls, show({ ...hidden }),
        show(cold) + Object.isFrozen(cold), show(made) + (Object.getPrototypeOf(made) === Object.prototype),
        show({ ...proxy }) + log.join(), show({ ...null }) + show({ ...undefined }),
        show({ ...'ab' }), show({ ...[5, 6] }), show({ z: 0, ...plain }),
        show({ ...plain, a: 2, d: 4 }), show({ ...plain, ...big }), show(copy) + show(plain),
        show(wide) + show(big), JSON.stringify({ ...{ a: { b: 1 } } }),
        JSON.stringify(Object.getOwnPropertyDescriptor({ ...plain }, 'a'))].join(' | ');
}";
const EXPECTED: &str = "a=1,b=x,c=null/0 | a=1,b=2,c=3,d=4,e=5,f=6/0 | a=1,b=3/12 | 1=one,2=two,b=1,a=3/0 | a=7,b=2/0:1 | a=1/0 | a=3,b=2/0false | x=1,y=2/0true | a=1/0keys,get | /0/0 | 0=a,1=b/0 | 0=5,1=6/0 | z=0,a=1,b=x,c=null/0 | a=2,b=x,c=null,d=4/0 | a=1,b=2,c=3,d=4,e=5,f=6/0 | a=5,b=x,c=null,q=1/0a=1,b=x,c=null/0 | b=2,c=3,d=4,e=5,f=60/0a=1,b=2,c=3,d=4,e=5,f=6/0 | {\"a\":{\"b\":1}} | {\"value\":1,\"writable\":true,\"enumerable\":true,\"configurable\":true}";

/// The instruction and the helper's call give the expected answers; copying
/// the literal onto its source gives wrong ones.
#[test]
fn seeded_a_spread_element_copies_as_the_helper_does() {
    let expected = CallOutcome::Settled(Ok(Value::str(EXPECTED)));
    assert_eq!(answer(&mut realm(CASES, Some(false))), expected);
    assert_eq!(answer(&mut realm(CASES, None)), expected);
    assert_ne!(answer(&mut realm(CASES, Some(true))), expected);
}

const MADE: &str = "const source = { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6 };
export function main() { let n = 0; for (let i = 0; i < 100; i++) n += Object.keys({ ...source }).length; return String(n); }";

/// A hundred copies of an ordinary six-field object take at least five
/// times fewer handle lookups by the one record than by the helper's call.
#[test]
fn seeded_one_record_copies_an_ordinary_object() {
    let expected = CallOutcome::Settled(Ok(Value::str("600")));
    let lookups = |seed| {
        let mut realm = realm(MADE, seed);
        assert_eq!(answer(&mut realm), expected);
        realm.reset_counts();
        assert_eq!(answer(&mut realm), expected);
        realm.counts().handle_lookups.get()
    };
    let (record, helper) = (lookups(None), lookups(Some(false)));
    assert!(helper >= record + 2000, "helper {helper}, record {record}");
}
