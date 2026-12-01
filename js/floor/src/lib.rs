//! A second interpreter for the compiler's bytecode, written for speed alone.
#![allow(clippy::missing_safety_doc)]
#![cfg_attr(feature = "tail", feature(explicit_tail_calls))]
#![cfg_attr(feature = "tail", allow(incomplete_features))]
pub mod arrays;
pub mod asyncgen;
pub mod bigints;
pub mod builtins;
pub mod carry;
pub mod dates;
pub mod decode;
pub mod forms;
pub mod gc;
pub mod generator;
pub mod heap;
pub mod helpers;
pub mod interp;
pub mod load;
pub mod members;
pub mod native;
pub mod objects;
pub mod promises;
pub mod proxies;
pub mod reflect;
pub mod regexps;
pub mod slow;
pub mod strings;
pub mod typed;
pub mod value;
#[cfg(target_arch = "x86_64")]
pub mod x64;

use heap::{Status, Vm};
use interp::*;

/// Which rules a run keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// 0 none, 1 a unit an instruction, 2 by block, 3 at checks only.
    pub fuel: u8,
    /// Allocation and the stack are held to a limit.
    pub mem: bool,
    /// 0 none, 1 a call clears its window, 2 liveness maps.
    pub roots: u8,
    pub count: bool,
    pub threaded: bool,
    /// The table form with the machine's assembler core, where the build
    /// has one for the configuration; elsewhere the table form alone.
    pub asm: bool,
    /// The table form on code whose hottest adjacent pairs are fused at
    /// load.
    pub fuse: bool,
}

type Runner = unsafe fn(*mut Vm, *mut u64);
macro_rules! runners {
    ($bits:expr, $threaded:expr, $($c:literal)*) => {
        match ($bits, $threaded) {
            $(($c, false) => run_loop::<$c> as Runner, ($c, true) => run_threaded::<$c> as Runner,)*
            other => panic!("configuration {other:?} is not built"),
        }
    };
}
fn runner(bits: u32, threaded: bool) -> Runner {
    runners!(bits, threaded, 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 21 33 37 41 45 70)
}

impl Config {
    pub fn bits(self) -> u32 {
        self.fuel as u32
            | if self.mem { MEM } else { 0 }
            | if self.roots == 1 { CLEAR } else { 0 }
            | if self.count { COUNT } else { 0 }
            | if self.asm { ASM } else { 0 }
    }
    pub fn options(self) -> load::Options {
        load::Options {
            keep_checks: matches!(self.fuel, 1 | 3) || self.count,
            block_fuel: self.fuel == 2,
            fuse: self.fuse,
        }
    }
    /// Sets a realm to run under this configuration.
    pub fn install(self, vm: &mut Vm) {
        let bits = self.bits();
        assert!(
            !self.asm || self.threaded,
            "the assembler core is a table form"
        );
        assert!(
            !self.fuse || self.threaded,
            "fused pairs run in the table form"
        );
        assert!(
            !self.fuse || self.fuel == 2,
            "pairs are fused under block fuel alone"
        );
        vm.fast = runner(bits, self.threaded);
        vm.runner = vm.fast;
        if self.fuel == 2 {
            vm.stepper = runner((bits & !(FUEL | ASM)) | FUEL_EACH | STEP, false);
        }
        vm.block_fuel_configured = self.fuel == 2;
        vm.mem_checked = self.mem;
        vm.counting = self.count;
        vm.gc_mode = self.roots;
        // SAFETY: the realm's arena is its own.
        unsafe { gc::set_limit(vm) };
    }
}

pub use heap::Status as Stop;
pub fn stopped(s: Status) -> &'static str {
    match s {
        Status::Fuel => "limit: fuel",
        Status::Heap => "limit: heap",
        Status::Thrown => "thrown",
        _ => "running",
    }
}
