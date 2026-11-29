//! Verify the same artifact repeatedly on native, or run its checked turns in a
//! WebAssembly instance with a clock around the exported call on the host.
#[cfg(target_arch = "wasm32")]
#[path = "../src/setup.rs"]
mod setup;

use exact_js_vm::{verify_with_units, VerifiedBytecode};

fn verify(file: &[u8]) -> VerifiedBytecode {
    verify_with_units(
        &file[4..],
        u32::from_le_bytes(file[..4].try_into().unwrap()),
    )
    .unwrap()
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    let bytes = std::fs::read(std::env::args_os().nth(1).unwrap()).unwrap();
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

    #[no_mangle]
    pub extern "C" fn ready(package: bool) {
        let mut r = INPUT.with_borrow(|bytes| {
            let units = u32::from_le_bytes(bytes[..4].try_into().unwrap());
            let mut r = super::setup::package_realm(units);
            if package {
                r = r.with_throw_sites();
            }
            r.load(super::verify(bytes)).unwrap();
            r
        });
        assert_eq!(call(&mut r, "__init__", Shape::Unit), Value::Unit);
        REALM.set(Some(r));
    }

    #[no_mangle]
    pub extern "C" fn turn() -> f64 {
        REALM.with_borrow_mut(
            |realm| match call(realm.as_mut().unwrap(), "main", Shape::Number) {
                Value::Number(n) => n,
                _ => panic!("expected number"),
            },
        )
    }

    #[no_mangle]
    pub extern "C" fn fuel() -> u64 {
        REALM.with_borrow(|realm| realm.as_ref().unwrap().fuel_spent())
    }
}
