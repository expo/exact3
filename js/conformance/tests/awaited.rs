use exact_js_bridge::Bridge;
use exact_js_conformance::{module, LocalHost};
use exact_js_syntax::Mode;
use exact_js_vm::Realm;
use exact_js_vm_api::{
    bytecode::{Op::*, *},
    *,
};
use std::sync::Arc;

fn call(realm: &mut Realm, name: &str, shape: &Shape) -> CallOutcome {
    realm.start_call(name, &[], &[], shape, &mut LocalHost)
}

fn settled(value: Value) -> CallOutcome {
    CallOutcome::Settled(Ok(value))
}

fn js(body: &str, shape: &Shape, limits: Limits) -> CallOutcome {
    let source = format!("export function run(){{{body}}}");
    call(
        &mut module(&source, Mode::Module, limits).unwrap(),
        "run",
        shape,
    )
}

fn function(name: &str, registers: u32, code: &[(Op, &[u32])]) -> Function {
    let mut function = Function::new(name, registers);
    for &(op, operands) in code {
        function.emit(op, operands);
    }
    function
}

fn load(artifact: BytecodeArtifact, limits: Limits) -> Realm {
    let mut realm = Realm::new(limits, SessionInputs::default());
    realm
        .load(Realm::verify_bytecode(&artifact.encode()).unwrap())
        .unwrap();
    realm
}

#[test]
fn primitive_conversion_calls_value_of_and_to_string() {
    let cases = [
        ("return [1,2]+''", Shape::String, Value::str("1,2")),
        ("return [1]+1", Shape::String, Value::str("11")),
        (
            "return ({valueOf(){return 7}})==7",
            Shape::Bool,
            Value::Bool(true),
        ),
        (
            "const a={toString(){return 'a'}};return [{toString(){return 'b'}},a].sort()[0]===a",
            Shape::Bool,
            Value::Bool(true),
        ),
    ];
    let observed: Vec<_> = cases
        .iter()
        .map(|(body, shape, _)| js(body, shape, Limits::default()))
        .collect();
    assert_eq!(observed, cases.map(|(_, _, value)| settled(value)));
}

#[test]
fn seeded_json_array_publication_fits_default_fuel() {
    for n in [256, 2048] {
        let body = format!(
            "const a=JSON.parse('['+'0,'.repeat({})+'1]');return a.length+a[a.length-1]",
            n - 1
        );
        assert_eq!(
            js(&body, &Shape::Number, Limits::default()),
            settled(Value::Number((n + 1) as f64))
        );
    }
}

#[test]
fn seeded_error_stack_survives_rethrow_and_checkpoint() {
    let source = "
        let error;
        function make() { return new TypeError('details'); }
        export function write() { error = make(); return error.stack; }
        export function read() { try { throw error; } catch (e) { return e.stack; } }
    ";
    let mut r = module(source, Mode::Module, Limits::default()).unwrap();
    let answer = call(&mut r, "write", &Shape::String);
    let CallOutcome::Settled(Ok(stack)) = &answer else {
        panic!("expected a stack string");
    };
    let stack = stack.as_str().expect("stack text");
    assert!(stack.starts_with("TypeError: details\n    at function "));
    assert!(stack.contains(" (pc "));
    let image = Realm::encode_snapshot(&r.snapshot().unwrap());
    let mut restored = Realm::from_checkpoint(&image, Limits::default()).unwrap();
    assert_eq!(call(&mut r, "read", &Shape::String), answer);
    assert_eq!(call(&mut restored, "read", &Shape::String), answer);
}

