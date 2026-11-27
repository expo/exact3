use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_typed_arrays::TypedArrays;
use exact_js_value::Shape;
use exact_js_vm::Realm;
use exact_js_vm_api::{CallOutcome, Failure, Host, HostArg, JsRealm, RequestId};
use exact_plan::Value;

struct Local;

impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected host request")
    }
}

#[test]
fn seeded_clamped_conversion_and_shared_view_replay() {
    let source = r#"
        let bytes;
        export function open() {
            bytes = new Uint8ClampedArray([-3, 0.5, 1.5, 2.5, 3.5, 254.5, 255.5, NaN, 1, Infinity]);
            let calls = 0;
            bytes[8] = { valueOf() { calls++; return 5.5; } };
            const shared = new Uint8Array(bytes.buffer);
            const expected = [0, 0, 2, 2, 4, 254, 255, 0, 6, 255];
            for (let i = 0; i < expected.length; i++) {
                if (bytes[i] !== expected[i] || shared[i] !== expected[i]) return false;
            }
            return calls === 1 && bytes.constructor === Uint8ClampedArray
                && Object.getPrototypeOf(Uint8ClampedArray) === Object.getPrototypeOf(Uint8Array);
        }
        export function advance() {
            bytes.fill(7.5, 2, 3);
            return new Uint8Array(bytes.buffer)[2];
        }
    "#;
    let (_, program) =
        compile_and_verify::<Realm>(source, Mode::Module, &Default::default()).unwrap();
    let mut bare = Realm::new(Default::default(), Default::default());
    let before = Realm::encode_snapshot(&bare.snapshot().unwrap());
    assert!(
        matches!(bare.load(program.clone()), Err(Failure::Refused(e)) if e.code == "builtin.unlinked")
    );
    assert_eq!(
        Realm::encode_snapshot(&bare.snapshot().unwrap()).bytes,
        before.bytes
    );
    let mut live = Realm::with_builtins(Default::default(), Default::default(), &TypedArrays);
    live.load(program).unwrap();
    assert_eq!(
        live.start_call("open", &[], &[], &Shape::Bool, &mut Local),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
    let snapshot = live.snapshot().unwrap();
    let encoded = Realm::encode_snapshot(&snapshot);
    let mut fork = Realm::fork(&snapshot).unwrap();
    let mut restored = live
        .restore_in_session(&encoded, Default::default(), None)
        .unwrap();
    let mut expected = None;
    for branch in [&mut live, &mut fork, &mut restored] {
        assert_eq!(
            branch.start_call("advance", &[], &[], &Shape::Number, &mut Local),
            CallOutcome::Settled(Ok(Value::Number(8.)))
        );
        let reading = (
            branch.fuel_spent(),
            branch.charged_bytes(),
            Realm::encode_snapshot(&branch.snapshot().unwrap()).bytes,
        );
        assert_eq!(expected.get_or_insert_with(|| reading.clone()), &reading);
    }
}
