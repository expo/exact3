use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_value::Shape;
use exact_js_vm::Realm;
use exact_js_vm_api::{CallOutcome, Host, HostArg, JsRealm, RequestId};
use exact_plan::Value;

struct Local;

impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request")
    }
}

fn check(body: &str) {
    let source = format!("export function main() {{ {body} }}");
    let (_, program) = compile_and_verify::<Realm>(&source, Mode::Module, &Default::default())
        .unwrap_or_else(|e| panic!("{e:?}"));
    let mut realm = Realm::new(Default::default(), Default::default());
    realm.load(program).unwrap();
    assert_eq!(
        realm.start_call("main", &[], &[], &Shape::Bool, &mut Local),
        CallOutcome::Settled(Ok(Value::Bool(true))),
        "{body}"
    );
}

const CLASS_ORDER: &str = r#"
    let order = '';
    const key = (letter, name) => { order += letter; return name; };
    class Parent {
        set value(_) { throw new Error('inherited setter'); }
        static get base() { return this.marker; }
        get next() { return this.value + 1; }
    }
    class Child extends Parent {
        [key('a', 'value')] = (order += 'e', 4);
        static [key('b', 'marker')] = (order += 'c', 7);
        static { order += 'd'; this.ready = super.base; }
        ['twice']() { return super.next * 2; }
        [10]() { return this.value; }
        static answer() { return this.ready; }
    }
    const instance = new Child();
    return order === 'abcde' && Child.answer() === 7
        && instance.twice() === 10 && instance[10]() === 4 && Object.hasOwn(instance, 'value')
        && !Object.hasOwn(Child.prototype, 'value');
"#;

#[test]
fn seeded_class_elements_run_in_definition_and_construction_order() {
    check(CLASS_ORDER);
}

#[test]
fn seeded_private_names_keep_the_receiver_and_the_class_brand() {
    check(
        r#"
        function make() {
            return class {
                #data = 2;
                #double() { return this.#data * 2; }
                get #total() { return this.#double(); }
                set #total(n) { this.#data = n; }
                static #static = 5;
                static brand(o) { return #data in o && #double in o && #total in o; }
                static value() { return this.#static; }
                get total() { return this.#total; }
                set total(n) { this.#total = n; }
            };
        }
        const A = make(), B = make(), a = new A();
        a.total = 7;
        let primitiveRefused = false;
        try { A.brand(1); } catch (e) { primitiveRefused = e instanceof TypeError; }
        return a.total === 14 && A.value() === 5 && A.brand(a) && !B.brand(a)
            && !A.brand(A.prototype) && primitiveRefused
            && Object.getOwnPropertySymbols(a).length === 0;
    "#,
    );
}

#[test]
fn seeded_built_in_subclasses_propagate_new_target_and_initialize_fields() {
    check(
        r#"
        function Direct() { this.target = new.target; }
        class Items extends Array {
            lengthAtInit = this.length;
            constructor() { super(3); this.target = () => new.target; }
        }
        class More extends Items {}
        const items = new More();
        return (new Direct()).target === Direct && Array.isArray(items)
            && items instanceof Items && items instanceof More && items.length === 3
            && items.lengthAtInit === 3 && items.target() === More;
    "#,
    );
}

#[test]
fn private_fields_replay_independently() {
    let source = r#"
        class Counter {
            #value = 0;
            #advance() { return ++this.#value; }
            next() { return this.#advance(); }
        }
        const counter = new Counter();
        export function next() { return counter.next(); }
    "#;
    let (_, program) =
        compile_and_verify::<Realm>(source, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(Default::default(), Default::default());
    realm.load(program).unwrap();
    let next = |realm: &mut Realm| realm.start_call("next", &[], &[], &Shape::Number, &mut Local);
    assert_eq!(
        next(&mut realm),
        CallOutcome::Settled(Ok(Value::Number(1.)))
    );
    let snapshot = realm.snapshot().unwrap();
    let mut fork = Realm::fork(&snapshot).unwrap();
    let encoded = Realm::encode_snapshot(&snapshot);
    let mut restored = Realm::from_checkpoint(&encoded, Default::default()).unwrap();
    let mut expected = None;
    for branch in [&mut realm, &mut fork, &mut restored] {
        assert_eq!(next(branch), CallOutcome::Settled(Ok(Value::Number(2.))));
        assert_eq!(next(branch), CallOutcome::Settled(Ok(Value::Number(3.))));
        let reading = (
            branch.fuel_spent(),
            branch.charged_bytes(),
            Realm::encode_snapshot(&branch.snapshot().unwrap()).bytes,
        );
        assert_eq!(expected.get_or_insert_with(|| reading.clone()), &reading);
    }
}
