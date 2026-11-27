use exact_js_quickjs::{Module, Realm};
use exact_js_vm_api::*;
struct Door;
impl Host for Door {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected effect")
    }
}
pub fn run(module: Module) {
    let mut r = Realm::new(Default::default(), Default::default());
    r.load(module).unwrap();
    assert_eq!(
        r.start_call("main", &[], &[], &Shape::Number, &mut Door),
        CallOutcome::Settled(Ok(Value::Number(42.)))
    );
    println!("42");
}
