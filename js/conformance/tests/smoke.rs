use exact_js_bridge::Bridge;
use exact_js_compile::compile_and_verify;
use exact_js_conformance::{module, LocalHost};
use exact_js_syntax::Mode;
use exact_js_typed_arrays::TypedArrays;
use exact_js_value::Shape;
use exact_js_vm::Realm;
use exact_js_vm_api::{
    bytecode::{Op::*, *},
    *,
};
use exact_plan::Value;

fn body(name: &str, registers: u32, code: &[(Op, &[u32])]) -> Function {
    let mut function = Function::new(name, registers);
    for &(op, operands) in code {
        function.emit(op, operands);
    }
    function
}

fn record(fields: &[(&str, Shape)]) -> Shape {
    Shape::Record(
        fields
            .iter()
            .map(|(key, shape)| (key.to_string(), shape.clone()))
            .collect(),
    )
}

#[test]
fn typescript_snapshot() {
    let src="interface R { n:number } type N=number; let count:N=4; function id<T>(x:T):T{return x} export const main=():N=>id(({n:++count} as R).n)";
    let mut r = module(src, Mode::TypeScript, Limits::default()).unwrap();
    assert_eq!(
        r.start_call("main", &[], &[], &Shape::Number, &mut LocalHost),
        CallOutcome::Settled(Ok(Value::Number(5.)))
    );
    let snap = r.snapshot().unwrap();
    let mut fork = Realm::fork(&snap).unwrap();
    let mut restored =
        Realm::from_checkpoint(&Realm::encode_snapshot(&snap), Limits::default()).unwrap();
    for realm in [&mut r, &mut fork, &mut restored] {
        assert_eq!(
            realm.start_call("main", &[], &[], &Shape::Number, &mut LocalHost),
            CallOutcome::Settled(Ok(Value::Number(6.)))
        );
    }
    for other in [fork, restored] {
        assert_eq!(
            (r.fuel_spent(), r.charged_bytes()),
            (other.fuel_spent(), other.charged_bytes())
        );
    }
}

#[test]
fn seeded_snapshot_budget_is_recoverable_without_a_partial_page_write() {
    let init = body(
        "init",
        2,
        &[(NewCell, &[1, 0]), (StoreGlobal, &[0, 1]), (Return, &[0])],
    );
    let set = body(
        "set",
        2,
        &[(LoadGlobal, &[1, 0]), (StoreCell, &[1, 0]), (Return, &[0])],
    );
    let get = body(
        "get",
        2,
        &[(LoadGlobal, &[1, 0]), (LoadCell, &[0, 1]), (Return, &[0])],
    );
    let mut p = BytecodeArtifact::new(vec![init, set, get]);
    p.globals = 1;
    let mut r = Realm::new(
        Limits {
            snapshot_holder_bytes: 16383,
            ..Limits::default()
        },
        SessionInputs::default(),
    );
    r.load(Realm::verify_bytecode(&p.encode()).unwrap())
        .unwrap();
    let call = |r: &mut Realm, name, numbers: &[f64]| {
        let values: Vec<_> = numbers.iter().copied().map(Value::Number).collect();
        r.start_call(
            name,
            &values,
            &vec![Shape::Number; values.len()],
            &Shape::Number,
            &mut LocalHost,
        )
    };
    assert_eq!(
        call(&mut r, "init", &[4.]),
        CallOutcome::Settled(Ok(Value::Number(4.)))
    );
    // The holder budget is refused either at the write or, where holder
    // space is reserved at admission, at the snapshot itself; either way
    // nothing is written and the realm stays live.
    match r.snapshot() {
        Ok(s) => {
            assert!(
                matches!(call(&mut r,"set",&[8.]),CallOutcome::Settled(Err(Failure::Refused(r))) if r.code=="SnapshotBudget")
            );
            drop(s);
        }
        Err(e) => assert_eq!(e.code, "SnapshotBudget"),
    }
    assert!(!r.is_retired());
    assert_eq!(
        call(&mut r, "get", &[]),
        CallOutcome::Settled(Ok(Value::Number(4.)))
    );
    assert_eq!(
        call(&mut r, "set", &[8.]),
        CallOutcome::Settled(Ok(Value::Number(8.)))
    );
}

#[test]
fn seeded_uint8_compiled() {
    let (_, p) = compile_and_verify::<Realm>(
        "export function main(){const a=new Uint8Array(3);a[1]=255;return a.length+a[1]}",
        Mode::Module,
        &Default::default(),
    )
    .unwrap();
    let mut r = Realm::with_builtins(Limits::default(), Default::default(), &TypedArrays);
    r.load(p).unwrap();
    assert_eq!(
        r.start_call("main", &[], &[], &Shape::Number, &mut LocalHost),
        CallOutcome::Settled(Ok(Value::Number(258.)))
    );
}

