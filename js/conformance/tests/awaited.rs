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
#[ignore = "object coercion through ToPrimitive is awaited"]
fn awaited_primitive_conversion() {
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
#[ignore = "bounded append fuel is awaited"]
fn awaited_append_fuel() {
    let cases = [
        "const a=[];for(let i=0;i<1415;i++)a.push(i);return a.length",
        "return JSON.parse('['+'0,'.repeat(1414)+'0]').length",
        "const a=new Map();for(let i=0;i<1415;i++)a.set(i,i);return a.size",
        "const a=new Set();for(let i=0;i<1415;i++)a.add(i);return a.size",
        "const a={};for(let i=0;i<1415;i++)a['k'+i]=i;return 1+a.k1414",
    ];
    let observed = cases.map(|body| js(body, &Shape::Number, Limits::default()));
    assert_eq!(observed, cases.map(|_| settled(Value::Number(1415.))));
}

#[test]
#[ignore = "turn-wide rollback or admission for snapshot holders is awaited"]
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
    init.emit(StoreGlobal, &[2, 4]);
    init.emit(LoadUndef, &[3]);
    init.emit(Return, &[3]);
    let read = function("read", 1, &[(LoadGlobal, &[0, 2]), (Return, &[0])]);
    let mut functions = vec![init, read];
    functions.extend(callbacks);
    let mut artifact = BytecodeArtifact::new(functions);
    artifact.globals = 3;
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
            &[(LoadInt, &[0, 7]), (StoreGlobal, &[2, 0]), (Return, &[0])],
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
#[ignore = "collection compaction under churn is awaited"]
fn awaited_collection_charge_tracks_live_rows() {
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
    assert!(
        charge[7] <= charge[0] + 16 * 1024,
        "charged bytes at 1–8 batches: {charge:?}"
    );
}

#[test]
#[ignore = "reusing or uncharging handle slots across size classes is awaited"]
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
#[ignore = "shape registration independent of the previous turn's fuel is awaited"]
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
#[ignore = "engine errors independent of overwritten global constructors are awaited"]
fn awaited_intrinsic_error_stays_catchable() {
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
#[ignore = "typed or informative thrown errors at the host door are awaited"]
fn awaited_thrown_error_reports_its_name_and_message() {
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
#[ignore = "verification of reserved compiler globals is awaited"]
fn awaited_verifier_checks_compiler_global_roles() {
    let init = function(
        "__init__",
        1,
        &[(LoadUndef, &[0]), (StoreGlobal, &[2, 0]), (Return, &[0])],
    );
    let mut artifact = BytecodeArtifact::new(vec![init]);
    artifact.globals = 5;
    assert!(
        Realm::verify_bytecode(&artifact.encode()).is_err(),
        "the initializer may overwrite the compiler's global object with undefined"
    );
}

#[test]
#[ignore = "normal callback argument placement for PromiseThen is awaited"]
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
#[ignore = "normal callback argument placement for finalization is awaited"]
fn awaited_cleanup_passes_the_held_value_as_an_argument() {
    let mut realm = cleanup_realm(vec![function(
        "",
        2,
        &[(StoreGlobal, &[2, 1]), (Return, &[1])],
    )]);
    let turn = realm.step_task(&mut LocalHost);
    assert_eq!(
        call(&mut realm, "read", &Shape::Number),
        settled(Value::Number(7.)),
        "cleanup turn: {turn:?}"
    );
}
