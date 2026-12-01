#![cfg_attr(all(target_arch = "wasm32", not(test)), no_std)]

#[cfg(all(target_arch = "wasm32", not(test)))]
mod wasm;
#[cfg(any(target_arch = "wasm32", test))]
mod wire;
