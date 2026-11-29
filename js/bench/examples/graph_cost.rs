//! Verify the same artifact repeatedly on native, or run its checked turns in a
//! WebAssembly instance with a clock around the exported call on the host.
#[path = "../src/setup.rs"]
mod setup;

use exact_js_vm::{verify_with_units, Realm, VerifiedBytecode};
use exact_js_vm_api::*;

fn verify(file: &[u8]) -> VerifiedBytecode {
    verify_with_units(
        &file[4..],
        u32::from_le_bytes(file[..4].try_into().unwrap()),
    )
    .unwrap()
}

struct Door;
impl Host for Door {
    fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {
        panic!("unexpected post")
    }
    fn call_sync(&mut self, _: u32, _: Vec<HostArg>) -> Result<HostValue, String> {
        panic!("unexpected synchronous call")
    }
}

fn call(r: &mut Realm, name: &str, shape: Shape) -> Value {
    match r.start_call(name, &[], &[], &shape, &mut Door) {
        CallOutcome::Settled(Ok(v)) => v,
        e => panic!("unexpected outcome {e:?}"),
    }
}

fn initialize(bytes: &[u8], package: bool) -> Realm {
    let units = u32::from_le_bytes(bytes[..4].try_into().unwrap());
    let mut r = setup::package_realm(units);
    if package {
        r = r.with_throw_sites();
    }
    r.load(verify(bytes)).unwrap();
    assert_eq!(call(&mut r, "__init__", Shape::Unit), Value::Unit);
    r
}

fn answer(r: &mut Realm) -> f64 {
    match call(r, "main", Shape::Number) {
        Value::Number(n) => n,
        other => panic!("expected number, got {other:?}"),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn cpu_ms() -> f64 {
    // A yield updates the running task's accounting even between scheduler ticks.
    std::thread::yield_now();
    let data = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    data.split_whitespace()
        .next()
        .unwrap()
        .parse::<u64>()
        .unwrap() as f64
        / 1e6
}

#[cfg(not(target_arch = "wasm32"))]
fn digest(realm: &Realm) -> EncodedSnapshot {
    Realm::encode_snapshot(&realm.snapshot().unwrap())
}

#[cfg(not(target_arch = "wasm32"))]
fn inspect(bytes: &[u8], mode: &str, expected: f64) {
    let mut realm = initialize(bytes, true);
    if mode == "--cpu" {
        for _ in 0..10 {
            assert_eq!(answer(&mut realm), expected);
        }
        let before = realm.fuel_spent();
        let start = cpu_ms();
        let wall = std::time::Instant::now();
        assert_eq!(answer(&mut realm), expected);
        let elapsed = wall.elapsed().as_secs_f64() * 1000.;
        println!(
            "warm,{:.6},{},{elapsed:.6}",
            cpu_ms() - start,
            realm.fuel_spent() - before
        );
        return;
    }
    let initial = realm.snapshot().unwrap();
    let image = Realm::encode_snapshot(&initial);
    let start = std::time::Instant::now();
    let mut restored = realm
        .restore_in_session(&image, setup::limits(), None)
        .unwrap();
    let ms = start.elapsed().as_secs_f64() * 1000.;
    if mode == "--restore" {
        println!("{ms}");
        assert_eq!(answer(&mut restored), expected);
        return;
    }
    assert_eq!(mode, "--replay");
    let mut fork = Realm::fork(&initial).unwrap();
    drop(initial);
    for i in 0..=11 {
        if i != 0 {
            for r in [&mut realm, &mut restored, &mut fork] {
                assert_eq!(answer(r), expected);
            }
        }
        let observation = |r: &Realm| (r.fuel_spent(), r.charged_bytes());
        assert_eq!(observation(&realm), observation(&restored));
        assert_eq!(observation(&realm), observation(&fork));
        print!("{i},{},{}", realm.fuel_spent(), realm.charged_bytes());
        if i == 0 || i == 11 {
            let snap = digest(&realm);
            assert!(
                snap.bytes == digest(&restored).bytes,
                "restored image differs at turn {i}"
            );
            assert!(
                snap.bytes == digest(&fork).bytes,
                "fork image differs at turn {i}"
            );
            print!(",{},", snap.bytes.len());
            for byte in snap.digest {
                print!("{byte:02x}");
            }
        }
        println!();
    }
}

/// The only difference is the padding inside the back edge. Each additional
/// CheckFuel pays one instruction and makes no register or heap access.
#[cfg(not(target_arch = "wasm32"))]
fn padding_inputs(dir: &std::path::Path) {
    use exact_js_vm_api::bytecode::{BytecodeArtifact, Function, Op};
    let iterations = 100_000;
    for n in [0, 128] {
        let mut init = Function::new("__init__", 1);
        init.emit(Op::LoadUndef, &[0]);
        init.emit(Op::Return, &[0]);
        let mut f = Function::new("main", 4);
        f.emit(Op::LoadInt, &[0, 0]);
        f.emit(Op::LoadInt, &[1, iterations]);
        f.emit(Op::LoadInt, &[2, 1]);
        let head = f.code.len() as u32;
        for _ in 0..n {
            f.emit(Op::CheckFuel, &[]);
        }
        f.emit(Op::Increment, &[0, 0, 2]);
        f.emit(Op::Lt, &[3, 0, 1]);
        f.emit(Op::JumpIfTrue, &[3, head]);
        f.emit(Op::Return, &[0]);
        let artifact = BytecodeArtifact::new(vec![init, f]);
        let mut bytes = artifact.required_units.to_le_bytes().to_vec();
        bytes.extend(artifact.encode());
        std::fs::write(dir.join(format!("pad-{n}.exbc")), bytes).unwrap();
        std::fs::write(dir.join(format!("pad-{n}.answer")), iterations.to_string()).unwrap();
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    let mut args = std::env::args().skip(1);
    let first = args.next().unwrap();
    if first == "--pads" {
        return padding_inputs(std::path::Path::new(&args.next().unwrap()));
    }
    let bytes = std::fs::read(first).unwrap();
    if let Some(mode) = args.next() {
        return inspect(&bytes, &mode, args.next().unwrap().parse().unwrap());
    }
    let iterations = 100;
    let start = std::time::Instant::now();
    for _ in 0..iterations {
        std::hint::black_box(verify(std::hint::black_box(&bytes)));
    }
    println!(
        "{}",
        start.elapsed().as_secs_f64() * 1000. / f64::from(iterations)
    );
}

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use exact_js_vm::Realm;
    use exact_js_vm_api::*;
    use std::cell::RefCell;

    // The reader owns one Wasm instance per sample. These are its input buffer
    // and its one realm, kept across ten warmups and the timed call.
    thread_local! {
        static INPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
        static REALM: RefCell<Option<Realm>> = const { RefCell::new(None) };
    }

    #[no_mangle]
    pub extern "C" fn input(len: usize) -> *mut u8 {
        INPUT.with_borrow_mut(|bytes| {
            bytes.resize(len, 0);
            bytes.as_mut_ptr()
        })
    }

    #[no_mangle]
    pub extern "C" fn ready(package: bool) {
        let r = INPUT.with_borrow(|bytes| super::initialize(bytes, package));
        REALM.set(Some(r));
    }

    #[no_mangle]
    pub extern "C" fn turn() -> f64 {
        REALM.with_borrow_mut(|realm| super::answer(realm.as_mut().unwrap()))
    }

    #[no_mangle]
    pub extern "C" fn fuel() -> u64 {
        REALM.with_borrow(|realm| realm.as_ref().unwrap().fuel_spent())
    }
}
