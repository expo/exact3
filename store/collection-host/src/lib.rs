pub mod queue;

#[cfg(any(test, target_arch = "wasm32"))]
mod schema;

#[cfg(any(test, target_arch = "wasm32"))]
mod source;

#[cfg(target_arch = "wasm32")]
mod view;

#[cfg(target_arch = "wasm32")]
mod wasm;
/// Whether this link root selects the request-correlated view operations. The library is
/// the canonical collection Wasm; `src/slab.rs`, the `projected-collection` example,
/// includes this file as the projected one. Each is its own link unit, without a feature.
#[cfg(target_arch = "wasm32")]
const PROJECTED: bool = matches!(module_path!().as_bytes(), b"projected_collection");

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
