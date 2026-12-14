//! The integration laws share one program and one set of fixture games.
mod games;
mod publications;

#[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
#[path = "../../render-core/tests/suite/registered.rs"]
mod registered;

#[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
#[test]
fn every_test_file_is_registered() {
    registered::check();
}

#[path = "autosave_019.rs"]
mod autosave_019;
#[path = "before.rs"]
mod before;
#[path = "boundary.rs"]
mod boundary;
#[path = "content_difference.rs"]
mod content_difference;
#[path = "content_initialisers.rs"]
mod content_initialisers;
#[path = "cow_paging_020.rs"]
mod cow_paging_020;
#[path = "cues.rs"]
mod cues;
#[path = "data.rs"]
mod data;
#[path = "deadlines.rs"]
mod deadlines;
#[path = "declarations.rs"]
mod declarations;
#[path = "derive_names.rs"]
mod derive_names;
#[path = "description.rs"]
mod description;
#[path = "edges.rs"]
mod edges;
#[path = "fallback_contract.rs"]
mod fallback_contract;
#[path = "frozen_snapshot_018.rs"]
mod frozen_snapshot_018;
#[path = "gather.rs"]
mod gather;
#[path = "hash.rs"]
mod hash;
#[path = "held.rs"]
mod held;
#[path = "hier/main.rs"]
mod hier;
#[path = "hints.rs"]
mod hints;
#[path = "input.rs"]
mod input;
#[path = "input_current.rs"]
mod input_current;
#[path = "input_fixes.rs"]
mod input_fixes;
#[path = "input_tags.rs"]
mod input_tags;
#[path = "inspect.rs"]
mod inspect;
#[path = "lending.rs"]
mod lending;
#[path = "lens_validation.rs"]
mod lens_validation;
#[path = "look_bake.rs"]
mod look_bake;
#[path = "look_rows.rs"]
mod look_rows;
#[path = "marks.rs"]
mod marks;
#[path = "measure_lists.rs"]
mod measure_lists;
#[path = "paged.rs"]
mod paged;
#[path = "paged_bulk.rs"]
mod paged_bulk;
#[path = "paged_comparison.rs"]
mod paged_comparison;
#[path = "paged_difference.rs"]
mod paged_difference;
#[path = "paged_edit_work.rs"]
mod paged_edit_work;
#[path = "paged_identity.rs"]
mod paged_identity;
#[path = "paged_range.rs"]
mod paged_range;
#[path = "paged_set.rs"]
mod paged_set;
#[path = "paged_unwind.rs"]
mod paged_unwind;
#[path = "present_fixes.rs"]
mod present_fixes;
#[path = "present_reads.rs"]
mod present_reads;
#[path = "queued.rs"]
mod queued;
#[path = "render.rs"]
mod render;
#[path = "rig.rs"]
mod rig;
#[path = "rig_fixes.rs"]
mod rig_fixes;
#[path = "roll_at.rs"]
mod roll_at;
#[path = "sampling.rs"]
mod sampling;
#[path = "save_evolution_017.rs"]
mod save_evolution_017;
#[path = "save_loading.rs"]
mod save_loading;
#[path = "scopes_at_one_place.rs"]
mod scopes_at_one_place;
#[path = "scratch.rs"]
mod scratch;
#[path = "scratch_boundaries.rs"]
mod scratch_boundaries;
#[path = "slice.rs"]
mod slice;
#[path = "spare.rs"]
mod spare;
#[path = "staged.rs"]
mod staged;
#[path = "tools.rs"]
mod tools;
#[path = "track_deadline.rs"]
mod track_deadline;
#[path = "track_phase.rs"]
mod track_phase;
#[path = "view_machine.rs"]
mod view_machine;
#[path = "view_resize.rs"]
mod view_resize;
