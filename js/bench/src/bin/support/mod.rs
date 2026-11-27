use exact_js_vm::Realm;
use exact_js_vm_api::*;

struct NoHost;
impl Host for NoHost {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected effect")
    }

    fn call_sync(&mut self, op: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation {op}")
    }
}
pub fn run(mut realm: Realm, bytes: &[u8]) {
    realm.load(Realm::verify_bytecode(bytes).unwrap()).unwrap();
    let CallOutcome::Settled(Ok(Value::Number(n))) =
        realm.start_call("main", &[], &[], &Shape::Number, &mut NoHost)
    else {
        panic!("expected number")
    };
    assert_eq!(n, 42.);
    println!("{n}");
}
