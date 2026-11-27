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
