#![forbid(unsafe_code)]
use exact_js_compile::{compile_graph_for_authoring, compile_graph_with_provenance};
use exact_js_syntax::{
    modules::{link_with_prelude, Source},
    Options,
};
use exact_js_vm::{verify_with_units, Realm};
use exact_js_vm_api::*;

struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected request")
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected operation")
    }
}
fn build(
    name: &str,
    source: &str,
    prelude: &str,
    resolve: impl FnMut(&str, &str) -> Option<Source>,
) -> Result<bytecode::BytecodeArtifact, Vec<exact_js_syntax::Diagnostic>> {
    let graph = link_with_prelude(
        name,
        source,
        prelude,
        &Options {
            declared_locales: true,
            ..Default::default()
        },
        resolve,
    )?;
    compile_graph_with_provenance(&graph, &[]).map(|(code, _)| code)
}
fn run(r: &mut Realm, name: &str, shape: &Shape) -> CallOutcome {
    r.start_call(name, &[], &[], shape, &mut Local)
}
fn code(source: &str) -> bytecode::BytecodeArtifact {
    let graph = exact_js_syntax::modules::link("app.mjs", source, &Default::default(), |_, _| None)
        .unwrap();
    compile_graph_with_provenance(&graph, &[]).unwrap().0
}
/// The artifact of an author module, for the schedule authors select.
fn authored(source: &str) -> bytecode::BytecodeArtifact {
    let graph = exact_js_syntax::modules::link("app.mjs", source, &Default::default(), |_, _| None)
        .unwrap();
    compile_graph_for_authoring(&graph, &[]).unwrap().0
}
#[test]
fn seeded_feature_probe_reads_the_available_global() {
    let probe = code("export function probe(){return typeof structuredClone}");
    assert_eq!(
        probe.required_units & BuiltinUnit::StructuredClone as u32,
        0
    );
    // The probe does not link the unit; it reads the global a program that
    // names the unit has.
    for (named, answer) in [
        (BuiltinUnit::StructuredClone as u32, "function"),
        (0, "undefined"),
    ] {
        let mut p = probe.clone();
        p.required_units |= named;
        let mut realm = Realm::new(Default::default(), Default::default())
            .with_structured_clone(&exact_js_structured_clone::StructuredClone);
        realm
            .load(verify_with_units(&p.encode(), p.required_units).unwrap())
            .unwrap();
        assert_eq!(
            run(&mut realm, "probe", &Shape::String),
            CallOutcome::Settled(Ok(Value::str(answer)))
        );
    }
}
#[test]
fn seeded_side_effect_prelude_keeps_app_exports() {
    let p = build(
        "app.mjs",
        "export function f(){return 42}",
        "import 'setup';",
        |_, _| {
            Some(Source {
                name: "setup".into(),
                text: "".into(),
            })
        },
    )
    .unwrap();
    let mut r = Realm::new(Default::default(), Default::default());
    r.load(Realm::verify_bytecode(&p.encode()).unwrap())
        .unwrap();
    assert_eq!(
        run(&mut r, "f", &Shape::Number),
        CallOutcome::Settled(Ok(Value::Number(42.)))
    );
}
#[test]
fn seeded_typescript_imports_link_and_unsupported_declarations_name_a_replacement() {
    let p = build(
        "app.ts",
        "import {inc} from './dep.ts'; export function f():number {return inc(41)}",
        "",
        |_, _| {
            Some(Source {
                name: "dep.ts".into(),
                text: "export function inc(n:number):number{return n+1}".into(),
            })
        },
    )
    .unwrap();
    let mut r = Realm::new(Default::default(), Default::default());
    r.load(Realm::verify_bytecode(&p.encode()).unwrap())
        .unwrap();
    assert_eq!(
        run(&mut r, "f", &Shape::Number),
        CallOutcome::Settled(Ok(Value::Number(42.)))
    );
    for (source, feature, replacement) in [
        (
            "enum State { Ready }; export function f(){return State.Ready}",
            "enum",
            "as const",
        ),
        (
            "class A {constructor(public x:number){}}",
            "parameter property",
            "this.x = x",
        ),
    ] {
        let e = build("app.ts", source, "", |_, _| None).unwrap_err();
        assert!(
            e[0].message.contains(feature) && e[0].message.contains(replacement),
            "{e:?}"
        );
    }
}
fn provider_realm() -> Realm {
    let p = authored("export function locale() { return new Intl.Collator('en-GB').resolvedOptions().locale } export function calc(){return /a/.test('a') && new Uint8Array(1)[0]===0}");
    let mut r = Realm::with_builtins(
        Default::default(),
        Default::default(),
        &exact_js_typed_arrays::TypedArrays,
    )
    .with_intl(&exact_js_intl::EN_AND_GB)
    .with_regexp(&exact_js_regexp::RegExp);
    r.load(verify_with_units(&p.encode_for_authoring(), p.required_units).unwrap())
        .unwrap();
    r
}
#[test]
fn seeded_collation_preserves_the_negotiated_region() {
    assert_eq!(
        run(&mut provider_realm(), "locale", &Shape::String),
        CallOutcome::Settled(Ok(Value::str("en-GB")))
    );
}
#[test]
fn seeded_checkpoint_reopens_with_the_declared_providers() {
    let mut r = provider_realm();
    assert_eq!(
        run(&mut r, "calc", &Shape::Bool),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
    let image = Realm::encode_snapshot(&r.snapshot().unwrap());
    let providers = r.providers();
    drop(r);
    let mut reopened =
        Realm::from_checkpoint_with_providers(&image, Limits::default(), providers).unwrap();
    assert_eq!(
        run(&mut reopened, "calc", &Shape::Bool),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
}
fn throw_realm(source: &str) -> Realm {
    let p = code(source);
    let mut r = Realm::new(Default::default(), Default::default());
    r.load(verify_with_units(&p.encode(), p.required_units).unwrap())
        .unwrap();
    r
}

#[test]
fn two_hosts_get_the_same_outcomes_from_the_weak_reference_module() {
    let source = "let w; export function fail(){const o={}; w=new WeakRef(o); throw o}
        export function churn(){for(let i=0;i<1e5;i++)({}); return w.deref()===undefined}";
    let observe = |keep: bool| {
        let mut realm = throw_realm(source);
        let fail = run(&mut realm, "fail", &Shape::Unit);
        let held = keep.then_some(fail);
        let answer = match run(&mut realm, "churn", &Shape::Bool) {
            CallOutcome::Settled(result) => result.map_err(|e| realm.failure_message(&e)),
            other => panic!("expected a synchronous result: {other:?}"),
        };
        drop(held);
        (answer, realm.charged_bytes())
    };
    assert_eq!(observe(true), observe(false));
}

#[test]
fn thrown_root_charge_and_weak_reads_ignore_host_lifetimes() {
    // WeakRef is exposed by bytecode. Store the weak reference, throw its target,
    // then allocate 100,000 objects before reading the reference on the next call.
    use bytecode::{BytecodeArtifact, Function, Op::*};
    let mut fail = Function::new("fail", 2);
    fail.emit(NewObject, &[0, 0]);
    fail.emit(NewWeakRef, &[1, 0]);
    fail.emit(StoreGlobal, &[0, 1]);
    fail.emit(Throw, &[0]);
    let mut churn = Function::new("churn", 4);
    churn.emit(LoadInt, &[0, 100_000]);
    churn.emit(LoadInt, &[1, 1]);
    let head = churn.emit(NewObject, &[2, 0]);
    churn.emit(Sub, &[0, 0, 1]);
    churn.emit(CheckFuel, &[]);
    churn.emit(JumpIfTrue, &[0, head]);
    churn.emit(LoadGlobal, &[2, 0]);
    churn.emit(WeakRefDeref, &[2, 2]);
    churn.emit(LoadUndef, &[3]);
    churn.emit(StrictEq, &[0, 2, 3]);
    churn.emit(Return, &[0]);
    let mut artifact = BytecodeArtifact::new(vec![fail, churn]);
    artifact.required_units |= BuiltinUnit::WeakRef as u32;
    artifact.globals = 1;
    let make = || {
        let mut r = Realm::new(Default::default(), Default::default());
        r.load(Realm::verify_bytecode(&artifact.encode()).unwrap())
            .unwrap();
        r
    };
    let mut kept = make();
    let mut dropped = make();
    let held = run(&mut kept, "fail", &Shape::Unit);
    assert!(matches!(
        held,
        CallOutcome::Settled(Err(Failure::Thrown(_)))
    ));
    drop(run(&mut dropped, "fail", &Shape::Unit));
    let a = run(&mut kept, "churn", &Shape::Bool);
    let b = run(&mut dropped, "churn", &Shape::Bool);
    assert_eq!((&a, kept.charged_bytes()), (&b, dropped.charged_bytes()));
    assert_eq!(b, CallOutcome::Settled(Ok(Value::Bool(true))));
    drop(held);
}

#[test]
fn thrown_snapshot_barrier_ends_on_release_or_the_next_turn() {
    for keep in [false, true] {
        let mut realm =
            throw_realm("export function fail(){throw 'offline'} export function ok(){return 7}");
        let CallOutcome::Settled(Err(Failure::Thrown(thrown))) =
            run(&mut realm, "fail", &Shape::Unit)
        else {
            panic!("expected throw")
        };
        let handle = thrown.handle.filter(|_| keep);
        assert_eq!(
            realm.snapshot().err().expect("outstanding throw").code,
            "ThrownHandle"
        );
        assert!(realm.step_task(&mut Local).failed.is_none());
        if let Some(handle) = handle {
            assert!(realm.release_thrown(&handle).is_err());
        }
        let mut fork = Realm::fork(&realm.snapshot().unwrap()).unwrap();
        assert_eq!(realm.charged_bytes(), fork.charged_bytes());
        assert_eq!(
            run(&mut realm, "ok", &Shape::Number),
            run(&mut fork, "ok", &Shape::Number)
        );
        let throw_again = |r: &mut Realm| {
            let CallOutcome::Settled(Err(Failure::Thrown(thrown))) = run(r, "fail", &Shape::Unit)
            else {
                panic!("expected throw")
            };
            thrown.handle.unwrap()
        };
        let live_handle = throw_again(&mut realm);
        let fork_handle = throw_again(&mut fork);
        assert_eq!(live_handle.serial(), fork_handle.serial());
        assert!(realm.release_thrown(&fork_handle).is_err());
        realm.release_thrown(&live_handle).unwrap();
        assert_eq!(
            Realm::fork(&realm.snapshot().unwrap())
                .unwrap()
                .charged_bytes(),
            realm.charged_bytes()
        );
    }
}

#[test]
fn seeded_limit_message_names_the_spent_budget_and_fix() {
    let p = code("export function f(){while(true){}}");
    let mut r = Realm::new(
        Limits {
            call_fuel: 10_000,
            ..Default::default()
        },
        Default::default(),
    );
    r.load(Realm::verify_bytecode(&p.encode()).unwrap())
        .unwrap();
    let CallOutcome::Settled(Err(e)) = run(&mut r, "f", &Shape::Unit) else {
        panic!("expected fuel limit")
    };
    let message = r.failure_message(&e);
    assert!(
        message.contains("spent 10000 of 10000 fuel")
            && message.contains("raise Limits::call_fuel"),
        "{message}"
    );
}
