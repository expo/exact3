use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_value::Shape;
use exact_js_vm::Realm;
use exact_js_vm_api::{CallOutcome, Host, HostArg, JsRealm, Limits, RequestId};
use exact_plan::Value;

struct NoHost;
impl Host for NoHost {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request");
    }
}

fn realm(source: &str) -> Realm {
    let (_, program) = compile_and_verify::<Realm>(source, Mode::Module, &Default::default())
        .expect("compile function object fixture");
    let mut realm = Realm::new(Limits::default(), Default::default());
    realm.load(program).unwrap();
    realm
}

fn check(realm: &mut Realm) {
    assert_eq!(
        realm.start_call("main", &[], &[], &Shape::Bool, &mut NoHost),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
}

const FUNCTIONS: &str = r#"
function Point(x, y = 0) { this.x = x; this.y = y; }
Point.prototype.sum = function () { return this.x + this.y; };
Point.tag = 17;
function args(a) { a = 41; return () => arguments[0] + arguments.length; }
function add(x, y) { return this.x + x + y; }
const point = new Point(3, 4);
const bound = add.bind(point, 2);
const BoundPoint = Point.bind(null, 10);
export function main() {
    return point instanceof Point && point.sum() === 7 && Point.tag === 17
        && Point.prototype.constructor === Point && Point.name === 'Point' && Point.length === 1
        && add.call(point, 2, 3) === 8 && add.apply(point, {0: 2, 1: 3, length: 2}) === 8
        && bound(3) === 8 && bound.name === 'bound add' && bound.length === 1
        && (new BoundPoint(2)) instanceof BoundPoint && args(5, 6)() === 7
        && Point.toString() === 'function Point(x, y = 0) { this.x = x; this.y = y; }'
        && !Object.keys(Point).includes('name');
}
"#;

#[test]
fn functions_are_objects_and_survive_restore() {
    let mut realm = realm(FUNCTIONS);
    check(&mut realm);
    let saved = Realm::encode_snapshot(&realm.snapshot().unwrap());
    let mut restored = Realm::from_checkpoint(&saved, Limits::default()).unwrap();
    check(&mut realm);
    check(&mut restored);
    assert_eq!(realm.charged_bytes(), restored.charged_bytes());
    assert_eq!(realm.fuel_spent(), restored.fuel_spent());
    assert_eq!(
        Realm::encode_snapshot(&realm.snapshot().unwrap()).bytes,
        Realm::encode_snapshot(&restored.snapshot().unwrap()).bytes
    );
}

#[test]
#[should_panic(expected = "assertion `left == right` failed")]
fn seeded_wrong_function_property_is_refused() {
    let source = FUNCTIONS.replace("Point.tag = 17", "Point.tag = 18");
    assert_ne!(source, FUNCTIONS);
    check(&mut realm(&source));
}

const INTRINSICS: &str = r#"
export function main() {
    const a = [2, 3];
    const original = Array.prototype.pop;
    Array.prototype.pop = function () { return 41; };
    return Object.getPrototypeOf(a) === Array.prototype
        && Array.isArray(Array.prototype) && Array.prototype.length === 0
        && a.constructor === Array && a.pop() === 41 && original.call(a) === 3
        && Array.prototype.join.call({0: 'a', 1: 'b', length: 2}, '-') === 'a-b'
        && Function.prototype.constructor === Function
        && Object.prototype.constructor === Object
        && Object.getPrototypeOf(Function.prototype) === Object.prototype
        && Object.getPrototypeOf(Map.prototype) === Object.prototype
        && Object.getPrototypeOf(new TypeError('x')) === TypeError.prototype
        && TypeError.prototype.constructor === TypeError
        && 'abc'.constructor === String && String.prototype.slice.call('abc', 1) === 'bc'
        && (11).constructor === Number && true.constructor === Boolean
        && Symbol('x').constructor === Symbol
        && (new Map()).constructor === Map && (new Set()).constructor === Set
        && Promise.resolve(1).constructor === Promise;
}
"#;

#[test]
fn intrinsics_use_replaceable_prototype_methods() {
    check(&mut realm(INTRINSICS));
}

#[test]
#[should_panic(expected = "assertion `left == right` failed")]
fn seeded_wrong_prototype_lookup_is_refused() {
    let source = INTRINSICS.replace("a.pop() === 41", "a.pop() === 3");
    assert_ne!(source, INTRINSICS);
    check(&mut realm(&source));
}

const DESCRIPTORS: &str = r#"
export function main() {
    const proto = {
        get value() { return this._value; },
        set value(n) { this._value = n; }
    };
    const o = Object.create(proto, {_value: {value: 4, writable: true, configurable: true}});
    o.value = 7;
    const pair = Object.getOwnPropertyDescriptors(proto).value;
    const copied = {};
    Object.defineProperties(copied, {
        property: pair,
        _value: {value: 9, writable: true, enumerable: true, configurable: true}
    });
    copied.property = 11;
    Object.seal(copied);
    copied._value = 13;
    const sealed = Object.isSealed(copied) && !Object.isFrozen(copied)
        && Object.getOwnPropertyDescriptor(copied, '_value').configurable === false;
    Object.freeze(copied);
    let refused = 0;
    try { copied._value = 2; } catch (e) { refused++; }
    try { delete copied._value; } catch (e) { refused++; }
    Object.preventExtensions(o);
    try { o.other = 2; } catch (e) { refused++; }
    class Box {
        get value() { return this.contents; }
        set value(n) { this.contents = n; }
    }
    const box = new Box();
    box.value = 19;
    return o.value === 7 && Object.keys(o).length === 0 && !Object.isExtensible(o)
        && pair.get.call(o) === 7 && pair.set.length === 1
        && sealed && Object.isFrozen(copied) && refused === 3
        && copied.property === 13 && box.value === 19
        && Object.keys(Box.prototype).length === 0;
}
"#;

#[test]
fn descriptors_and_accessors_preserve_attributes() {
    check(&mut realm(DESCRIPTORS));
}

#[test]
#[should_panic(expected = "assertion `left == right` failed")]
fn seeded_wrong_setter_result_is_refused() {
    let source = DESCRIPTORS.replace("this.contents = n", "this.contents = n + 1");
    assert_ne!(source, DESCRIPTORS);
    check(&mut realm(&source));
}

const CONVERSIONS: &str = r#"
export function main() {
    const key = Symbol('key');
    let hints = '';
    const custom = {
        [Symbol.toPrimitive](hint) {
            hints += hint + ';';
            if (hint === 'string') return key;
            return 12;
        }
    };
    const target = {};
    target[custom] = 2;
    const ordinary = {valueOf() { return 21; }, toString() { return 'six'; }};
    let refused = 0;
    try { +{[Symbol.toPrimitive]() { return {}; }}; } catch (e) { refused++; }
    try { +key; } catch (e) { refused++; }
    let ordering = '';
    const left = {valueOf() { ordering += 'l'; return 1; }};
    const right = {valueOf() { ordering += 'r'; return 2; }};
    return target[key] === 2 && custom + 3 === 15 && custom < 13 && custom == 12
        && hints === 'string;default;number;default;'
        && +ordinary === 21 && String(ordinary) === 'six' && ordinary == 21
        && ordinary + 'x' === '21x' && [] == 0 && +[4] === 4
        && refused === 2 && left < right && ordering === 'lr'
        && String(key) === 'Symbol(key)' && '😀' < '\ue000';
}
"#;

#[test]
fn conversions_follow_hint_and_operand_order() {
    check(&mut realm(CONVERSIONS));
}

#[test]
#[should_panic(expected = "assertion `left == right` failed")]
fn seeded_wrong_primitive_hint_is_refused() {
    let source = CONVERSIONS.replace("hint === 'string'", "hint === 'number'");
    assert_ne!(source, CONVERSIONS);
    check(&mut realm(&source));
}
