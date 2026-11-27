use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_value::Shape;
use exact_js_vm::Realm;
use exact_js_vm_api::{CallOutcome, Failure, Host, HostArg, JsRealm, LimitKind, Limits, RequestId};
use exact_plan::Value;

struct Local;

impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request")
    }

    fn call_sync(
        &mut self,
        op: u32,
        _: Vec<HostArg>,
    ) -> Result<exact_js_vm_api::HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}

fn load(source: &str) -> Realm {
    let (_, program) =
        compile_and_verify::<Realm>(source, Mode::Module, &Default::default()).unwrap();
    let mut realm = Realm::new(Default::default(), Default::default());
    realm.load(program).unwrap();
    realm
}

#[test]
fn throwing_microtasks_leave_later_jobs_runnable() {
    let mut realm = load(
        r#"
        let count = 0;
        export function queue() {
            queueMicrotask(() => { count += 1; throw new Error('first'); });
            queueMicrotask(() => { count += 10; });
            queueMicrotask(() => { count += 100; throw new Error('second'); });
            queueMicrotask(() => { count += 1000; });
        }
        export function observed() { return count; }
    "#,
    );
    let result = realm.start_call("queue", &[], &[], &Shape::Unit, &mut Local);
    let CallOutcome::Settled(Err(Failure::Thrown(thrown))) = result else {
        panic!("expected the first microtask to throw: {result:?}");
    };
    assert_eq!(thrown.text, "Error: first");
    realm.release_thrown(&thrown.handle.unwrap()).unwrap();
    assert_eq!(
        realm.start_call("observed", &[], &[], &Shape::Number, &mut Local),
        CallOutcome::Settled(Ok(Value::Number(1111.)))
    );
}

#[test]
fn await_jobs_resume_pending_exports_after_checkpoint() {
    pending_after_checkpoint(
        r#"
        let release;
        const add = async (value) => await value + 2;
        class Counter {
            async add(value) { return this.plus + await add(value); }
            plus = 3;
        }
        export async function gather() {
            let total = 1;
            try {
                await new Promise((_, reject) => { release = reject; });
            } catch (e) {
                total += e instanceof RangeError && e.message === 'wake' ? 4 : 100;
            }
            return new Counter().add(total);
        }
        export function signal() { release(new RangeError('wake')); }
    "#,
        10.,
    );
}

#[test]
fn queued_generator_requests_resume_after_checkpoint() {
    pending_after_checkpoint(
        r#"
        let release;
        const gate = new Promise(resolve => { release = resolve; });
        async function* sequence() { yield await gate; yield 2; }
        const stream = sequence();
        export async function gather() {
            const first = stream.next(), second = stream.next();
            return (await first).value * 10 + (await second).value;
        }
        export function signal() { release(7); }
        "#,
        72.,
    );
}

fn pending_after_checkpoint(source: &str, answer: f64) {
    let mut realm = load(source);
    let CallOutcome::Pending(id) = realm.start_call("gather", &[], &[], &Shape::Number, &mut Local)
    else {
        panic!("await did not park the export")
    };
    let snapshot = realm.snapshot().unwrap();
    let mut fork = Realm::fork(&snapshot).unwrap();
    let encoded = Realm::encode_snapshot(&snapshot);
    let mut restored = Realm::from_checkpoint(&encoded, Default::default()).unwrap();
    let mut expected = None;
    for branch in [&mut realm, &mut fork, &mut restored] {
        assert_eq!(
            branch.start_call("signal", &[], &[], &Shape::Unit, &mut Local),
            CallOutcome::Settled(Ok(Value::Unit))
        );
        let result = branch.step_task(&mut Local);
        assert_eq!(result.failed, None);
        assert_eq!(result.settled, vec![(id, Ok(Value::Number(answer)))]);
        let reading = (
            branch.fuel_spent(),
            branch.charged_bytes(),
            Realm::encode_snapshot(&branch.snapshot().unwrap()).bytes,
        );
        assert_eq!(expected.get_or_insert_with(|| reading.clone()), &reading);
    }
}

#[test]
fn await_uses_the_remaining_turn_fuel() {
    let (_, program) = compile_and_verify::<Realm>(
        "export async function main(){let n=1; for(let i=0;i<6;i++) n += await i; return n;}",
        Mode::Module,
        &Default::default(),
    )
    .unwrap();
    let run = |limits| {
        let mut realm = Realm::new(limits, Default::default());
        realm.load(program.clone()).unwrap();
        let outcome = realm.start_call("main", &[], &[], &Shape::Number, &mut Local);
        (outcome, realm.fuel_spent())
    };
    let good = CallOutcome::Settled(Ok(Value::Number(16.)));
    let (outcome, fuel) = run(Limits::default());
    assert_eq!(outcome, good);
    assert_eq!(
        run(Limits {
            call_fuel: fuel,
            ..Limits::default()
        }),
        (good, fuel)
    );
    assert_eq!(
        run(Limits {
            call_fuel: fuel - 1,
            ..Limits::default()
        }),
        (
            CallOutcome::Settled(Err(Failure::Limit(LimitKind::Fuel))),
            fuel - 1
        )
    );
}