#[test]
fn seeded_thrown_values_cross_the_door() {
    let source = "
        function fail(){
            const error = new TypeError('details');
            error.answer = 7;
            Object.defineProperty(error, 'accessor', {get: () => { throw 42 }});
            throw error;
        }
        export function run(){ fail() }
        export async function reject(){ fail() }
        export function primitive(){ throw 42 }
        export function abort(){ while(true){} }
    ";
    let make = || module(source, Mode::Module, Limits::default()).unwrap();
    let mut realm = make();
    let mut other = make();
    for export in ["run", "reject"] {
        let result = call(&mut realm, export, &Shape::Unit);
        let CallOutcome::Settled(Err(Failure::Thrown(Thrown {
            text,
            handle: Some(handle),
        }))) = result
        else {
            panic!("the door discarded the value: {result:?}");
        };
        assert_eq!(text, "TypeError: details");
        assert!(other
            .read_thrown(&handle, Some("answer"), &Shape::Number)
            .is_err());
        assert!(other.release_thrown(&handle).is_err());
        assert!(realm.snapshot().is_err());
        realm.share_buffer(Arc::from(vec![0; 512 * 1024])).unwrap();
        assert_eq!(
            realm.read_thrown(&handle, Some("answer"), &Shape::Number),
            Ok(Some(Value::Number(7.)))
        );
        assert_eq!(
            realm.read_thrown(&handle, Some("absent"), &Shape::Number),
            Ok(None)
        );
        assert!(
            matches!(realm.read_thrown(&handle, Some("accessor"), &Shape::Unit), Err(Failure::Refused(e)) if e.code == "ThrownAccessor")
        );
        realm.release_thrown(&handle).unwrap();
        assert!(realm
            .read_thrown(&handle, Some("answer"), &Shape::Number)
            .is_err());
        assert!(realm.snapshot().is_ok());
    }
    let CallOutcome::Settled(Err(Failure::Thrown(Thrown {
        text,
        handle: Some(handle),
    }))) = call(&mut realm, "primitive", &Shape::Unit)
    else {
        panic!("primitive throw did not retain its value");
    };
    assert_eq!(text, "42");
    assert_eq!(
        realm.read_thrown(&handle, None, &Shape::Number),
        Ok(Some(Value::Number(42.)))
    );
    assert_eq!(
        call(&mut realm, "abort", &Shape::Unit),
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Fuel)))
    );
    assert!(realm.release_thrown(&handle).is_err());
}

#[test]
fn seeded_error_stack_accessor_reads_its_receivers_private_stack() {
    let source = r#"
        export function run(depth, seed) {
            function descend(n) { return n ? descend(n - 1) : new TypeError('stable'); }
            const error = descend(depth);
            const desc = Object.getOwnPropertyDescriptor(Error.prototype, 'stack');
            if (!desc || desc.enumerable || !desc.configurable ||
                typeof desc.get !== 'function' || typeof desc.set !== 'function' ||
                Object.hasOwn(error, 'stack')) return false;
            const first = desc.get.call(error);
            const lines = first.split('\n').length;
            const fake = Object.create(error);
            if (desc.get.call(fake) !== undefined || fake.stack !== undefined) return false;
            error.message = 'changed';
            error.stack = 'override';
            if (error.stack !== 'override' || desc.get.call(error) !== first) return false;
            delete error.stack;
            let rejected = false;
            try { error.stack = 7; } catch (e) { rejected = e instanceof TypeError; }
            return rejected && error.stack === first && first.startsWith('TypeError: stable\n') &&
                lines <= (seed ? 1 : 33);
        }
    "#;
    let mut realm = module(source, Mode::Module, Limits::default()).unwrap();
    for depth in [4., 32., 256.] {
        for seed in [false, true] {
            let start = std::time::Instant::now();
            assert_eq!(
                realm.start_call(
                    "run",
                    &[Value::Number(depth), Value::Bool(seed)],
                    &[Shape::Number, Shape::Bool],
                    &Shape::Bool,
                    &mut LocalHost,
                ),
                settled(Value::Bool(!seed))
            );
            println!("depth {depth}, seed {seed}: {:?}", start.elapsed());
        }
    }
}

#[test]
fn seeded_dense_and_collection_append_fuel() {
    let cases = [
        "const a=[];for(let i=0;i<1415;i++)a.push(i);return a.length",
        "const a=new Map();for(let i=0;i<1415;i++)a.set(i,i);return a.size",
        "const a=new Set();for(let i=0;i<1415;i++)a.add(i);return a.size",
    ];
    let observed = cases.map(|body| js(body, &Shape::Number, Limits::default()));
    assert_eq!(observed, cases.map(|_| settled(Value::Number(1415.))));
}

#[test]
#[ignore = "indexed dictionary lookup is awaited"]
fn awaited_dictionary_append_fuel() {
    assert_eq!(
        js(
            "const a={};for(let i=0;i<1415;i++)a['k'+i]=i;return 1+a.k1414",
            &Shape::Number,
            Limits::default()
        ),
        settled(Value::Number(1415.))
    );
}

