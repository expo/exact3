use exact_js_conformance::{module, LocalHost};
use exact_js_syntax::Mode;
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, Shape, Value};

#[test]
fn seeded_iterator_from_and_consumers_follow_the_iterator_record() {
    let source = r#"
        export function run(size, extra) {
            let calls = 0;
            let returned = 0;
            const source = {
                next() {
                    const current = calls++;
                    if (extra) calls++;
                    return {value: current + 1, done: current >= size};
                },
                return() { returned++; return {done: true}; }
            };
            const wrapped = Iterator.from(source);
            if (!(wrapped instanceof Iterator) || Iterator.from(wrapped) !== wrapped) return false;
            const values = wrapped.toArray();
            if (values.length !== size) return false;
            if (values[0] !== 1 || values[size - 1] !== size || calls !== size + 1 || returned !== 0) return false;
            calls = 0;
            const first = Iterator.prototype.find.call(source, (value, index) => value === 3 && index === 2);
            if (first !== 3 || calls !== 3 || returned !== 1) return false;
            const sum = Iterator.from([2, 4, 6]).reduce((acc, value, index) => acc + value + index);
            if (sum !== 15) return false;
            calls = 0;
            let visits = 0;
            Iterator.from(source).forEach((value, index) => {
                if (value !== index + 1) throw Error('iterator index');
                visits++;
            });
            if (visits !== size || calls !== size + 1) return false;
            calls = 0;
            if (!Iterator.from(source).every(x => x > 0) || calls !== size + 1) return false;
            calls = 0;
            if (!Iterator.from(source).some(x => x === size) || calls !== size || returned !== 2) return false;
            let rejected = false;
            try { new Iterator(); } catch (e) { rejected = e instanceof TypeError; }
            return rejected && Iterator.from('ab').toArray().join() === 'a,b';
        }
    "#;
    let mut realm = module(source, Mode::Module, Limits::default()).unwrap();
    for size in [8., 64., 512.] {
        for seed in [false, true] {
            let start = std::time::Instant::now();
            let actual = realm.start_call(
                "run",
                &[Value::Number(size), Value::Bool(seed)],
                &[Shape::Number, Shape::Bool],
                &Shape::Bool,
                &mut LocalHost,
            );
            println!("{size} elements, seed {seed}: {:?}", start.elapsed());
            assert_eq!(actual, CallOutcome::Settled(Ok(Value::Bool(!seed))));
        }
    }
}

