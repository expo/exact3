use exact_js_quickjs::Realm;
use exact_js_vm_api::*;

struct Door;
impl Host for Door {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected effect");
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous effect");
    }
}
fn open(src: &str, limits: Limits) -> Realm {
    let mut r = Realm::new(limits, Default::default());
    r.load(Realm::verify_bytecode(src.as_bytes()).unwrap())
        .unwrap();
    r
}
fn call(r: &mut Realm, export: &str, shape: &Shape) -> CallOutcome {
    r.start_call(export, &[], &[], shape, &mut Door)
}

#[test]
fn allocator_bounds_live_and_transient_bytes() {
    for heap_bytes in [512 << 10, 4 << 20] {
        for body in [
            "const held=[];while(true)held.push({i:held.length})",
            "const held=[];while(true)held.push(new ArrayBuffer(65536))",
            "const held=[];while(true)held.push(JSON.stringify({s:'x'.repeat(65536),i:held.length}))",
        ] {
            let limits = Limits { heap_bytes, call_fuel: 100_000_000, ..Default::default() };
            let src = format!("export function main(){{{body}}}");
            let mut r = open(&src, limits);
            assert_eq!(call(&mut r, "main", &Shape::Unit), CallOutcome::Settled(Err(Failure::Limit(LimitKind::Heap))));
            assert!(r.is_retired());
            let peak = r.peak_bytes();
            assert!(peak <= heap_bytes && peak > heap_bytes / 2);
            eprintln!("heap cap {heap_bytes}, allocator peak {peak}");
        }
    }
}
#[test]
fn fuel_bypasses_finally_and_native_stack_is_catchable() {
    let limits = Limits {
        call_fuel: 5000,
        ..Default::default()
    };
    let mut r = open(
        "export function main(){try{while(true){}}finally{return 7}}",
        limits,
    );
    let before = r.fuel_spent();
    assert_eq!(
        call(&mut r, "main", &Shape::Number),
        CallOutcome::Settled(Err(Failure::Limit(LimitKind::Fuel)))
    );
    assert!(r.is_retired());
    assert_eq!(r.fuel_spent() - before, 5000);

    let mut r = open(
        "function recurse(){return recurse()}
        export function caught(){try{recurse()}catch(e){return e instanceof RangeError}return false}
        export function uncaught(){recurse()}
        export function alive(){return 42}",
        Default::default(),
    );
    assert_eq!(
        call(&mut r, "caught", &Shape::Bool),
        CallOutcome::Settled(Ok(Value::Bool(true)))
    );
    assert!(matches!(call(&mut r, "uncaught", &Shape::Unit),
        CallOutcome::Settled(Err(Failure::Thrown(s))) if s.starts_with("RangeError:")));
    assert_eq!(
        call(&mut r, "alive", &Shape::Number),
        CallOutcome::Settled(Ok(Value::Number(42.)))
    );
}
