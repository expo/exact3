//! Baked AOT safe-Rust modules generated at build time.
#![forbid(unsafe_code)]
#![allow(
    unused_variables,
    unused_mut,
    unused_assignments,
    dead_code,
    unreachable_code
)]

pub mod j4 {
    include!(concat!(env!("OUT_DIR"), "/aot_j4.rs"));
}

pub mod j5 {
    include!(concat!(env!("OUT_DIR"), "/aot_j5.rs"));
}

pub static MODULES: &[&exact_js_vm::aot::CompiledModule] = &[&j4::AOT_J4, &j5::AOT_J5];
