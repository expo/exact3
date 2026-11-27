use exact_js_quickjs::Realm;
use exact_js_vm_api::*;

#[derive(Default)]
struct Door(Vec<(RequestId, u32, Vec<HostArg>)>);
impl Host for Door {
    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
    fn post(&mut self, id: RequestId, op: u32, args: Vec<HostArg>) {
        self.0.push((id, op, args));
    }
}
fn open(src: &str) -> Realm {
    let mut r = Realm::new(Default::default(), Default::default());
    r.load(Realm::verify_bytecode(src.as_bytes()).unwrap())
        .unwrap();
    r
}
#[test]
fn seeded_reverse_delivery() {
    let mut r = open("export async function main(x){return (await hostCall(7,x))+1}");
    let mut h = Door::default();
    let mut calls = vec![];
    for n in [3., 9.] {
        let CallOutcome::Pending(call) = r.start_call(
            "main",
            &[Value::Number(n)],
            &[Shape::Number],
            &Shape::Number,
            &mut h,
        ) else {
            panic!("host promise must wait")
        };
        calls.push(call);
    }
    for (i, n) in [(1, 9.), (0, 3.)] {
        let (id, op, args) = &h.0[i];
        let id = *id;
        assert_eq!((*op, args.as_slice()), (7, &[HostArg::Number(n)][..]));
        let reply = Completion::Ok(HostValue::Number(n));
        let fuel = r.fuel_spent();
        assert!(
            matches!(r.deliver(Generation(r.generation().0+1),id,reply.clone(),&mut h).failed,Some(Failure::Refused(e)) if e.code=="StaleCompletion")
        );
        assert_eq!(r.fuel_spent(), fuel);
        let turn = r.deliver(r.generation(), id, reply.clone(), &mut h);
        assert_eq!(turn.settled, [(calls[i], Ok(Value::Number(n + 1.)))]);
        assert!(
            matches!(r.deliver(r.generation(),id,reply,&mut h).failed,Some(Failure::Refused(e)) if e.code=="StaleCompletion")
        );
    }
    assert_eq!(h.0.len(), 2);
}

#[test]
fn seeded_initialization_discards_a_caught_post() {
    let mut r = Realm::new(Default::default(), Default::default());
    let bad = Realm::verify_bytecode(b"globalThis.leak=7;hostCall(7).catch(()=>{});").unwrap();
    assert!(matches!(r.load(bad),Err(Failure::Refused(e)) if e.code=="LaunchEffect"));
    let good = Realm::verify_bytecode(b"export function test(){return typeof leak==='undefined'}")
        .unwrap();
    r.load(good).unwrap();
    assert_eq!(
        r.start_call("test", &[], &[], &Shape::Bool, &mut Door::default()),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
}

#[test]
fn refusal_and_limit_leave_other_realms_live() {
    let mut r = open("export function main(){hostCall(9);while(true){}}");
    let mut h = Door::default();
    let generation = r.generation();
    assert_eq!(
        r.start_call("main", &[], &[], &Shape::Unit, &mut h),
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Fuel)))
    );
    assert!(r.is_retired());
    assert_ne!(r.generation(), generation);
    assert_eq!(h.0.len(), 1);
    assert!(r
        .deliver(
            generation,
            h.0[0].0,
            Completion::Ok(HostValue::Null),
            &mut h
        )
        .failed
        .is_some());
    let mut independent = open("export const main=()=>3");
    assert_eq!(
        independent.start_call("main", &[], &[], &Shape::Number, &mut h),
        CallOutcome::Settled(Ok(Value::Number(3.)))
    );
}

#[test]
fn limits_and_snapshot_refusals() {
    let mut r = Realm::new(
        Limits {
            heap_bytes: 1 << 20,
            ..Default::default()
        },
        Default::default(),
    );
    r.load(
        Realm::verify_bytecode(b"export function main(){return new Uint8Array(8000000)}").unwrap(),
    )
    .unwrap();
    assert_eq!(
        r.start_call("main", &[], &[], &Shape::Unit, &mut Door::default()),
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Heap)))
    );
    let s = EncodedSnapshot {
        bytes: vec![],
        digest: [0; 32],
    };
    assert_eq!(r.snapshot().unwrap_err().code, "SnapshotUnavailable");
    for refusal in [
        Realm::from_checkpoint(&s, Default::default()),
        Realm::from_launch_snapshot(&s, Default::default(), Default::default()),
        r.restore_in_session(&s, Default::default(), None),
    ] {
        assert_eq!(refusal.err().unwrap().code, "SnapshotUnavailable");
    }
}

