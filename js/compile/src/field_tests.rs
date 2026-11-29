//! Consecutive class fields with plain names and constant values are
//! defined by one instruction, which gives a new instance their shape and
//! values in one record. Each answer is the answer the form that defines
//! every field by itself gives.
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
    compiler.field_batch_seed = seed;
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

/// Instances the instruction fills at once, beside ones it must define a
/// field at a time: properties already present, an accessor to replace, a
/// setter not to call, an object that takes no property, a proxy, and a
/// value that reads an earlier field.
const CASES: &str = "const show = o => Object.keys(o).map(k => k + '=' + String(o[k])).join(',');
class Plain { a; b = void 0; c = 1; d = 'x'; e = null; f = true; g = 2; }
class Twice { a = 1; a = 2; b = 3; }
class Reads { a = 1; b = this.a + 1; c = 3; d = 4; }
class Base { p = 1; q = 2; }
class Derived extends Base { r = 3; s = 4; }
class Getter { constructor() { Object.defineProperty(this, 'a', { get() { return 9; }, configurable: true }); } }
class Replaces extends Getter { a = 1; b = 2; }
let set = 0;
class Setter { set a(v) { set++; } }
class Shadows extends Setter { a = 1; b = 2; }
class Sealed { constructor() { Object.preventExtensions(this); } }
class Refused extends Sealed { a = 1; b = 2; }
const log = [];
class Proxied { constructor() { return new Proxy({}, { defineProperty(t, k, d) { log.push(k + ':' + d.value); return Reflect.defineProperty(t, k, d); } }); } }
class Trapped extends Proxied { a = 1; b = 2; }
class Mixed { a = 1; ['k' + 1] = 2; b = 3; c = 4; #h = 5; d = 6; e = 7; h() { return this.#h; } }
class Later { a = 1; b = 2; constructor(c) { this.c = c; } }
export function main() {
    const refused = (() => { try { new Refused(); return 'made'; } catch (e) { return e.name; } })();
    const mixed = new Mixed();
    return [show(new Plain()), show(new Twice()), show(new Reads()), show(new Derived()),
        show(new Replaces()) + ':' + typeof Object.getOwnPropertyDescriptor(new Replaces(), 'a').get,
        show(new Shadows()) + ':' + set, refused, show(new Trapped()) + ':' + log.join(';'),
        show(mixed) + ':' + mixed.h(), show(new Later(3)), show(new Later(4))].join(' | ');
}";
const EXPECTED: &str = "a=undefined,b=undefined,c=1,d=x,e=null,f=true,g=2 | a=2,b=3 | a=1,b=2,c=3,d=4 | p=1,q=2,r=3,s=4 | a=1,b=2:undefined | a=1,b=2:0 | TypeError | a=1,b=2:a:1;b:2 | a=1,k1=2,b=3,c=4,d=6,e=7:5 | a=1,b=2,c=3 | a=1,b=2,c=4";

/// The batching form and the form that defines each field by itself give
/// the expected answers; batching fields whatever their values gives a
/// wrong one, since a value then reads a field not yet defined.
#[test]
fn seeded_batched_fields_are_defined_as_each_alone_would_be() {
    let expected = CallOutcome::Settled(Ok(Value::str(EXPECTED)));
    assert_eq!(answer(&mut realm(CASES, None)), expected);
    assert_eq!(answer(&mut realm(CASES, Some(false))), expected);
    assert_ne!(answer(&mut realm(CASES, Some(true))), expected);
}

const MADE: &str = "class Five { a; b = void 0; c = void 0; d = void 0; e = void 0; }
export function main() { let n = 0; for (let i = 0; i < 100; i++) n += Object.keys(new Five()).length; return String(n); }";

/// A hundred instances of five constant fields take the general path at
/// least 300 times less when one instruction defines the five.
#[test]
fn seeded_one_instruction_defines_a_run_of_fields() {
    let expected = CallOutcome::Settled(Ok(Value::str("500")));
    let general = |seed| {
        let mut realm = realm(MADE, seed);
        assert_eq!(answer(&mut realm), expected);
        realm.reset_counts();
        assert_eq!(answer(&mut realm), expected);
        realm.counts().general.iter().map(|c| c.get()).sum::<u64>()
    };
    let (batched, alone) = (general(None), general(Some(false)));
    assert!(alone >= batched + 300, "alone {alone}, batched {batched}");
}
