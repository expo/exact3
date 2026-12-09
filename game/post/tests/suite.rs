#[cfg(any(not(target_arch = "wasm32"), debug_assertions))]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod lit_scene;

#[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
#[path = "../../render-core/tests/suite/registered.rs"]
mod registered;

#[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
#[test]
fn every_test_file_is_registered() {
    registered::check();
}

#[path = "bloom.rs"]
mod bloom;
#[path = "cinematic_post.rs"]
mod cinematic_post;
#[path = "declaration.rs"]
mod declaration;
#[path = "linear.rs"]
mod linear;
#[path = "lit.rs"]
mod lit;
#[path = "lit_cost.rs"]
mod lit_cost;
#[path = "lit_cull.rs"]
mod lit_cull;
#[path = "lit_regressions.rs"]
mod lit_regressions;
#[path = "no_naga_or_wgsl.rs"]
mod no_naga_or_wgsl;
#[path = "scratch.rs"]
mod scratch;