#[test]
fn awaited_snapshot_holder_preserves_the_turn() {
    let init = function(
        "init",
        2,
        &[
            (LoadInt, &[0, 4]),
            (NewCell, &[1, 0]),
            (StoreGlobal, &[0, 1]),
            (StoreGlobal, &[1, 0]),
            (Return, &[0]),
        ],
    );
    let write = function(
        "write",
        2,
        &[
            (LoadInt, &[0, 8]),
            (StoreGlobal, &[1, 0]),
            (LoadGlobal, &[1, 0]),
            (StoreCell, &[1, 0]),
            (Return, &[0]),
        ],
    );
    let read = function("read", 1, &[(LoadGlobal, &[0, 1]), (Return, &[0])]);
    let mut artifact = BytecodeArtifact::new(vec![init, write, read]);
    artifact.globals = 2;
    let mut realm = load(
        artifact,
        Limits {
            snapshot_holder_bytes: 16383,
            ..Limits::default()
        },
    );
    assert_eq!(
        call(&mut realm, "init", &Shape::Number),
        settled(Value::Number(4.))
    );
    match realm.snapshot() {
        Ok(_pin) => {
            let result = call(&mut realm, "write", &Shape::Number);
            if matches!(&result, CallOutcome::Settled(Err(Failure::Refused(e))) if e.code == "SnapshotBudget")
            {
                assert_eq!(
                    call(&mut realm, "read", &Shape::Number),
                    settled(Value::Number(4.))
                );
            } else {
                assert_eq!(result, settled(Value::Number(8.)));
                assert_eq!(
                    call(&mut realm, "read", &Shape::Number),
                    settled(Value::Number(8.))
                );
            }
        }
        Err(e) if e.code == "SnapshotBudget" => {
            assert_eq!(
                call(&mut realm, "read", &Shape::Number),
                settled(Value::Number(4.))
            );
            assert_eq!(
                call(&mut realm, "write", &Shape::Number),
                settled(Value::Number(8.))
            );
        }
        Err(error) => panic!("snapshot admission: {error:?}"),
    }
}

#[test]
#[ignore = "draining after a throwing microtask is awaited"]
fn awaited_microtask_failure_keeps_later_jobs() {
    let mut realm = module(
        "let n=0; export function run(){queueMicrotask(()=>{throw 'job'});queueMicrotask(()=>{n=1});return 7} export function count(){return n}",
        Mode::Module,
        Limits::default(),
    ).unwrap();
    let answer = call(&mut realm, "run", &Shape::Number);
    // Work the repair keeps queued runs in later turns, which report the
    // job's error.
    let reported = drain(&mut realm);
    let count = call(&mut realm, "count", &Shape::Number);
    assert_eq!(
        (answer, count, reported),
        (
            settled(Value::Number(7.)),
            settled(Value::Number(1.)),
            vec![Failure::Thrown("job".into())]
        )
    );
}

/// Every failure the next few task turns report.
fn drain(realm: &mut Realm) -> Vec<Failure> {
    (0..4)
        .filter_map(|_| realm.step_task(&mut LocalHost).failed)
        .collect()
}

fn cleanup_realm(callbacks: Vec<Function>) -> Realm {
    let mut init = function("init", 5, &[(LoadInt, &[4, 7])]);
    for i in 0..callbacks.len() as u32 {
        init.emit(NewObject, &[0, 0]);
        init.emit(NewClosure, &[1, i + 2, 0, 0]);
        init.emit(NewFinalizationRegistry, &[2, 1]);
        init.emit(FinalizationRegister, &[2, 0, 4]);
        init.emit(StoreGlobal, &[i, 2]);
    }
    init.emit(LoadInt, &[4, 0]);
    init.emit(StoreGlobal, &[5, 4]);
    init.emit(LoadUndef, &[3]);
    init.emit(Return, &[3]);
    let read = function("read", 1, &[(LoadGlobal, &[0, 5]), (Return, &[0])]);
    let mut functions = vec![init, read];
    functions.extend(callbacks);
    let mut artifact = BytecodeArtifact::new(functions);
    artifact.globals = 6;
    artifact.required_units |= BuiltinUnit::WeakRef as u32;
    let mut realm = load(artifact, Limits::default());
    assert_eq!(call(&mut realm, "init", &Shape::Unit), settled(Value::Unit));
    realm.share_buffer(Arc::from(vec![0u8; 300_000])).unwrap();
    realm
}

