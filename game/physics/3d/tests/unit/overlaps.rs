use crate::fallback_tests::common::*;

/// Forty awake boxes resting apart on a floor, so a step lists overlapping leaves in
/// one batch; then the first box is moved against the second. Whether the step
/// after the move touches the pair.
fn moved_box_touches(stale: bool) -> bool {
    let mut sim = scene();
    let boxes = sim.edit(|w| {
        w.resource_mut::<PhysicsConfig>().quiet_ticks = 65535;
        floor(w);
        (0..40)
            .map(|i| body(w, 3. * i as f32, 0.5, 2, block(0.5, 0.5)))
            .collect::<Vec<_>>()
    });
    sim.step(30);
    sim.edit(|w| {
        w.capability_mut::<Physics3D>().state.0.tree.stale = stale;
        let mut pose = w.require::<Transform>(boxes[0]).0;
        pose.translation.x = 3. - 0.999;
        w.insert(boxes[0], Transform(pose));
    });
    sim.step(1);
    let pair = Pair::new(
        EntityKey::from_entity(boxes[0]),
        EntityKey::from_entity(boxes[1]),
    )
    .unwrap();
    let touching = sim.world().resource::<TouchingSet>().0.get(&pair).is_some();
    touching
}
#[test]
fn a_leaf_that_moves_relists_the_overlapping_pairs() {
    assert!(moved_box_touches(false));
}
#[test]
fn seeded_stale_pair_list_misses_the_new_contact() {
    assert!(!moved_box_touches(true));
}
type Pairs = Vec<(u32, u32)>;
/// The pairs a settling pile's tree keeps listing, each as (low, high), sorted, beside
/// those a fresh descent of the same tree lists, and how many listings were partial.
fn kept_and_fresh(stale: bool) -> (Pairs, Pairs, u32) {
    let mut sim = scene();
    sim.edit(|w| {
        w.resource_mut::<PhysicsConfig>().quiet_ticks = 65535;
        stack(w, 4, 4, true);
        w.capability_mut::<Physics3D>().state.0.tree.stale = stale;
    });
    sim.step(60);
    let sorted = |pairs: &[(u32, u32)]| {
        let mut v: Vec<_> = pairs.iter().map(|&(i, j)| (i.min(j), i.max(j))).collect();
        v.sort_unstable();
        v
    };
    sim.edit(|w| {
        let tree = &mut w.capability_mut::<Physics3D>().state.0.tree;
        let mut fresh = tree.clone();
        fresh.listed = false;
        let mut kept = Vec::new();
        tree.overlapping(|i, j| kept.push((i, j)));
        assert!(tree.held().2, "the pile's listing is within its bound");
        let mut again = Vec::new();
        fresh.overlapping(|i, j| again.push((i, j)));
        assert!(kept.len() > 500, "{} pairs", kept.len());
        (sorted(&kept), sorted(&again), tree.partial_listings)
    })
}
#[test]
#[ignore = "settles a pile; runs hourly"]
fn pairs_kept_across_moves_equal_a_fresh_listing() {
    let (kept, fresh, partial) = kept_and_fresh(false);
    assert!(partial > 10, "{partial} partial listings");
    assert_eq!(kept, fresh);
}
#[test]
#[ignore = "settles a pile; runs hourly"]
fn seeded_ignored_moves_differ_from_a_fresh_listing() {
    let (kept, fresh, _) = kept_and_fresh(true);
    assert_ne!(kept, fresh);
}
/// `n` awake boxes stacked at one place whose filters admit no pair of them, stepped
/// `ticks` times with the listing bound at `bound`: what the tree then holds.
fn colocated(n: usize, ticks: u64, bound: Option<usize>) -> (usize, usize, bool) {
    let mut sim = scene();
    sim.edit(|w| {
        w.resource_mut::<PhysicsConfig>().quiet_ticks = 65535;
        no_gravity(w);
        w.capability_mut::<Physics3D>().state.0.tree.pair_bound = bound;
        for _ in 0..n {
            let e = body(w, 0., 0., 2, block(0.5, 0.5));
            let masked = Collider {
                on: 1,
                touches: 2,
                ..Collider::new(block(0.5, 0.5))
            };
            w.insert(e, masked);
        }
    });
    sim.step(ticks);
    sim.edit(|w| w.capability::<Physics3D>().state.0.tree.held())
}
fn within_bound(n: usize, seed: Option<usize>) {
    // The stated bound: sixteen pairs a slot, for the n boxes and one spare slot.
    let bound = 16 * (n + 1) + 64;
    let (pairs, moves, listed) = colocated(n, 3, seed);
    assert!(n * (n - 1) / 2 > 4 * bound, "{n} boxes overflow the bound");
    assert!(!listed, "an overflowing listing is dropped");
    assert!(pairs <= 2 * bound, "{pairs} pairs held, bound {bound}");
    assert!(moves * 4 <= n + 8, "{moves} moves held");
}
#[test]
fn colocated_masked_boxes_hold_a_bounded_listing() {
    within_bound(600, None);
}
#[test]
#[should_panic(expected = "an overflowing listing is dropped")]
fn seeded_unbounded_listing_is_refused() {
    within_bound(600, Some(usize::MAX));
}
#[test]
#[ignore = "streams 128 million masked pairs; runs hourly"]
fn sixteen_thousand_colocated_masked_boxes_hold_a_bounded_listing() {
    // An unbounded listing would hold 127,992,000 pairs, about a gigabyte.
    within_bound(16_000, None);
}
/// The digest after a box slides into its neighbour in the forty-box line, with the
/// tree's listing bound at `bound` pairs.
fn line_digest(bound: Option<usize>) -> u64 {
    let mut sim = scene();
    let first = sim.edit(|w| {
        w.resource_mut::<PhysicsConfig>().quiet_ticks = 65535;
        floor(w);
        w.capability_mut::<Physics3D>().state.0.tree.pair_bound = bound;
        let boxes: Vec<_> = (0..40)
            .map(|i| body(w, 3. * i as f32, 0.5, 2, block(0.5, 0.5)))
            .collect();
        boxes[0]
    });
    sim.step(2);
    sim.edit(|w| velocity(w, first, 12., 0.));
    sim.step(30);
    sim.hash()
}
#[test]
fn the_listing_bound_changes_no_step() {
    let listed = line_digest(None);
    assert_eq!(line_digest(Some(0)), listed);
    assert_eq!(line_digest(Some(3)), listed);
}
/// The forty-box line with its first box sliding toward the second, saved before they
/// meet: the digests 30 ticks on of the world that kept running, of it restored to the
/// checkpoint, of a fork and of the save loaded. With `stale`, the running world's
/// listing ignores moves, which no saved byte records.
fn continuations(stale: bool) -> [u64; 4] {
    let mut sim = scene();
    let first = sim.edit(|w| {
        w.resource_mut::<PhysicsConfig>().quiet_ticks = 65535;
        floor(w);
        let boxes: Vec<_> = (0..40)
            .map(|i| body(w, 3. * i as f32, 0.5, 2, block(0.5, 0.5)))
            .collect();
        boxes[0]
    });
    sim.step(2);
    sim.edit(|w| velocity(w, first, 12., 0.));
    sim.step(1);
    sim.hold_confirmation();
    let cp = sim.checkpoint();
    let save = sim.save();
    let budget = exact_game_core::ForkBudget {
        bytes: u64::MAX,
        ticks: 64,
    };
    let mut fork = sim.fork(budget).unwrap();
    sim.edit(|w| w.capability_mut::<Physics3D>().state.0.tree.stale = stale);
    sim.step(30);
    let original = sim.hash();
    sim.restore(&cp).unwrap();
    sim.step(30);
    let restored = sim.hash();
    fork.step(30);
    let mut loaded = Sim::load::<Scene>(&save).unwrap();
    loaded.step(30);
    [original, restored, fork.hash(), loaded.hash()]
}
#[test]
fn a_restored_forked_or_loaded_world_takes_the_same_steps() {
    let [original, rest @ ..] = continuations(false);
    assert_eq!(rest, [original; 3]);
}
#[test]
fn seeded_unsaved_listing_diverges_from_the_loaded_world() {
    let [original, restored, fork, loaded] = continuations(true);
    assert_ne!(original, loaded);
    assert_eq!([restored, fork], [loaded; 2]);
}
/// Ten boxes sliding across a floor for 200 ticks never step as a batch, so their
/// tree keeps no listing and records no moves however long they slide.
#[test]
fn a_small_world_records_no_moves() {
    let mut sim = scene();
    sim.edit(|w| {
        w.resource_mut::<PhysicsConfig>().quiet_ticks = 65535;
        floor(w);
        for i in 0..10 {
            let e = body(w, 3. * i as f32, 0.5, 2, block(0.5, 0.5));
            velocity(w, e, 4., 0.);
        }
    });
    sim.step(200);
    let held = sim.edit(|w| w.capability::<Physics3D>().state.0.tree.held());
    assert_eq!(held, (0, 0, false));
}
