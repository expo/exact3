#![deny(unsafe_op_in_unsafe_fn)]

mod bytecode;
mod heap;
mod image;
mod kernels;
#[cfg_attr(feature = "two-word", path = "value_two.rs")]
mod value;
mod vm;

pub use bytecode::{Function, Instr, Op, Program};
pub use heap::{Cell, Heap, Key, Property, Shape, Slots};
pub use kernels::{Kernel, kernel, names};
pub use value::Value;
pub use vm::{Config, Dispatch, FuelMode, GeneratorLayout, RunError, RunState, Vm};