#[test]
#[ignore = "continuing a cleanup batch after a callback throws is awaited"]
fn awaited_cleanup_failure_keeps_later_callbacks() {
    let mut realm = cleanup_realm(vec![
        function("", 2, &[(LoadInt, &[0, 1]), (Throw, &[0])]),
        function(
            "",
            2,
            &[(LoadInt, &[0, 7]), (StoreGlobal, &[5, 0]), (Return, &[0])],
        ),
    ]);
    let reported = drain(&mut realm);
    assert_eq!(
        (call(&mut realm, "read", &Shape::Number), reported),
        (
            settled(Value::Number(7.)),
            vec![Failure::Thrown("1".into())]
        )
    );
}

#[test]
fn seeded_collection_charge_tracks_live_rows() {
    let source = "
        const map=new Map(), set=new Set(); let i=0;
        export function churn(){
            for(let end=i+512;i<end;i++){
                map.set(i,i);set.add(i);
                if(i%2===0){map.delete(i);set.delete(i)}else{map.clear();set.clear()}
            }
            return map.size+set.size;
        }";
    let mut realm = module(
        source,
        Mode::Module,
        Limits {
            call_fuel: 100_000_000,
            ..Limits::default()
        },
    )
    .unwrap();
    let mut charge = Vec::new();
    for _ in 0..8 {
        assert_eq!(
            call(&mut realm, "churn", &Shape::Number),
            settled(Value::Number(0.))
        );
        charge.push(realm.charged_bytes());
    }
    eprintln!("charged bytes at 1–8 batches: {charge:?}");
    assert!(
        charge[7] <= charge[0] + 16 * 1024,
        "charged bytes at 1–8 batches: {charge:?}"
    );
}

#[test]
fn seeded_collection_cursors_survive_deletion_clear_and_reinsertion() {
    for size in [8, 64] {
        let body = format!(
            "const map = new Map(), set = new Set();
             for (let i=0; i<{size}; i++) {{ map.set(i, i); set.add(i); }}
             const keys = map.keys(), values = set.values();
             if (keys.next().value !== 0 || values.next().value !== 0) return false;
             for (let i=0; i<{size} - 1; i++) {{ map.delete(i); set.delete(i); }}
             if (keys.next().value !== {size} - 1 || values.next().value !== {size} - 1) return false;
             const seen=[];
             map.forEach((value) => {{
                seen.push(value);
                if (value === {size} - 1) {{ map.clear(); map.set(0, 0); }}
             }});
             set.clear(); set.add(0);
             if (seen.join(',') !== '{},0') return false;
             if (keys.next().value !== 0 || values.next().value !== 0) return false;
             if (!keys.next().done || !values.next().done) return false;
             map.set(1, 1); set.add(1);
             return keys.next().done && values.next().done",
            size - 1
        );
        assert_eq!(
            js(&body, &Shape::Bool, Limits::default()),
            settled(Value::Bool(true))
        );
    }
}

#[test]
fn awaited_handle_charge_releases_other_size_classes() {
    const HANDLES: u32 = 4096;
    let mut cells = Function::new("cells", HANDLES + 16);
    let mut closures = Function::new("closures", HANDLES + 16);
    for register in 16..HANDLES + 16 {
        cells.emit(NewCell, &[register, 0]);
        closures.emit(NewClosure, &[register, 2, 0, 15]);
    }
    cells.emit(Return, &[0]);
    closures.emit(Return, &[0]);
    let mut captures = function("", 1, &[(Return, &[0])]);
    captures.upvalues = 15;
    let artifact = BytecodeArtifact::new(vec![cells, closures, captures]);
    let measure = |prime| {
        let mut realm = load(artifact.clone(), Limits::default());
        if prime {
            assert_eq!(
                call(&mut realm, "cells", &Shape::Unit),
                settled(Value::Unit)
            );
        }
        realm
            .share_buffer(Arc::from(vec![0u8; 1024 * 1024]))
            .unwrap();
        assert_eq!(
            call(&mut realm, "closures", &Shape::Unit),
            settled(Value::Unit)
        );
        realm.charged_bytes()
    };
    let fresh = measure(false);
    let used = measure(true);
    assert!(
        used <= fresh + 16 * 1024,
        "fresh charge {fresh}, after other class {used}"
    );
}

#[test]
fn awaited_shape_registration_has_its_own_fuel() {
    let source = "let keep={a:7}; export function run(){return keep.a}";
    let mut probe = module(source, Mode::Module, Limits::default()).unwrap();
    let before = probe.fuel_spent();
    assert_eq!(
        call(&mut probe, "run", &Shape::Number),
        settled(Value::Number(7.))
    );
    let mut realm = module(
        source,
        Mode::Module,
        Limits {
            call_fuel: probe.fuel_spent() - before,
            ..Limits::default()
        },
    )
    .unwrap();
    assert_eq!(
        call(&mut realm, "run", &Shape::Number),
        settled(Value::Number(7.))
    );
    let shape = Shape::Record(vec![("field".repeat(60_000), Shape::Number)]);
    let result = Bridge::register_shape(&mut realm, &shape);
    assert_eq!((result, realm.is_retired()), (Ok(()), false));
}