#[test]
fn rejection_shapes_and_copied_buffers() {
    let mut realm=open("let view; export async function set(){view=new Uint8Array(await hostCall(3));return view[0]} export function length(){return view.byteLength} export function fail(){return hostCall(2)}");
    let mut h = Door::default();
    let buffer = realm.share_buffer(vec![42].into()).unwrap();
    let CallOutcome::Pending(id) = realm.start_call("set", &[], &[], &Shape::Number, &mut h) else {
        panic!("pending buffer")
    };
    let request = h.0[0].0;
    let bad = realm.deliver(
        realm.generation(),
        request,
        Completion::Ok(HostValue::Number(f64::NAN)),
        &mut h,
    );
    assert!(matches!(bad.failed,Some(Failure::Refused(e)) if e.code=="Shape"));
    let turn = realm.deliver(
        realm.generation(),
        request,
        Completion::Ok(HostValue::Buffer(buffer)),
        &mut h,
    );
    assert_eq!(turn.settled, [(id, Ok(Value::Number(42.)))]);
    realm.detach(buffer).unwrap();
    assert_eq!(
        realm.start_call("length", &[], &[], &Shape::Number, &mut h),
        CallOutcome::Settled(Ok(Value::Number(0.)))
    );
    let CallOutcome::Pending(id) = realm.start_call("fail", &[], &[], &Shape::Number, &mut h)
    else {
        panic!("pending rejection")
    };
    let turn = realm.deliver(
        realm.generation(),
        h.0[1].0,
        Completion::Err {
            code: "Offline".into(),
            message: "retry".into(),
        },
        &mut h,
    );
    assert_eq!(
        turn.settled,
        [(id, Err(Failure::Thrown("Offline: retry".into())))]
    );
}

#[test]
fn seeded_caught_heap_refusal() {
    let mut r = Realm::new(
        Limits {
            heap_bytes: 1 << 20,
            ..Default::default()
        },
        Default::default(),
    );
    let src = b"export function main(){try{new ArrayBuffer(8e6)}catch(e){hostCall(1);return 7}}";
    r.load(Realm::verify_bytecode(src).unwrap()).unwrap();
    let mut host = Door::default();
    assert_eq!(
        r.start_call("main", &[], &[], &Shape::Number, &mut host),
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Heap)))
    );
    assert!(r.is_retired() && host.0.is_empty());
}

#[test]
fn typed_bridge_checks_fields_and_preserves_text_and_negative_zero() {
    use exact_js_bridge::Bridge;
    let mut r = open(
        r#"
        export function echo(x){return x}
        export function bad(){return { get x(){throw 'getter called'} }}
        export function extra(){return { x: 3, y: 4 }}
        export function surrogate(){return '\uD800'}
        export function float(x){return Object.is(x,-0)}
    "#,
    );
    let mut h = Door::default();
    let args = [Value::record(vec![
        Value::str("a\0🧪"),
        Value::some(Value::Bool(true)),
    ])];
    let shape = Shape::Record(vec![
        ("__proto__".into(), Shape::String),
        ("a\0".into(), Shape::Option(Box::new(Shape::Bool))),
    ]);
    assert_eq!(
        Bridge::call(
            &mut r,
            "echo",
            &args,
            std::slice::from_ref(&shape),
            &shape,
            &mut h
        ),
        CallOutcome::Settled(Ok(args[0].clone()))
    );
    assert_eq!(
        Bridge::call(
            &mut r,
            "float",
            &[Value::Number(-0.)],
            &[Shape::Number],
            &Shape::Bool,
            &mut h
        ),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
    let record = Shape::Record(vec![("x".into(), Shape::Number)]);
    for (name, answer) in [
        ("bad", &record),
        ("extra", &record),
        ("surrogate", &Shape::String),
    ] {
        assert!(
            matches!(Bridge::call(&mut r, name, &[], &[], answer, &mut h),
            CallOutcome::Settled(Err(Failure::Refused(e))) if e.code=="Shape")
        );
    }
}
