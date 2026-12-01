//! A save and a load of a world that holds a large byte list and a large list of
//! small records, a mebibyte of each and then sixteen, and the two lists decoded
//! alone. Each line names what was timed and the mebibytes, then nine runs'
//! nanoseconds. A measurement, not a check: `cargo test --release -p
//! exact-game-core --test measure_lists -- --ignored --nocapture`.

use exact_game_core::*;
use std::time::Instant;

#[derive(Clone, Default, Data)]
struct Bytes {
    #[data(owned)]
    bytes: Vec<u8>,
}

#[derive(Clone, Copy, Default, Data)]
struct Small {
    kind: u8,
    at: u16,
}

#[derive(Clone, Default, Data)]
struct Records {
    #[data(owned)]
    records: Vec<Small>,
}

components! { resources: [Bytes, Records], }

/// A world of a byte list and a list of three-byte records, each of `Args`
/// mebibytes.
struct Lists;

impl Game for Lists {
    type Args = u32;
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, mebibytes: &u32) {
        let n = (*mebibytes as usize) << 20;
        let bytes = (0..n).map(|i| (i * 7) as u8).collect();
        w.insert_resource(Bytes { bytes });
        let small = |i: usize| Small {
            kind: i as u8,
            at: (i >> 8) as u16,
        };
        let records = (0..n / 3).map(small).collect();
        w.insert_resource(Records { records });
    }
    fn tick(_: &mut World, _: &Input, _: &u32) {}
}

fn timed<T>(runs: &mut Vec<u128>, f: impl FnOnce() -> T) -> T {
    let at = Instant::now();
    let out = std::hint::black_box(f());
    runs.push(at.elapsed().as_nanos());
    out
}

fn print(what: &str, mebibytes: u32, runs: &[u128]) {
    let runs: Vec<_> = runs.iter().map(u128::to_string).collect();
    println!("{what} {mebibytes} {}", runs.join(" "));
}

#[test]
#[ignore = "a measurement, not a check"]
fn save_and_load_of_large_lists() {
    for mebibytes in [1, 16] {
        let sim = Sim::new::<Lists>(mebibytes, 1, Identity::default()).unwrap();
        let world = sim.world();
        let bytes = data::encode(&world.resource::<Bytes>().bytes);
        let records = data::encode(&world.resource::<Records>().records);
        let [mut save, mut load, mut byte_list, mut record_list] = [(); 4].map(|_| Vec::new());
        for _ in 0..9 {
            let saved = timed(&mut save, || sim.save());
            drop(timed(&mut load, || Sim::load::<Lists>(&saved).unwrap()));
            let decoded = timed(&mut byte_list, || data::decode::<Vec<u8>>(&bytes));
            assert!(decoded.is_ok_and(|list| list.len() == (mebibytes as usize) << 20));
            let decoded = timed(&mut record_list, || data::decode::<Vec<Small>>(&records));
            assert!(decoded.is_ok());
        }
        print("save", mebibytes, &save);
        print("load", mebibytes, &load);
        print("decode-bytes", mebibytes, &byte_list);
        print("decode-records", mebibytes, &record_list);
    }
}
