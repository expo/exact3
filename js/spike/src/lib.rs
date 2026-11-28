//! A spike: the fastest interpreter core found that keeps the VM's
//! guarantees (no unsafe code, deterministic fuel, a memory budget, a
//! pointer-free image, a collector), run on hand-assembled kernels.
#![forbid(unsafe_code)]

pub mod asm;
pub mod image;
pub mod interp;
pub mod kernels;
pub mod kernels_composite;
pub mod realm;
pub mod sweep;
pub mod threaded;
pub mod value;