#[test]
fn intrinsic_error_stays_catchable() {
    assert_eq!(
        js(
            "globalThis.TypeError=5;try{null.x}catch(e){return e.name==='TypeError'}return false",
            &Shape::Bool,
            Limits::default()
        ),
        settled(Value::Bool(true))
    );
}

#[test]
fn thrown_error_reports_its_name_and_message() {
    // Any text that names both the constructor and the message.
    let outcome = js(
        "throw new TypeError('bad answer')",
        &Shape::Unit,
        Limits::default(),
    );
    assert!(
        matches!(&outcome, CallOutcome::Settled(Err(Failure::Thrown(t))) if t.contains("TypeError") && t.contains("bad answer")),
        "{outcome:?}"
    );
}

#[test]
fn seeded_the_initializer_publishes_reserved_globals_once() {
    // A hand-written initializer with no guard of its own: the realm's state
    // refuses its second run, and a store from any other function.
    let publish = |slots: &[u32]| {
        let mut code: Vec<(Op, &[u32])> = Vec::new();
        for slot in slots {
            code.push((NewObject, &[0, 0]));
            code.push((
                StoreGlobal,
                match slot {
                    2 => &[2, 0],
                    3 => &[3, 0],
                    _ => &[4, 0],
                },
            ));
        }
        code.push((LoadUndef, &[0]));
        code.push((Return, &[0]));
        function("__init__", 1, &code)
    };
    let artifact = |init: Function, later: &[(Op, &[u32])]| {
        let mut artifact = BytecodeArtifact::new(vec![init, function("later", 1, later)]);
        artifact.globals = 5;
        artifact
    };
    let refused = |outcome: &CallOutcome| matches!(outcome, CallOutcome::Settled(Err(Failure::Refused(r))) if r.code == "ReservedGlobal");
    let moved: &[(Op, &[u32])] = &[(LoadUndef, &[0]), (Return, &[0])];
    let mut realm = load(artifact(publish(&[2, 3, 4]), moved), Limits::default());
    assert_eq!(
        call(&mut realm, "__init__", &Shape::Unit),
        settled(Value::Unit)
    );
    let again = call(&mut realm, "__init__", &Shape::Unit);
    assert!(refused(&again) && realm.is_retired(), "{again:?}");
    for slot in 2..=4 {
        let store: &[(Op, &[u32])] =
            &[(LoadUndef, &[0]), (StoreGlobal, &[slot, 0]), (Return, &[0])];
        // Before and after the initializer has run.
        for initialized in [false, true] {
            let mut realm = load(artifact(publish(&[2, 3, 4]), store), Limits::default());
            if initialized {
                call(&mut realm, "__init__", &Shape::Unit);
            }
            let outcome = call(&mut realm, "later", &Shape::Unit);
            assert!(refused(&outcome), "slot {slot}: {outcome:?}");
        }
    }
    // An initializer that allocates the three objects first and moves a
    // register before storing it verifies and runs, as it did before the rule.
    let legacy = function(
        "__init__",
        4,
        &[
            (NewObject, &[0, 0]),
            (NewObject, &[1, 0]),
            (NewObject, &[2, 0]),
            (Move, &[3, 0]),
            (StoreGlobal, &[2, 3]),
            (StoreGlobal, &[3, 1]),
            (StoreGlobal, &[4, 2]),
            (LoadUndef, &[0]),
            (Return, &[0]),
        ],
    );
    let mut realm = load(artifact(legacy, moved), Limits::default());
    assert_eq!(
        call(&mut realm, "__init__", &Shape::Unit),
        settled(Value::Unit)
    );
    // Out of order: slot 3 before slot 2.
    let mut realm = load(artifact(publish(&[3, 2, 4]), moved), Limits::default());
    assert!(refused(&call(&mut realm, "__init__", &Shape::Unit)));
}

