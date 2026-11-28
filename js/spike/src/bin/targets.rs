//! G5: the same answers, fuel, collections and image bytes on every target.
//! Natively, `targets emit` prints the table for this build; built for
//! wasm32 with that table in `expect.txt`, `main` answers 0 when every row
//! matches and the failing row's number otherwise.

use exact_js_spike::kernels::KERNELS;
use exact_js_spike::realm::{NoHost, Outcome, R_MAIN};

fn digest(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for x in b {
        h ^= *x as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// One row a kernel: answer bits, fuel, collections, charge, and the digest
/// of an image taken at a third of the run (restored and finished, too).
fn rows() -> Vec<String> {
    let mut out = vec![];
    for k in KERNELS {
        let (mut vm, _) = (k.build)(true);
        let m = vm.roots[R_MAIN];
        let Outcome::Done(v) = vm.start(m, 2_000_000_000) else { panic!() };
        let fuel = vm.fuel_spent();
        let (mut cut, _) = (k.build)(true);
        let m = cut.roots[R_MAIN];
        assert_eq!(cut.start(m, (fuel / 3) as i64), Outcome::Fuel);
        let image = cut.image();
        let mut back = exact_js_spike::realm::Vm::restore(cut.prog.clone(), &image).unwrap();
        let Outcome::Done(v2) = back.resume(2_000_000_000, &mut NoHost) else { panic!() };
        assert_eq!(v, v2);
        out.push(format!(
            "{} {} {} {} {} {:016x} {}",
            k.name,
            v.bits(),
            fuel,
            vm.stats.gcs,
            vm.charged_bytes(),
            digest(&image),
            back.fuel_spent()
        ));
    }
    out
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("emit") {
        for r in rows() {
            println!("{r}");
        }
        return;
    }
    let expect: Vec<&str> = include_str!("../../expect.txt").lines().collect();
    let got = rows();
    for (i, (a, b)) in got.iter().zip(&expect).enumerate() {
        if a != b {
            std::process::exit(i as i32 + 1);
        }
    }
    if got.len() != expect.len() {
        std::process::exit(100);
    }
}