#[test]
fn seeded_no_json_seam() {
    let mut r = module(
        r#"
      let escaped;
      export function save(r){ escaped=r; const c=r.child, a=r.list, alias=r;
        r.x=99; return alias===r && alias.x===99 && c===r.child && a===r.list && a[0]===c.n }
      export function read(){ return escaped.child.n+escaped.x }
      export function spoil(r){ r.items[2].price="invalid"; return r }
      export function surrogate(){return String.fromCharCode(55296)}"#,
        Mode::Module,
        Limits::default(),
    )
    .unwrap();
    let sh = record(&[
        ("child", record(&[("n", Shape::Number)])),
        ("x", Shape::Number),
        ("list", Shape::List(Box::new(Shape::Number))),
    ]);
    Bridge::register_shape(&mut r, &sh).unwrap();
    let v = Value::record(vec![
        Value::record(vec![Value::Number(4.)]),
        Value::Number(2.),
        Value::list(vec![Value::Number(4.)]),
    ]);
    assert_eq!(
        r.start_call("save", &[v], &[sh], &Shape::Bool, &mut LocalHost),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
    let snap = r.snapshot().unwrap();
    let mut fork = Realm::fork(&snap).unwrap();
    let mut restored =
        Realm::from_checkpoint(&Realm::encode_snapshot(&snap), Limits::default()).unwrap();
    for r in [&mut fork, &mut restored, &mut r] {
        assert_eq!(
            r.start_call("read", &[], &[], &Shape::Number, &mut LocalHost),
            CallOutcome::Settled(Ok(Value::Number(103.)))
        );
    }
    let sh = record(&[(
        "items",
        Shape::List(Box::new(record(&[("price", Shape::Number)]))),
    )]);
    let v = Value::record(vec![Value::list(vec![
        Value::record(vec![Value::Number(
            1.
        )]);
        3
    ])]);
    let result = r.start_call(
        "spoil",
        &[v],
        std::slice::from_ref(&sh),
        &sh,
        &mut LocalHost,
    );
    assert!(
        matches!(result,CallOutcome::Settled(Err(Failure::Refused(ref e))) if e.message.contains("items[2].price: expected number, got string")),
        "{result:?}"
    );
    assert!(
        matches!(r.start_call("surrogate",&[],&[],&Shape::String,&mut LocalHost),CallOutcome::Settled(Err(Failure::Refused(e))) if e.code=="LoneSurrogate")
    );
}

#[path = "support/earlier_schedules.rs"]
mod earlier_schedules;

/// A schedule means one thing for ever: each program the compiler of
/// schedule 7, 8, 9 or 10 encoded gives here the answer, fuel, charge and
/// image of its first call there, the collator's negotiated region at
/// schedule 9 among them; the author compiler, which selects schedule 9,
/// writes the bytes it wrote for the first three; and a program of the
/// forms' schedule, 10, or of the newest collates as one of schedule 8.
#[test]
fn seeded_programs_of_earlier_schedules_answer_as_they_did() {
    let fixture = include_str!("images/earlier-schedules.tsv");
    let mut schedules = vec![];
    for line in fixture.lines() {
        let [name, schedule, export, answer, fuel, charge, digest, program] =
            line.split('\t').collect::<Vec<_>>()[..]
        else {
            panic!("{line}")
        };
        let bytes = earlier_schedules::unhex(program);
        let want = (
            answer.to_owned(),
            fuel.parse().unwrap(),
            charge.parse().unwrap(),
            digest.to_owned(),
        );
        assert_eq!(
            earlier_schedules::reading(&bytes, export),
            want,
            "{name} at schedule {schedule}"
        );
        schedules.push(schedule.parse::<u32>().unwrap());
        if matches!(schedule, "10" | "11") {
            // The compiled forms' own compiler wrote these bytes; the
            // author compiler keeps the helpers.
            continue;
        }
        let source = earlier_schedules::PROGRAMS
            .iter()
            .find(|p| p.0 == name)
            .unwrap()
            .2;
        let graph =
            exact_js_syntax::modules::link("app.mjs", source, &Default::default(), |_, _| None)
                .unwrap();
        let mut authored = exact_js_compile::compile_graph_for_authoring(&graph, &[])
            .unwrap()
            .0
            .encode_for_authoring();
        authored[8..12].copy_from_slice(&bytes[8..12]);
        assert!(authored == bytes, "{name} at schedule {schedule}: bytes");
    }
    assert_eq!(schedules, [7, 8, 9, 10, 7, 8, 9, 10, 11, 11]);
    assert_eq!(AUTHORING_SCHEDULE, 9);
    // The newest schedule keeps the collation state of schedule 8, as the
    // table's schedule-10 line shows the forms' does.
    let (_, export, source) = earlier_schedules::PROGRAMS[0];
    let graph = exact_js_syntax::modules::link("app.mjs", source, &Default::default(), |_, _| None)
        .unwrap();
    let now = exact_js_compile::compile_graph_with_provenance(&graph, &[])
        .unwrap()
        .0
        .encode();
    assert_eq!(u32::from_le_bytes(now[8..12].try_into().unwrap()), 12);
    assert_eq!(earlier_schedules::reading(&now, export).0, "en");
}
