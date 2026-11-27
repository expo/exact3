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

fn load(source: &str) -> Realm {
    let (_, program) =
        compile_and_verify::<Realm>(source, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(Default::default(), Default::default());
    realm.load(program).unwrap();
    realm
}

fn number(realm: &mut Realm, name: &str, expected: f64) {
    assert_eq!(
        realm.start_call(name, &[], &[], &Shape::Number, &mut Local),
        CallOutcome::Settled(Ok(Value::Number(expected))),
        "{name}"
    );
}

#[test]
fn seeded_suspended_frames_replay_with_live_registers_and_handlers() {
    let mut realm = load(
        r#"
        const gen = (function* () {
            let state = {n: 7};
            try {
                state.n += yield state.n;
                yield state.n;
            } catch (e) {
                yield state.n + e;
            } finally {
                yield state.n * 2;
            }
            return state.n;
        })();
        export function first() { return gen.next(80).value; }
        export function send() { return gen.next(2).value; }
        export function inject() { return gen.throw(3).value; }
        export function cleanup() { return gen.return(25).value; }
        export function complete() {
            const result = gen.next();
            return result.done ? result.value : -1;
        }
    "#,
    );
    number(&mut realm, "first", 7.);
    let snapshot = realm.snapshot().unwrap();
    let encoded = Realm::encode_snapshot(&snapshot);
    let mut fork = Realm::fork(&snapshot).unwrap();
    let mut restored = Realm::from_checkpoint(&encoded, Default::default()).unwrap();
    let mut expected = None;
    for branch in [&mut realm, &mut fork, &mut restored] {
        number(branch, "send", 9.);
        number(branch, "inject", 12.);
        number(branch, "cleanup", 18.);
        number(branch, "complete", 25.);
        let reading = (
            branch.fuel_spent(),
            branch.charged_bytes(),
            Realm::encode_snapshot(&branch.snapshot().unwrap()).bytes,
        );
        assert_eq!(expected.get_or_insert_with(|| reading.clone()), &reading);
    }
}

#[test]
fn seeded_delegation_and_early_exit_close_the_iterator() {
    let mut realm = load(
        r#"
        let closed = 0;
        const iterable = {
            [Symbol.iterator]() {
                return {
                    next(n) { return {value: n === undefined ? 2 : n + 1, done: false}; },
                    return(n) { closed++; return {value: n, done: true}; },
                    throw(n) { return {value: n * 2, done: false}; }
                };
            }
        };
        class Group {
            *values() { return yield* iterable; }
        }
        const data = { *values() { yield* [3, 4]; } };
        export function main() {
            const g = new Group().values();
            if (g.next().value !== 2 || g.next(5).value !== 6 || g.throw(4).value !== 8) return 0;
            const ret = g.return(9);
            if (!ret.done || ret.value !== 9 || closed !== 1) return 0;
            for (const x of new Group().values()) { if (x === 2) break; }
            const [first] = iterable;
            const [a, b] = data.values();
            return first + a + b + 10 * closed;
        }
    "#,
    );
    number(&mut realm, "main", 39.);
}
