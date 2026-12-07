//! Integration tests share the scene builders and each owns its renderer.
mod common;

#[test]
fn scheduled_pass_builder_example() {
    let pass = exact_game_render_core::ScheduledPass::color()
        .clear(None, false)
        .reads(&["shade"]);
    assert_eq!(
        (pass.name, pass.clear_depth, pass.reads),
        ("color", false, &["shade"][..])
    );
}

#[test]
fn draw_builder_example() {
    let draw = exact_game_render_core::Draw::new(0).words([7, 0]);
    assert_eq!((draw.words, draw.payload), ([7, 0], None));
}

#[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
#[path = "suite/registered.rs"]
mod registered;

#[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
#[test]
fn every_test_file_is_registered() {
    registered::check();
}

#[path = "arena.rs"]
mod arena;
#[path = "asset_geometry.rs"]
mod asset_geometry;
#[path = "changed_looks.rs"]
mod changed_looks;
#[path = "consumer_laws.rs"]
mod consumer_laws;
#[path = "counted.rs"]
mod counted;
#[path = "defects.rs"]
mod defects;
#[path = "displayed_tick.rs"]
mod displayed_tick;
#[path = "fallback_contract.rs"]
mod fallback_contract;
#[path = "frame_buffers.rs"]
mod frame_buffers;
#[path = "gpu.rs"]
mod gpu;
#[path = "hostless.rs"]
mod hostless;
#[path = "key_refusals.rs"]
mod key_refusals;
#[path = "keys.rs"]
mod keys;
#[path = "lazy_pipelines.rs"]
mod lazy_pipelines;
#[path = "lifetime_and_unwind.rs"]
mod lifetime_and_unwind;
#[path = "lifetimes.rs"]
mod lifetimes;
#[path = "lit_scheduled.rs"]
mod lit_scheduled;
#[path = "marked2.rs"]
mod marked2;
#[path = "mesh.rs"]
mod mesh;
#[path = "mesh_transfers.rs"]
mod mesh_transfers;
#[path = "mips.rs"]
mod mips;
#[path = "model_limit.rs"]
mod model_limit;
#[path = "notification_cost.rs"]
mod notification_cost;
#[path = "order_pose.rs"]
mod order_pose;
#[path = "passes.rs"]
mod passes;
#[path = "pose_ends.rs"]
mod pose_ends;
#[path = "pose_filter.rs"]
mod pose_filter;
#[path = "pose_partial.rs"]
mod pose_partial;
#[path = "pose_reads.rs"]
mod pose_reads;
#[path = "pose_remove_order.rs"]
mod pose_remove_order;
#[path = "pose_runs.rs"]
mod pose_runs;
#[path = "post_baseline.rs"]
mod post_baseline;
#[path = "producer_time.rs"]
mod producer_time;
#[path = "refusal_wire.rs"]
mod refusal_wire;
#[path = "refusals.rs"]
mod refusals;
#[path = "render_lens.rs"]
mod render_lens;
#[path = "restarts.rs"]
mod restarts;
#[path = "rig.rs"]
mod rig;
#[path = "rig_fixes.rs"]
mod rig_fixes;
#[path = "round2_mesh.rs"]
mod round2_mesh;
#[path = "round3.rs"]
mod round3;
#[path = "schedule2.rs"]
mod schedule2;
#[path = "scopes3.rs"]
mod scopes3;
#[path = "shelf_ready.rs"]
mod shelf_ready;
#[path = "shelf_waits.rs"]
mod shelf_waits;
#[path = "spatial_bound.rs"]
mod spatial_bound;
#[path = "spatial_transition.rs"]
mod spatial_transition;
#[path = "told_pose.rs"]
mod told_pose;
#[path = "track_text.rs"]
mod track_text;

#[path = "zero_base.rs"]
mod zero_base;
