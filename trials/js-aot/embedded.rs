#![forbid(unsafe_code)]
use exact_js_vm::Realm;
use exact_js_vm_api::*;
use std::{fs, time::Instant};
struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected effect")
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous effect")
    }
}
const BYTECODE: &[u8] = include_bytes!("../../input/j8.bundle.exact");
const SNAPSHOT: &[u8] = include_bytes!("../../input/j8.bundle.snapshot");
fn main() {
    let args: Vec<_> = std::env::args().collect();
    let status = fs::read_to_string("/proc/loadavg").unwrap();
    let load = status.split_whitespace().next().unwrap();
    let limits = Limits {
        heap_bytes: 256 << 20,
        call_fuel: 2_000_000_000,
        ..Default::default()
    };
    let start = Instant::now();
    let mut realm = if args[1] == "snapshot" {
        let snap = EncodedSnapshot {
            digest: SNAPSHOT[..32].try_into().unwrap(),
            bytes: SNAPSHOT[32..].into(),
        };
        Realm::from_launch_snapshot(&snap, limits, Default::default()).unwrap()
    } else {
        let mut realm = Realm::new(limits, Default::default());
        realm
            .load(Realm::verify_bytecode(BYTECODE).unwrap())
            .unwrap();
        realm
    };
    let opened = start.elapsed().as_secs_f64() * 1000.;
    assert_eq!(
        realm.start_call("main", &[], &[], &Shape::Number, &mut Local),
        CallOutcome::Settled(Ok(Value::Number(64000.)))
    );
    let elapsed = start.elapsed().as_secs_f64() * 1000.;
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let rss = status
        .lines()
        .find(|l| l.starts_with("VmHWM:"))
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap();
    println!("launch,{elapsed:.9},{opened:.9},{load},{rss}");
}
