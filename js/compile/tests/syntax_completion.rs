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
    let (_, program) =
        compile_and_verify::<Realm>(&source, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(Default::default(), Default::default());
    realm.load(program).unwrap();
    assert_eq!(
        realm.start_call("main", &[], &[], &Shape::Bool, &mut Local),
        CallOutcome::Settled(Ok(Value::Bool(true))),
        "{body}"
    );
}

#[test]
fn seeded_spread_preserves_iteration_receiver_and_order() {
    check(
        r#"
        let trace = '';
        function* numbers() { trace += 'i'; yield 2; yield 3; }
        class Bag {
            constructor(...args) { this.args = args; }
        }
        const receiver = {sum(...values) { return this.offset + values[0] + values[1]; }, offset: 7};
        const result = receiver.sum(...numbers(), (trace += 'a', 9));
        const first = new Bag(0, ...numbers(), 4);
        const array = [1, ...numbers(), , 5];
        const symbol = Symbol();
        const src = {get a() { trace += 'g'; return 1; }, [symbol]: 2};
        const obj = {b: 0, ...src, a: 3};
        return result === 12 && trace === 'iaiig'
            && first.args.join(',') === '0,2,3,4'
            && array.join(',') === '1,2,3,,5' && !(3 in array)
            && Object.keys(obj).join(',') === 'b,a' && obj.a === 3 && obj[symbol] === 2;
    "#,
    );
}

#[test]
fn seeded_rest_and_nested_assignment_use_each_key_once() {
    check(
        r#"
        let keys = 0;
        const key = {toString() { keys++; return 'a'; }};
        const holder = {};
        let tail, extra;
        const source = {a: [undefined, 9, 10], b: 12};
        const same = ({[key]: [holder.value = 7, ...tail], ...extra} = source);
        const {a: [first = 8, ...rest], ...outside} = source;
        return same === source && keys === 1 && holder.value === 7
            && tail.join(',') === '9,10' && extra.b === 12 && !Object.hasOwn(extra, 'a')
            && first === 8 && rest[1] === 10 && outside.b === 12;
    "#,
    );
}

#[test]
fn seeded_anonymous_pattern_defaults_infer_the_binding_name() {
    check(
        r#"
        const {values: [make = () => 4, Entry = class {}]} = {values: []};
        let cb;
        [cb = function () {}] = [];
        function action(handler = () => 6) {
            return handler.name === 'handler' && handler() === 6;
        }
        return make.name === 'make' && make() === 4 && Entry.name === 'Entry'
            && cb.name === 'cb' && action();
    "#,
    );
}

#[test]
fn seeded_optional_chains_skip_keys_and_arguments_and_keep_the_receiver() {
    check(
        r#"
        let effects = 0;
        const empty = null;
        const receiver = {n: 4, add(value) { return this.n + value; }};
        const a = empty?.[effects++].missing(effects++);
        const b = receiver.missing?.(effects++);
        const c = receiver?.add?.(3);
        const d = delete empty?.missing;
        let threw = false;
        try { (empty?.missing).x; } catch (e) { threw = e instanceof TypeError; }
        return a === undefined && b === undefined && c === 7 && d && effects === 0 && threw;
    "#,
    );
}

#[test]
fn seeded_power_assignment_and_labelled_continue_keep_abrupt_order() {
    check(
        r#"
        const o = {value: 2};
        let work = 0;
        o.value ||= ++work;
        o.missing ??= ++work;
        o.value **= 3 ** 2;
        let final = 0;
        outer: for (const n of [1, 2, 3]) {
            for (let i = 0; i < 2; i++) {
                try { continue outer; } finally { final += n; }
            }
        }
        return o.value === 512 && work === 1 && o.missing === 1 && final === 6;
    "#,
    );
}

#[test]
fn seeded_ordinary_construction_uses_the_vm_stack() {
    check(
        r#"
        class Node {
            constructor(n) {
                this.height = n ? new Node(n - 1).height + 1 : 1;
                this.correct = new.target === Node;
            }
        }
        function Plain(n) {
            this.height = n ? new Plain(n - 1).height + 1 : 1;
        }
        const root = new Node(64);
        return root.correct && root.height === 65 && new Plain(64).height === 65;
    "#,
    );
}

#[test]
fn seeded_tagged_templates_cache_frozen_strings_and_preserve_raw_text() {
    check(
        r#"
        let first;
        const receiver = {
            count: 0,
            tag(strings, value) {
                if (!first) first = strings;
                if (first !== strings || !Object.isFrozen(strings) || !Object.isFrozen(strings.raw))
                    return 0;
                if (strings[0] !== 'a\n' || strings.raw[0] !== 'a\\n') return 0;
                this.count++;
                return value;
            }
        };
        function run(n) { return receiver.tag`a\n${n}`; }
        return run(5) === 5 && run(6) === 6 && receiver.count === 2;
    "#,
    );
}

#[test]
fn seeded_computed_accessors_use_the_key_name_and_capture_arguments() {
    check(
        r#"
        let next = 0;
        const key = () => { next++; return 'value'; };
        const o = {
            get [key()]() { return this.saved; },
            set [key()](n) {
                const collect = () => {
                    const [first, ...rest] = arguments;
                    return first + rest.length;
                };
                this.saved = collect();
            }
        };
        o.value = 5;
        const descriptor = Object.getOwnPropertyDescriptor(o, 'value');
        return next === 2 && o.value === 5 && descriptor.get.name === 'get value'
            && descriptor.set.name === 'set value';
    "#,
    );
}

#[test]
fn tagged_template_identity_survives_checkpoint() {
    let source = r#"
        let first;
        function tag(strings) {
            if (!first) first = strings;
            return strings === first && strings.raw[0] === 'word';
        }
        export function main() { return tag`word`; }
    "#;
    let (_, program) =
        compile_and_verify::<Realm>(source, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(Default::default(), Default::default());
    realm.load(program).unwrap();
    let main = |realm: &mut Realm| realm.start_call("main", &[], &[], &Shape::Bool, &mut Local);
    assert_eq!(
        main(&mut realm),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
    let snapshot = realm.snapshot().unwrap();
    let encoded = Realm::encode_snapshot(&snapshot);
    let mut fork = Realm::fork(&snapshot).unwrap();
    let mut restored = Realm::from_checkpoint(&encoded, Default::default()).unwrap();
    for branch in [&mut realm, &mut fork, &mut restored] {
        assert_eq!(main(branch), CallOutcome::Settled(Ok(Value::Bool(true))));
    }
    let left = Realm::encode_snapshot(&realm.snapshot().unwrap());
    for branch in [&fork, &restored] {
        assert_eq!(
            Realm::encode_snapshot(&branch.snapshot().unwrap()).bytes,
            left.bytes
        );
    }
}
