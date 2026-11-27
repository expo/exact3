#![forbid(unsafe_code)]
use exact_js_compile::compile_and_verify;
use exact_js_syntax::Mode;
use exact_js_typed_arrays::TypedArrays;
use exact_js_vm::Realm;
use exact_js_vm_api::*;
use std::{fs, time::Instant};

struct Local;
impl Host for Local {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected effect")
    }

    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous host operation")
    }
}
fn limits() -> Limits {
    Limits {
        heap_bytes: 256 << 20,
        call_fuel: 2_000_000_000,
        ..Default::default()
    }
}
fn rss() -> String {
    fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find(|line| line.starts_with("VmHWM:"))
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .to_owned()
}
fn open(kind: &str, input: Vec<u8>, typed: bool) -> Realm {
    if kind == "snapshot" {
        let digest = input[..32].try_into().unwrap();
        let snap = EncodedSnapshot {
            bytes: input[32..].into(),
            digest,
        };
        return Realm::from_launch_snapshot(&snap, limits(), Default::default()).unwrap();
    }
    let verified = if kind == "bytecode" {
        Realm::verify_bytecode(&input).unwrap()
    } else {
        compile_and_verify::<Realm>(
            std::str::from_utf8(&input).unwrap(),
            Mode::Module,
            &Default::default(),
        )
        .unwrap()
        .1
    };
    let mut realm = if typed {
        Realm::with_builtins(limits(), Default::default(), &TypedArrays)
    } else {
        Realm::new(limits(), Default::default())
    };
    realm.load(verified).unwrap();
    realm
}
pub fn main() {
    let args: Vec<_> = std::env::args().collect();
    let kind = args[1].as_str();
    let input = fs::read(&args[2]).unwrap();
    if kind == "build" {
        let (code, _) = compile_and_verify::<Realm>(
            std::str::from_utf8(&input).unwrap(),
            Mode::Module,
            &Default::default(),
        )
        .unwrap();
        fs::write(&args[3], code.encode()).unwrap();
        return;
    }
    if kind == "freeze" {
        let code = Realm::verify_bytecode(&input).unwrap();
        let snap = Realm::build_launch_snapshot(code, limits()).unwrap();
        fs::write(&args[3], [snap.digest.as_slice(), &snap.bytes].concat()).unwrap();
        return;
    }
    let status = fs::read_to_string("/proc/loadavg").unwrap();
    let load = status.split_whitespace().next().unwrap();
    let typed = args[3] == "j7";
    let input_string = if args[4] == "-" {
        None
    } else {
        Some(fs::read_to_string(&args[4]).unwrap())
    };
    let (vals, types) = if let Some(s) = &input_string {
        (vec![Value::str(s)], vec![Shape::String])
    } else {
        (vec![], vec![])
    };
    let (answer_type, expected) = if args[5] == "number" {
        (Shape::Number, Value::Number(args[6].parse().unwrap()))
    } else {
        (
            Shape::String,
            Value::str(&fs::read_to_string(&args[6]).unwrap()),
        )
    };
    let run = |r: &mut Realm| {
        assert_eq!(
            r.start_call("main", &vals, &types, &answer_type, &mut Local),
            CallOutcome::Settled(Ok(expected.clone()))
        );
    };
    let start = Instant::now();
    let mut realm = open(kind, input, typed);
    let opened = start.elapsed().as_secs_f64() * 1e3;
    run(&mut realm);
    let launch = start.elapsed().as_secs_f64() * 1e3;
    println!("launch,{launch:.9},{opened:.9},{load},{}", rss());
    if args[7] == "warm" {
        for _ in 1..10 {
            run(&mut realm);
        }
        let status = fs::read_to_string("/proc/loadavg").unwrap();
        let load = status.split_whitespace().next().unwrap();
        let start = Instant::now();
        run(&mut realm);
        let warm = start.elapsed().as_secs_f64() * 1e3;
        println!("warm,{warm:.9},0,{load},{}", rss());
    }
}