#[test]
fn async_generators_queue_and_for_await_closes_the_iterator() {
    let mut realm = load(
        r#"
        let closed = 0;
        async function* sequence() {
            try {
                yield Promise.resolve(await 3);
                yield 4;
            } finally {
                closed++;
            }
        }
        export async function main() {
            const g = sequence();
            const first = g.next();
            const second = g.return(Promise.resolve(9));
            const a = await first;
            const b = await second;
            if (a.value !== 3 || a.done || b.value !== 9 || !b.done || closed !== 1) return -1;
            let total = 0;
            for await (const n of sequence()) { total += n; break; }
            for await (const n of [Promise.resolve(4), 5]) { total += n; }
            return total + 10 * closed;
        }
    "#,
    );
    assert_eq!(
        realm.start_call("main", &[], &[], &Shape::Number, &mut Local),
        CallOutcome::Settled(Ok(Value::Number(32.)))
    );
}

#[test]
fn for_await_uses_promise_resolution_and_preserves_iterator_arguments() {
    let mut realm = load(
        r#"
        export async function main() {
            const error = new Error('constructor');
            const poison = Promise.resolve(1);
            let reads = 0;
            Object.defineProperty(poison, 'constructor', {get() { reads++; throw error; }});
            try { await poison; return -1; } catch (e) { if (e !== error) return -2; }
            try {
                for await (const item of [poison]) return -3;
            } catch (e) { if (e !== error) return -4; }

            let next = -1, close = -1, closed = 0;
            const iterable = { [Symbol.iterator]() {
                return {
                    next(...args) { next = args.length; return {value: 7, done: false}; },
                    return(...args) {
                        close = args.length;
                        return {value: {then(resolve) { closed++; resolve(0); }}, done: true};
                    }
                };
            }};
            let result;
            for await (const item of iterable) { result = item; break; }
            if (reads !== 2 || next !== 0 || close !== 0 || closed !== 1) return -5;
            return result;
        }
    "#,
    );
    assert_eq!(
        realm.start_call("main", &[], &[], &Shape::Number, &mut Local),
        CallOutcome::Settled(Ok(Value::Number(7.)))
    );
}

#[test]
fn async_from_sync_reactions_survive_checkpoints() {
    pending_after_checkpoint(
        r#"
        let reject;
        const pending = new Promise((_, fail) => { reject = fail; });
        const reason = new Error('rejected');
        let closed = 0;
        const iterable = { [Symbol.iterator]() {
            return {
                next() { return {value: pending, done: false}; },
                return() { closed++; throw new Error('close'); }
            };
        }};
        export async function gather() {
            try { for await (const item of iterable) return item; }
            catch (e) { return e === reason ? closed : -1; }
        }
        export function signal() { reject(reason); }
        "#,
        1.,
    );
}

#[test]
fn generator_return_closes_destructuring_before_the_outer_iterator() {
    let mut realm = load(
        r#"
        let log = 0;
        const inner = { [Symbol.iterator]() { return {
            next() { return {value: undefined, done: false}; },
            return() { log = log * 10 + 1; return null; }
        }; }};
        const outer = { [Symbol.iterator]() { return {
            next() { return {value: inner, done: false}; },
            return() { log = log * 10 + 2; return {done: true}; }
        }; }};
        async function* sequence() {
            let bound;
            for await ([bound = yield 7] of outer) { log = -10; }
        }
        export async function main() {
            const iterator = sequence();
            if ((await iterator.next()).value !== 7) return -1;
            try { await iterator.return(); return -2; }
            catch (e) { return e instanceof TypeError ? log : -3; }
        }
    "#,
    );
    assert_eq!(
        realm.start_call("main", &[], &[], &Shape::Number, &mut Local),
        CallOutcome::Settled(Ok(Value::Number(12.)))
    );
}

const JOBS: &str = r#"
    let count = 0;
    export function queue() {
        queueMicrotask(() => { count += 1; throw new Error('first'); });
        queueMicrotask(() => { count += 100; });
    }
    export function observed() { return count; }
"#;

fn queue_runs_every_job(source: &str) -> bool {
    let mut realm = load(source);
    let _ = realm.start_call("queue", &[], &[], &Shape::Unit, &mut Local);
    realm.start_call("observed", &[], &[], &Shape::Number, &mut Local)
        == CallOutcome::Settled(Ok(Value::Number(101.)))
}

#[test]
fn seeded_a_queue_that_stops_after_a_throw_is_refused() {
    assert!(queue_runs_every_job(JOBS));
    // The queue as an implementation that drops the job after a throw runs it.
    let anchor = "queueMicrotask(() => { count += 100; });";
    assert_eq!(JOBS.matches(anchor).count(), 1);
    assert!(!queue_runs_every_job(&JOBS.replace(anchor, "")));
}