#[test]
fn seeded_all_verified_artifacts_protect_the_reserved_global_slots() {
    for slot in 2..=4 {
        let mut artifact = BytecodeArtifact::new(vec![function(
            "run",
            1,
            &[(LoadUndef, &[0]), (StoreGlobal, &[slot, 0]), (Return, &[0])],
        )]);
        artifact.globals = 5;
        let Err(error) = Realm::verify_bytecode(&artifact.encode()) else {
            panic!("initializer-free artifact can write reserved global {slot}");
        };
        assert!(error.message.contains("reserved global"), "{error:?}");
    }
}

#[test]
fn awaited_promise_bytecode_calls_with_receiver_before_argument() {
    let main = function(
        "run",
        3,
        &[
            (NewPromise, &[0]),
            (LoadInt, &[1, 7]),
            (ResolvePromise, &[0, 1]),
            (NewClosure, &[1, 1, 0, 0]),
            (PromiseThen, &[2, 0, 1]),
            (Return, &[2]),
        ],
    );
    let callback = function("", 2, &[(Return, &[1])]);
    let mut realm = load(
        BytecodeArtifact::new(vec![main, callback]),
        Limits::default(),
    );
    assert_eq!(
        call(&mut realm, "run", &Shape::Number),
        settled(Value::Number(7.))
    );
}

#[test]
fn awaited_cleanup_passes_the_held_value_as_an_argument() {
    let mut realm = cleanup_realm(vec![function(
        "",
        2,
        &[(StoreGlobal, &[5, 1]), (Return, &[1])],
    )]);
    let turn = realm.step_task(&mut LocalHost);
    assert_eq!(
        call(&mut realm, "read", &Shape::Number),
        settled(Value::Number(7.)),
        "cleanup turn: {turn:?}"
    );
}

fn truth(body: &str) -> bool {
    js(body, &Shape::Bool, Limits::default()) == settled(Value::Bool(true))
}

fn async_truth(body: &str) -> bool {
    exact_js_conformance::Case {
        body,
        expect: exact_js_conformance::Expect::Async,
    }
    .run()
    .is_ok()
}

#[test]
#[ignore = "awaited: inherited-cache-invalidation"]
fn awaited_inherited_lookups_see_intrinsic_prototypes() {
    assert!(truth("return Object.create([1, 2]).toString() === '1,2'"));
}

#[test]
#[ignore = "awaited: json-depth"]
fn awaited_json_nests_past_sixty_four_levels() {
    assert!(truth("let v = 0; for (let i = 0; i < 100; i++) v = [v]; return JSON.parse(JSON.stringify(v)).length === 1"));
}

#[test]
#[ignore = "awaited: async-delegation"]
fn awaited_async_yield_star_over_a_sync_iterable_rejects_with_the_value() {
    assert!(async_truth("async function* g() { yield* [Promise.reject(new Error('boom'))] } g().next().then(() => $DONE('fulfilled'), e => $DONE(e.message === 'boom' ? undefined : e.name))"));
}

#[test]
#[ignore = "awaited: promise-adoption-order"]
fn awaited_returning_a_native_promise_takes_the_specified_jobs() {
    assert!(async_truth("const log = []; async function f() { return Promise.resolve() } f().then(() => log.push('f')); Promise.resolve().then(() => log.push(1)).then(() => log.push(2)).then(() => log.push(3)).then(() => $DONE(log.join() === '1,2,f,3' ? undefined : log.join()))"));
}

#[test]
#[ignore = "awaited: static-block-var-scope"]
fn awaited_static_block_vars_are_fresh_per_evaluation() {
    assert!(truth("const seen = []; for (let i = 0; i < 2; i++) { class C { static { var v; seen.push(v); v = i } } } return seen[1] === undefined"));
}

#[test]
#[ignore = "awaited: async-generator-return-order"]
fn awaited_async_generator_return_runs_finally_before_the_operand_then() {
    assert!(async_truth("const log = []; async function* g() { try { yield 1 } finally { log.push('finally') } } const it = g(); it.next().then(() => it.return({ then(r) { log.push('then'); r(1) } })).then(() => $DONE(log.join() === 'finally,then' ? undefined : log.join()), $DONE)"));
}

#[test]
#[ignore = "awaited: using-loop-heads"]
fn awaited_a_using_loop_head_disposes_each_binding() {
    assert!(truth("let n = 0; const r = {[Symbol.dispose]() { n++ }}; for (using x of [r, r]) {} return n === 2"));
}

#[test]
#[ignore = "awaited: object-literal-super"]
fn awaited_object_literal_methods_reach_super_through_the_literal() {
    assert!(truth("const o = { toString() { return super.toString() } }; return o.toString() === '[object Object]'"));
}
