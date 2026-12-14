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
#[path = "contact_shadows.rs"]
mod contact_shadows;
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
#[path = "multipass_depth.rs"]
mod multipass_depth;
#[path = "no_naga_or_wgsl.rs"]
mod no_naga_or_wgsl;
#[path = "scale.rs"]
mod scale;
#[path = "scratch.rs"]
mod scratch;
