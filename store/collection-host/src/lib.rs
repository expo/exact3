pub mod queue;
pub mod slab;

#[cfg(any(test, target_arch = "wasm32"))]
mod schema;

#[cfg(any(test, target_arch = "wasm32"))]
mod source;

#[cfg(target_arch = "wasm32")]
mod view;

#[cfg(target_arch = "wasm32")]
mod wasm;

#[cfg(target_arch = "wasm32")]
#[path = "../../web-host/src/debt.rs"]
mod debt;
#[cfg(target_arch = "wasm32")]
#[path = "../../web-host/src/files.rs"]
mod files;
#[cfg(target_arch = "wasm32")]
#[path = "../../web-host/src/packet.rs"]
mod packet;
#[cfg(target_arch = "wasm32")]
#[path = "../../web-host/src/pool.rs"]
mod pool;