#[test]
fn seeded_lazy_iterator_helpers_advance_and_close_their_source_once() {
    let source = r#"
        let produced = 0, closes = 0;
        const input = {
            next() { return { value: ++produced, done: false }; },
            return() { closes++; return { done: true }; }
        };
        const pipeline = Iterator.from(input)
            .map((x, index) => x + index)
            .filter(x => x % 4 === 1)
            .drop(1)
            .take(2);
        export function idle() { return produced === 0 && closes === 0; }
        export function advance() { return pipeline.next().value; }
        export function finish() {
            return pipeline.next().done && produced === 5 && closes === 1 && pipeline.next().done;
        }
    "#;
    let mut realm = module(source, Mode::Module, Limits::default()).unwrap();
    let call = |realm: &mut exact_js_vm::Realm, export, shape| {
        realm.start_call(export, &[], &[], shape, &mut LocalHost)
    };
    assert_eq!(
        call(&mut realm, "idle", &Shape::Bool),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
    assert_eq!(
        call(&mut realm, "advance", &Shape::Number),
        CallOutcome::Settled(Ok(Value::Number(5.)))
    );
    let snapshot = realm.snapshot().unwrap();
    let mut fork = exact_js_vm::Realm::fork(&snapshot).unwrap();
    let image = exact_js_vm::Realm::encode_snapshot(&snapshot);
    let mut decoded = exact_js_vm::Realm::from_checkpoint(&image, Limits::default()).unwrap();
    for realm in [&mut realm, &mut fork, &mut decoded] {
        assert_eq!(
            call(realm, "advance", &Shape::Number),
            CallOutcome::Settled(Ok(Value::Number(9.)))
        );
        assert_eq!(
            call(realm, "finish", &Shape::Bool),
            CallOutcome::Settled(Ok(Value::Bool(true)))
        );
    }
}

#[test]
fn seeded_concat_opens_each_source_once_and_replays_the_active_iterator() {
    let source = r#"
        let combined, gets, opens, reads, closes;
        export function prepare(size, early) {
            gets = opens = reads = closes = 0;
            const input = [];
            for (let i = 0; i < size; i++) input.push({
                get [Symbol.iterator]() {
                    gets++;
                    return function() {
                        opens++;
                        let step = 0;
                        return {
                            next() { reads++; return { done: step++ > 0, value: i }; },
                            return() { closes++; return { done: true }; }
                        };
                    };
                }
            });
            combined = Iterator.concat(...input);
            if (early) combined.next();
            return gets === size && opens === 0 && reads === 0 && closes === 0;
        }
        export function advance() { return combined.next().value; }
        export function finish() {
            combined.return();
            return combined.next().done && opens === 2 && reads === 3 && closes === 1;
        }
    "#;
    let call = |realm: &mut exact_js_vm::Realm, export, shape| {
        realm.start_call(export, &[], &[], shape, &mut LocalHost)
    };
    for size in [8., 64.] {
        for early in [false, true] {
            let mut realm = module(source, Mode::Module, Limits::default()).unwrap();
            let started = std::time::Instant::now();
            assert_eq!(
                realm.start_call(
                    "prepare",
                    &[Value::Number(size), Value::Bool(early)],
                    &[Shape::Number, Shape::Bool],
                    &Shape::Bool,
                    &mut LocalHost
                ),
                CallOutcome::Settled(Ok(Value::Bool(!early)))
            );
            println!("{size} inputs, early {early}: {:?}", started.elapsed());
            if early {
                continue;
            }
            assert_eq!(
                call(&mut realm, "advance", &Shape::Number),
                CallOutcome::Settled(Ok(Value::Number(0.)))
            );
            let snapshot = realm.snapshot().unwrap();
            let mut fork = exact_js_vm::Realm::fork(&snapshot).unwrap();
            let mut decoded = exact_js_vm::Realm::from_checkpoint(
                &exact_js_vm::Realm::encode_snapshot(&snapshot),
                Limits::default(),
            )
            .unwrap();
            for current in [&mut realm, &mut fork, &mut decoded] {
                assert_eq!(
                    call(current, "advance", &Shape::Number),
                    CallOutcome::Settled(Ok(Value::Number(1.)))
                );
                assert_eq!(
                    call(current, "finish", &Shape::Bool),
                    CallOutcome::Settled(Ok(Value::Bool(true)))
                );
            }
        }
    }
}

#[test]
fn seeded_iterator_includes_and_join_preserve_effect_order() {
    let source = r#"
        export function run(){
            let gets = 0, pulls = 0, closes = 0;
            const source = {
                get next(){ gets++; return function(){
                    const index = pulls++;
                    return {done: index > 2, get value(){if (index === 0) throw 19; return NaN}};
                } },
                return(){ closes++; return {} }
            };
            if (!Iterator.prototype.includes.call(source, NaN, 1) || gets !== 1 || pulls !== 2 || closes !== 1) return false;
            try { Iterator.prototype.join.call(source, {toString(){throw 27}}); }
            catch(e) { if (e !== 27) return false; }
            return gets === 1 && closes === 2 && ['a', null, undefined, 'b'].values().join('|') === 'a|||b';
        }
    "#;
    let mut realm = module(source, Mode::Module, Limits::default()).unwrap();
    assert_eq!(
        realm.start_call("run", &[], &[], &Shape::Bool, &mut LocalHost),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
}

#[test]
fn seeded_windows_keep_one_cursor_and_publish_independent_arrays() {
    let source = r#"
        export function run(width, extra) {
            let reads = 0, closes = 0;
            const source = {
                next() { return {done: false, value: reads++}; },
                return() { closes++; return {}; }
            };
            const windows = Iterator.prototype.windows.call(source, width);
            const first = windows.next().value;
            first[1] = -1;
            if (extra) windows.next();
            const second = windows.next().value;
            windows.return();
            return reads === width + 1 && closes === 1 && first !== second &&
                second.length === width && second[0] === 1 && second[width - 1] === width &&
                windows.next().done && [2,3].values().chunks(width).next().value.join() === '2,3' &&
                [2,3].values().windows(width, 'allow-partial').next().value.join() === '2,3';
        }
    "#;
    let mut realm = module(source, Mode::Module, Limits::default()).unwrap();
    for width in [8., 64.] {
        for extra in [false, true] {
            let started = std::time::Instant::now();
            let before = realm.fuel_spent();
            let answer = realm.start_call(
                "run",
                &[Value::Number(width), Value::Bool(extra)],
                &[Shape::Number, Shape::Bool],
                &Shape::Bool,
                &mut LocalHost,
            );
            println!(
                "width {width}, extra {extra}: {} fuel in {:?}",
                realm.fuel_spent() - before,
                started.elapsed()
            );
            assert_eq!(answer, CallOutcome::Settled(Ok(Value::Bool(!extra))));
        }
    }
}

#[test]
fn seeded_zip_reads_each_live_input_once_and_closes_in_reverse_order() {
    let source = r#"
        export function run(size, seed) {
            let reads = 0, closed = '';
            const sources = [], keyed = {};
            for (let i = 0; i < size; i++) {
                let row = 0;
                sources.push({
                    next() { reads++; return {done: row >= 2, value: row++ + i}; },
                    return() { closed += i + ','; return {}; }
                });
                keyed['k' + i] = [i, i + 1];
            }
            const zipped = Iterator.zip(sources);
            const first = zipped.next().value;
            if (seed) zipped.next();
            const second = zipped.next().value;
            zipped.return();
            const result = Array.from(Iterator.zipKeyed(keyed, {mode:'strict'}));
            let expected = '';
            for (let i = size - 1; i >= 0; i--) expected += i + ',';
            return reads === size * 2 && closed === expected && first !== second &&
                first[size - 1] === size - 1 && second[size - 1] === size &&
                result.length === 2 && Object.getPrototypeOf(result[0]) === null &&
                result[1]['k' + (size - 1)] === size;
        }
    "#;
    let mut realm = module(source, Mode::Module, Limits::default()).unwrap();
    for size in [8., 64.] {
        for seed in [false, true] {
            let started = std::time::Instant::now();
            let before = realm.fuel_spent();
            let answer = realm.start_call(
                "run",
                &[Value::Number(size), Value::Bool(seed)],
                &[Shape::Number, Shape::Bool],
                &Shape::Bool,
                &mut LocalHost,
            );
            println!(
                "zip width {size}, seed {seed}: {} fuel in {:?}",
                realm.fuel_spent() - before,
                started.elapsed()
            );
            assert_eq!(answer, CallOutcome::Settled(Ok(Value::Bool(!seed))));
        }
    }
}

#[test]
fn counted_lazy_pipeline_consumes_only_the_requested_prefix() {
    let source = r#"
        export function run(size, seed) {
            let pulls = 0, maps = 0, predicates = 0, closes = 0;
            const input = {
                next() { return { value: pulls++, done: false }; },
                return() { closes++; return { done: true }; }
            };
            const values = Iterator.from(input).map((value, index) => {
                maps++;
                if (value !== index) throw Error('map index');
                return value;
            }).filter((value, index) => { predicates++; return value % 2 === 0 && value === index; })
              .drop(1).take(seed ? size + 1 : size).toArray();
            return values.length === size && values[size - 1] === size * 2 &&
                pulls === 2 * size + 1 && maps === pulls && predicates === pulls && closes === 1;
        }
    "#;
    let mut realm = module(source, Mode::Module, Limits::default()).unwrap();
    for size in [8., 64., 512.] {
        for seed in [false, true] {
            let start = std::time::Instant::now();
            let actual = realm.start_call(
                "run",
                &[Value::Number(size), Value::Bool(seed)],
                &[Shape::Number, Shape::Bool],
                &Shape::Bool,
                &mut LocalHost,
            );
            assert_eq!(actual, CallOutcome::Settled(Ok(Value::Bool(!seed))));
            println!("{size} requested, seed {seed}: {:?}", start.elapsed());
        }
    }
}

#[test]
fn seeded_flat_map_keeps_the_active_inner_iterator_and_closes_inside_out() {
    let source = r#"
        let order = 0, innerPulls = 0, outerPulls = 0;
        const input = {
            next() { return { value: ++outerPulls, done: false }; },
            return() { order = order * 10 + 2; return {}; }
        };
        const pipeline = Iterator.from(input).flatMap((value, index) => {
            if (value !== index + 1) throw Error('mapper index');
            return {
                next() { return { value: ++innerPulls, done: false }; },
                return() { order = order * 10 + 1; return {}; }
            };
        });
        export function first() { return pipeline.next().value; }
        export function finish(count, seed) {
            for (let i = 1; i < count + (seed ? 1 : 0); i++) pipeline.next();
            return pipeline.return().done && pipeline.next().done &&
                outerPulls === 1 && innerPulls === count && order === 12;
        }
        export function primitives() {
            let closed = 0;
            const source = {
                next() { return { value: 1, done: false }; },
                return() { closed++; return {}; }
            };
            try { Iterator.from(source).flatMap(() => 'text').next(); }
            catch (e) { return e instanceof TypeError && closed === 1; }
            return false;
        }
    "#;
    let mut realm = module(source, Mode::Module, Limits::default()).unwrap();
    let call =
        |realm: &mut exact_js_vm::Realm, export, args: &[Value], shapes: &[Shape], result| {
            realm.start_call(export, args, shapes, result, &mut LocalHost)
        };
    assert_eq!(
        call(&mut realm, "first", &[], &[], &Shape::Number),
        CallOutcome::Settled(Ok(Value::Number(1.)))
    );
    assert_eq!(
        call(&mut realm, "primitives", &[], &[], &Shape::Bool),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
    let checkpoint = exact_js_vm::Realm::encode_snapshot(&realm.snapshot().unwrap());
    for count in [8., 64., 512.] {
        for seed in [false, true] {
            let mut restored =
                exact_js_vm::Realm::from_checkpoint(&checkpoint, Limits::default()).unwrap();
            let start = std::time::Instant::now();
            assert_eq!(
                call(
                    &mut restored,
                    "finish",
                    &[Value::Number(count), Value::Bool(seed)],
                    &[Shape::Number, Shape::Bool],
                    &Shape::Bool,
                ),
                CallOutcome::Settled(Ok(Value::Bool(!seed)))
            );
            println!("{count} inner pulls, seed {seed}: {:?}", start.elapsed());
        }
    }
}

#[test]
fn seeded_take_and_drop_close_the_source_when_the_limit_throws() {
    use exact_js_conformance::{Case, Expect};
    for method in ["take", "drop"] {
        let body = format!(
            "let closed = 0;
             const source = {{next() {{ return {{done: true}} }}, return() {{ closed++; return {{}} }}}};
             Object.setPrototypeOf(source, Iterator.prototype);
             const marker = new Error('limit');
             let caught;
             try {{ source.{method}({{valueOf() {{ throw marker }}}}) }} catch (e) {{ caught = e }}
             return caught === marker && closed === 1"
        );
        let case = Case {
            body: &body,
            expect: Expect::Truth,
        };
        assert_eq!(case.run(), Ok(()), "{method}");
    }
}

#[test]
fn seeded_iterator_is_a_superclass_and_refuses_direct_construction() {
    use exact_js_conformance::{Case, Expect};
    let body = "class Child extends Iterator { next() { return {done: true, value: 7} } }
        const child = new Child();
        let refused = false;
        try { new Iterator() } catch (e) { refused = e instanceof TypeError }
        return child instanceof Iterator && Object.getPrototypeOf(child) === Child.prototype
            && typeof child.map === 'function' && child.toArray().length === 0 && refused";
    let case = Case {
        body,
        expect: Expect::Truth,
    };
    assert_eq!(case.run(), Ok(()));
}
