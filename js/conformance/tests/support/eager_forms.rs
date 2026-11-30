//! A program as the newest schedule's compiler emits it and as the helper
//! form of earlier schedules does (`compile_artifact_with_helpers`): the
//! answers of two calls, the second from the live realm, from the restored
//! image and from a fork, which must agree in answer, fuel, charge and the
//! digest of the image they leave. A family that must refuse a seeded fault
//! runs the newest form's three realms under it (`compare_under`).
use exact_js_compile::{compile_artifact, compile_artifact_with_helpers};
use exact_js_conformance::LocalHost;
use exact_js_syntax::{parse, Mode};
use exact_js_vm::Realm;
use exact_js_vm_api::{CallOutcome, JsRealm, Limits, Shape};

fn readings(source: &str, general: bool, fault: &dyn Fn(&mut Realm)) -> [String; 2] {
    let module = parse(source, Mode::Module, &Default::default()).unwrap();
    let bytes = if general {
        compile_artifact_with_helpers(&module)
            .unwrap()
            .encode_for_authoring()
    } else {
        compile_artifact(&module).unwrap().encode()
    };
    let code = Realm::verify_bytecode(&bytes).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let limits = Limits::default();
    let mut live = Realm::new(limits, Default::default());
    fault(&mut live);
    live.load(code).unwrap();
    let run = |r: &mut Realm| {
        let answer = match r.start_call("main", &[], &[], &Shape::String, &mut LocalHost) {
            CallOutcome::Settled(Ok(v)) => v.text().to_owned(),
            other => panic!("{other:?}\n{source}"),
        };
        (answer, r.fuel_spent(), r.charged_bytes())
    };
    let first = run(&mut live);
    let snapshot = live.snapshot().unwrap();
    let image = Realm::encode_snapshot(&snapshot);
    let mut restored = Realm::from_checkpoint(&image, limits).unwrap();
    let mut fork = Realm::fork(&snapshot).unwrap();
    fault(&mut restored);
    fault(&mut fork);
    drop(snapshot);
    let next = run(&mut live);
    assert_eq!(next, run(&mut restored), "restore\n{source}");
    assert_eq!(next, run(&mut fork), "fork\n{source}");
    for r in [&mut restored, &mut fork] {
        assert_eq!(
            Realm::encode_snapshot(&live.snapshot().unwrap()).digest,
            Realm::encode_snapshot(&r.snapshot().unwrap()).digest,
            "continued image\n{source}"
        );
    }
    [first.0, next.0]
}

/// The two calls' answers, equal in both forms.
pub fn compare(source: &str) -> [String; 2] {
    compare_under(source, &|_| {})
}

/// `compare`, with `fault` applied to each realm of the newest form.
pub fn compare_under(source: &str, fault: &dyn Fn(&mut Realm)) -> [String; 2] {
    let eager = readings(source, true, &|_| {});
    assert_eq!(readings(source, false, fault), eager, "{source}");
    eager
}
