#![forbid(unsafe_code)]
use exact_js_bridge::Bridge;
use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_value::Shape;
use exact_js_vm::Realm;
use exact_js_vm_api::*;
use exact_plan::Value;

struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host call")
    }
}
fn realm(src: &str) -> Realm {
    let (_, p) = compile_and_verify::<Realm>(src, Mode::Module, &Default::default()).unwrap();
    let mut r = Realm::new(limits(), Default::default());
    r.load(p).unwrap();
    r
}
fn limits() -> Limits {
    Limits {
        call_fuel: 100_000_000,
        ..Default::default()
    }
}
fn record(fields: &[(&str, Shape)]) -> Shape {
    Shape::Record(
        fields
            .iter()
            .map(|(k, s)| (k.to_string(), s.clone()))
            .collect(),
    )
}
#[test]
fn seeded_no_json_seam() {
    let mut r = realm(
        r#"
      let escaped;
      export function save(r){ escaped=r; const c=r.child, a=r.list, alias=r;
        r.x=99; return alias===r && alias.x===99 && c===r.child && a===r.list && a[0]===c.n }
      export function read(){ return escaped.child.n+escaped.x }
      export function spoil(r){ r.items[2].price="invalid"; return r }
      export function surrogate(){return String.fromCharCode(55296)}"#,
    );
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
        r.start_call("save", &[v], &[sh], &Shape::Bool, &mut Local),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
    let snap = r.snapshot().unwrap();
    let mut fork = Realm::fork(&snap).unwrap();
    let mut restored = Realm::from_checkpoint(&Realm::encode_snapshot(&snap), limits()).unwrap();
    for r in [&mut fork, &mut restored, &mut r] {
        assert_eq!(
            r.start_call("read", &[], &[], &Shape::Number, &mut Local),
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
    let result = r.start_call("spoil", &[v], std::slice::from_ref(&sh), &sh, &mut Local);
    assert!(
        matches!(result,CallOutcome::Settled(Err(Failure::Refused(ref e))) if e.message.contains("items[2].price: expected number, got string")),
        "{result:?}"
    );
    assert!(
        matches!(r.start_call("surrogate",&[],&[],&Shape::String,&mut Local),CallOutcome::Settled(Err(Failure::Refused(e))) if e.code=="LoneSurrogate")
    );
}
#[test]
fn seeded_cursor_retention_and_linear_work() {
    let mut fuel = Vec::new();
    for n in [1000, 8000, 64000] {
        let mut r=realm("export function sum(it){let kept=[],i=0,sum=0;for(let s=it.next();!s.done;s=it.next()){const row=s.value;if(i%1000===0)kept.push(row);sum+=row.i;i++}return [sum,kept[0].i,kept[kept.length-1].i,i]}");
        let payload = Value::str(&"station".repeat(32));
        let rows = (0..n)
            .map(|i| Value::record(vec![Value::Number(i as f64), payload.clone()]))
            .collect::<Vec<_>>()
            .into();
        let result = Bridge::push_cursor(
            &mut r,
            rows,
            &record(&[("i", Shape::Number), ("payload", Shape::String)]),
        )
        .unwrap()
        .call("sum", &Shape::List(Box::new(Shape::Number)), &mut Local);
        let expected = [
            (n as f64) * (n - 1) as f64 / 2.,
            0.,
            (n - 1000) as f64,
            n as f64,
        ];
        assert_eq!(
            result,
            CallOutcome::Settled(Ok(Value::list(expected.map(Value::Number).to_vec())))
        );
        assert_eq!(
            r.seam_stats().imported_values,
            2 * n as u64,
            "a view and its requested numeric field per row"
        );
        assert_eq!(r.seam_stats().materialized_records, 0);
        fuel.push(r.fuel_spent());
    }
    for w in fuel.windows(2) {
        assert!(w[1] <= 9 * w[0], "{fuel:?}");
    }
}

#[test]
fn seeded_every_mutation_preserves_aliases() {
    let mut r = realm(
        r#"
        export function define(r){let a=r;Object.defineProperty(r,'x',{value:9});return a===r && a.x===9 && a.y===4}
        export function del(r){let a=r;delete r.x;return a===r && !('x' in a) && r.y===4}
        export function proto(r){let a=r,p={n:7};Object.setPrototypeOf(r,p);return a===r && a.n===7 && a.x===2 && Object.getPrototypeOf(a)===p}
        export function seal(r){let a=r;Object.preventExtensions(r);r.y=10;try{a.z=4}catch(e){return a===r && a.y===10 && !Object.isExtensible(a)}return false}
    "#,
    );
    let s = record(&[("x", Shape::Number), ("y", Shape::Number)]);
    let v = Value::record(vec![Value::Number(2.), Value::Number(4.)]);
    for name in ["define", "del", "proto", "seal"] {
        assert_eq!(
            r.start_call(
                name,
                std::slice::from_ref(&v),
                std::slice::from_ref(&s),
                &Shape::Bool,
                &mut Local
            ),
            CallOutcome::Settled(Ok(Value::Bool(true))),
            "{name}"
        );
        assert_eq!(v, Value::record(vec![Value::Number(2.), Value::Number(4.)]));
    }
}
#[test]
fn seeded_shared_text_unread_fields_and_cold_restore() {
    let mut r=realm("let saved;export function save(r){saved=r;return r.text} export function again(){return saved.text} export function amount(){return saved.child.price} export function replace(){saved.child.price=9;return saved.child.price}");
    let source = Value::str("Line one\nLine two — Central 🚉");
    let v = Value::record(vec![source.clone(), Value::record(vec![Value::Number(7.)])]);
    let sh = record(&[
        ("text", Shape::String),
        ("child", record(&[("price", Shape::Number)])),
    ]);
    let CallOutcome::Settled(Ok(answer)) =
        r.start_call("save", &[v], &[sh], &Shape::String, &mut Local)
    else {
        panic!("missing text")
    };
    assert!(Value::same_str(&source, &answer));
    let snapshot = r.snapshot().unwrap();
    let image = Realm::encode_snapshot(&snapshot);
    let mut fork = Realm::fork(&snapshot).unwrap();
    let mut decoded = Realm::from_checkpoint(&image, limits()).unwrap();
    assert_eq!(r.charged_bytes(), decoded.charged_bytes());
    assert_eq!(
        image.bytes,
        Realm::encode_snapshot(&decoded.snapshot().unwrap()).bytes
    );
    for realm in [&mut r, &mut fork, &mut decoded] {
        assert_eq!(
            realm.start_call("amount", &[], &[], &Shape::Number, &mut Local),
            CallOutcome::Settled(Ok(Value::Number(7.)))
        );
    }
    assert_eq!(r.fuel_spent(), decoded.fuel_spent());
    assert_eq!(r.charged_bytes(), decoded.charged_bytes());
    assert_eq!(
        fork.start_call("replace", &[], &[], &Shape::Number, &mut Local),
        CallOutcome::Settled(Ok(Value::Number(9.)))
    );
    assert_eq!(
        r.start_call("amount", &[], &[], &Shape::Number, &mut Local),
        CallOutcome::Settled(Ok(Value::Number(7.)))
    );
}

fn directly_depends_on_json_codec(package: &str) -> bool {
    let output = std::process::Command::new(env!("CARGO"))
        .args([
            "tree", "--locked", "--edges", "normal", "--depth", "1", "-p", package,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{package}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .contains("serde_json")
}

#[test]
fn seeded_no_json_seam_codec_dependency() {
    for package in ["exact-js-bridge", "exact-js-vm", "exact-js-vm-api"] {
        assert!(!directly_depends_on_json_codec(package), "{package}");
    }
    // The benchmark explicitly links the JSON codec for the comparison leg.
    assert!(directly_depends_on_json_codec("exact-js-bench"));
}

#[test]
fn seeded_partial_cursor_checkpoint_and_independent_rows() {
    let mut r=realm("let it,first;export function save(cursor){it=cursor;first=it.next().value}export function next(){const row=it.next().value;row.x=4;return first!==row && first.x===3 && row.x===4 && it.next().done}");
    let row = Value::record(vec![Value::Number(3.)]);
    let shape = record(&[("x", Shape::Number)]);
    assert_eq!(
        Bridge::push_cursor(&mut r, vec![row.clone(), row].into(), &shape)
            .unwrap()
            .call("save", &Shape::Unit, &mut Local),
        CallOutcome::Settled(Ok(Value::Unit))
    );
    let snap = r.snapshot().unwrap();
    for mut other in [
        Realm::fork(&snap).unwrap(),
        Realm::from_checkpoint(&Realm::encode_snapshot(&snap), limits()).unwrap(),
        r,
    ] {
        assert_eq!(
            other.start_call("next", &[], &[], &Shape::Bool, &mut Local),
            CallOutcome::Settled(Ok(Value::Bool(true)))
        );
    }
}

#[test]
fn seeded_declared_slots_and_charge() {
    let mut r = realm("export function keep(r){return r} export function ignore(r){return true}");
    let s = record(&[
        ("n", Shape::Number),
        ("child", record(&[("text", Shape::String)])),
    ]);
    let v = Value::record(vec![
        Value::Number(3.),
        Value::record(vec![Value::str("time")]),
    ]);
    Bridge::register_shape(&mut r, &s).unwrap();
    let run = |r: &mut Realm| {
        r.start_call(
            "keep",
            std::slice::from_ref(&v),
            std::slice::from_ref(&s),
            &s,
            &mut Local,
        )
    };
    assert_eq!(run(&mut r), CallOutcome::Settled(Ok(v.clone())));
    let before = r.ic_stats();
    assert_eq!(run(&mut r), CallOutcome::Settled(Ok(v.clone())));
    let after = r.ic_stats();
    assert_eq!(before.shape_tree_walks, after.shape_tree_walks);
    assert_eq!(before.dictionary_lookups, after.dictionary_lookups);
    let (_, p) = compile_and_verify::<Realm>(
        "export function ignore(r){return true}",
        Mode::Module,
        &Default::default(),
    )
    .unwrap();
    let mut capped = Realm::new(
        Limits {
            heap_bytes: 512 << 10,
            ..Default::default()
        },
        Default::default(),
    );
    capped.load(p).unwrap();
    let huge = Value::record(vec![Value::str(&"x".repeat(1 << 20))]);
    assert_eq!(
        capped.start_call(
            "ignore",
            &[huge],
            &[record(&[("unread", Shape::String)])],
            &Shape::Bool,
            &mut Local
        ),
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Heap)))
    );
    assert!(capped.is_retired());
}

#[test]
fn seeded_wide_dictionary_and_option_replay() {
    let mut r =
        realm("let saved;export function save(r){saved=r}export function read(){return saved}");
    let mut fields = (0..65)
        .map(|i| (format!("f{i}"), Shape::Number))
        .collect::<Vec<_>>();
    fields.extend([
        ("present".into(), Shape::Option(Box::new(Shape::Bool))),
        ("missing".into(), Shape::Option(Box::new(Shape::String))),
        ("unit".into(), Shape::Unit),
    ]);
    let shape = Shape::Record(fields);
    let mut values = (0..65).map(|i| Value::Number(i as f64)).collect::<Vec<_>>();
    values.extend([Value::some(Value::Bool(true)), Value::NONE, Value::Unit]);
    let original = Value::record(values);
    assert_eq!(
        r.start_call(
            "save",
            std::slice::from_ref(&original),
            std::slice::from_ref(&shape),
            &Shape::Unit,
            &mut Local
        ),
        CallOutcome::Settled(Ok(Value::Unit))
    );
    let image = Realm::encode_snapshot(&r.snapshot().unwrap());
    let mut restored = Realm::from_checkpoint(&image, limits()).unwrap();
    assert_eq!(
        restored.start_call("read", &[], &[], &shape, &mut Local),
        CallOutcome::Settled(Ok(original))
    );
}
