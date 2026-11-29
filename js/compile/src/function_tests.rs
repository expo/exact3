//! A function is made by one instruction that takes its captures, name,
//! length, source and whether it constructs. Each answer is the answer of
//! the form that makes a closure and then calls the helper that names it.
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
    compiler.function_seed = seed;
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

/// Functions of each kind, with and without captures: their names, lengths,
/// sources, prototypes, and whether `new` accepts them.
const CASES: &str = "function plain(a, b) { return a + b; }
const arrow = (a, b = 1, c) => a;
const named = function inner(x) { return inner.name + x; };
function* steps(a) { yield a; }
async function later(a, b, c) { return a; }
const object = { method(a) { return a; }, get got() { return 1; }, ['k' + 1]() {} };
class Made { constructor(a, b) { this.a = a; } go(x) { return x; } static still() {} }
const describe = f => f.name + '/' + f.length + '/' + String(f).length;
const constructs = f => { try { new f(); return 'y'; } catch (e) { return e.name; } };
export function main() {
    let kept = 3;
    const captures = [1, 2].map(i => (j => i + j + kept));
    const own = function () {};
    own.extra = 4;
    return [describe(plain), describe(arrow), describe(named), named('!'), describe(steps),
        describe(later), describe(object.method), describe(object.k1),
        describe(Object.getOwnPropertyDescriptor(object, 'got').get),
        describe(Made.prototype.go), describe(Made.still), describe(captures[1]),
        captures[0](10) + ',' + captures[1](10), String(arrow), constructs(plain),
        constructs(arrow), constructs(object.method), constructs(named),
        typeof plain.prototype + typeof arrow.prototype + typeof steps.prototype,
        Object.keys(own).join() + own.extra, new plain(1, 2) instanceof plain].join(' | ');
}";
const EXPECTED: &str = "plain/2/38 | arrow/1/18 | inner/1/44 | inner! | steps/1/31 | later/3/43 | method/1/23 | k1/0/14 | get got/0/23 | go/1/19 | still/0/17 | /1/17 | 14,15 | (a, b = 1, c) => a | y | TypeError | TypeError | y | objectundefinedobject | extra4 | true";

/// The one instruction and the closure named by a helper give the expected
/// answers; exchanging the name and the source in the window gives wrong
/// ones.
#[test]
fn seeded_a_function_made_at_once_is_the_closure_a_helper_names() {
    let expected = CallOutcome::Settled(Ok(Value::str(EXPECTED)));
    assert_eq!(answer(&mut realm(CASES, None)), expected);
    assert_eq!(answer(&mut realm(CASES, Some(false))), expected);
    assert_ne!(answer(&mut realm(CASES, Some(true))), expected);
}

const MADE: &str = "export function main() {
    let n = 0;
    for (let i = 0; i < 100; i++) { const f = x => x + i; n += f(1); }
    return String(n);
}";

/// A hundred functions made at once take the general path at least a
/// hundred times less than a hundred closures a helper then names, and make
/// each record once.
#[test]
fn seeded_a_function_is_made_by_one_instruction() {
    let expected = CallOutcome::Settled(Ok(Value::str("5050")));
    let general = |seed| {
        let mut realm = realm(MADE, seed);
        assert_eq!(answer(&mut realm), expected);
        realm.reset_counts();
        assert_eq!(answer(&mut realm), expected);
        realm.counts().general.iter().map(|c| c.get()).sum::<u64>()
    };
    let (once, named) = (general(None), general(Some(false)));
    assert!(named >= once + 100, "named {named}, once {once}");
}
