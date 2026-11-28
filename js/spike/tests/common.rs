#![allow(dead_code)]
use exact_js_spike::kernels::{Kernel, KERNELS};
use exact_js_spike::realm::*;
use exact_js_spike::value::Value;

pub const BIG: i64 = 2_000_000_000;

pub fn main_of(vm: &Vm) -> Value {
    vm.roots[R_MAIN]
}

/// One uninterrupted call: (answer, fuel spent).
pub fn whole(k: &Kernel) -> (Value, u64) {
    let (mut vm, _) = (k.build)(true);
    let m = main_of(&vm);
    match vm.start(m, BIG) {
        Outcome::Done(v) => (v, vm.fuel_spent()),
        o => panic!("{}: {o:?}", k.name),
    }
}

/// Runs to the end in slices of `slice` units, calling `between` at each
/// stop: (answer, fuel spent, stops).
pub fn sliced(k: &Kernel, slice: i64, mut between: impl FnMut(&mut Vm)) -> (Value, u64, u64) {
    let (mut vm, _) = (k.build)(true);
    let m = main_of(&vm);
    let mut o = vm.start(m, slice);
    let mut stops = 0;
    loop {
        match o {
            Outcome::Done(v) => return (v, vm.fuel_spent(), stops),
            Outcome::Fuel => {
                stops += 1;
                between(&mut vm);
                o = vm.resume(slice, &mut NoHost);
            }
            o => panic!("{}: {o:?}", k.name),
        }
    }
}

pub fn kernel(name: &str) -> &'static Kernel {
    KERNELS.iter().find(|k| k.name == name).unwrap()
}

/// The largest block's cost: how far below its budget a block-fuel stop may
/// fall.
pub fn max_block(vm: &Vm) -> u64 {
    vm.prog.funcs.iter().flat_map(|f| f.cost.iter()).copied().max().unwrap_or(1) as u64
}
