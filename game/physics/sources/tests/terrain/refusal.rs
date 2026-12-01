//! Preserve the complete boundary when an input refuses after revising a clone.
use super::*;
use src::rigid::{Change, Part, RigidSource, RigidTiles, SourceError, TileReceipt};
struct Refusing<'a> {
    source: RigidTiles<'a>,
    error: SourceError,
}
impl RigidSource for Refusing<'_> {
    type Receipt = TileReceipt;
    fn binding(&self) -> src::Binding {
        self.source.binding()
    }
    fn motion(&self) -> src::SourceMotion {
        self.source.motion()
    }
    fn revise(
        &self,
        seen: &mut Option<TileReceipt>,
        budget: &mut src::Budget,
        each: &mut dyn FnMut(Change),
    ) -> Result<bool, SourceError> {
        self.source.revise(seen, budget, each)?;
        Err(self.error)
    }
}
#[test]
fn every_source_refusal_keeps_its_payload_and_the_nonempty_budget() {
    let mut s = sim();
    let owner = s.edit(|w| w.spawn(()));
    let mut f = Floor::new(&Draw::new(Law::Depth, || 0), owner);
    let motion = src::SourceMotion::Fixed;
    let mut b = ample();
    s.edit(|w| f.step(w, false, motion, &mut b)).unwrap();
    let used = b;
    f.layer.set([0, 0], Cell::EMPTY);
    f.watch.observe(owner, &f.layer, &mut f.edits).unwrap();
    let before = s.save();
    let edits = f.edits.clone();
    let binding = src::Binding {
        collider: owner,
        root: None,
        on: 1,
        touches: !0,
        friction: 0.,
        restitution: 0.,
    };
    for error in [
        SourceError::Window { owner },
        SourceError::Grid { owner },
        SourceError::Capacity {
            owner,
            charge: Charge::Retained,
            limit: 175,
            needed: 224,
            available: 173,
        },
        SourceError::Unrepresentable {
            owner,
            part: Part::cell([0, 0]),
        },
        SourceError::Provenance { owner },
        SourceError::Trajectory { owner },
        SourceError::PlanarSection { owner },
    ] {
        let r = Refusing {
            source: RigidTiles {
                binding,
                motion,
                layer: &f.layer,
                edits: &f.edits,
                watch: &f.watch,
            },
            error,
        };
        let result = s.edit(|w| sources::step(w, &mut [src::Input::TileSource(&r)], &mut b));
        assert_eq!(result.err(), Some(src::Refusal::Source(error)));
        assert_eq!(s.save(), before);
        assert!(edits == f.edits);
        assert_eq!(b, used);
    }
    s.edit(|w| f.step(w, false, motion, &mut b)).unwrap();
    assert!(b.used(Charge::Visits) > used.used(Charge::Visits));
}
#[test]
fn provenance_domain_and_a_nonrigid_path_refuse_before_publication() {
    let mut s = sim();
    let owner = s.edit(|w| w.spawn(()));
    let mut f = Floor::new(&Draw::new(Law::Depth, || 0), owner);
    let mut b = ample();
    s.edit(|w| f.step(w, false, src::SourceMotion::Fixed, &mut b))
        .unwrap();
    let before = s.save();
    let used = b;
    let cell = [1_048_579, 0];
    f.layer.set(
        cell,
        Cell {
            tile: 1,
            flags: SOLID,
        },
    );
    let r = s.edit(|w| f.step(w, false, src::SourceMotion::Fixed, &mut b));
    assert_eq!(
        r.err(),
        Some(src::Refusal::Source(SourceError::Provenance { owner }))
    );
    f.watch.observe(owner, &f.layer, &mut f.edits).unwrap();
    let r = s.edit(|w| f.step(w, false, src::SourceMotion::Fixed, &mut b));
    assert_eq!(r.err(), Some(src::Refusal::Domain { owner }));
    let mut pose = Pose::IDENTITY;
    pose.scale = Vec3::splat(2.);
    let r = s.edit(|w| {
        f.step(
            w,
            false,
            src::SourceMotion::Jump {
                previous: None,
                current: pose,
            },
            &mut b,
        )
    });
    assert_eq!(
        r.err(),
        Some(src::Refusal::Source(SourceError::Trajectory { owner }))
    );
    assert_eq!(s.save(), before);
    assert_eq!(b, used);
}

#[test]
fn patch_rows_share_the_accepted_map_limit_with_manifolds() {
    let mut s = sim();
    let owner = s.edit(|w| {
        body(w, 0.5, 1.2, 2, circle(0.2));
        w.resource_mut::<Limits>().max_map_row_slots = 1;
        w.spawn(())
    });
    let mut f = Floor::new(&Draw::new(Law::Depth, || 0), owner);
    let mut b = ample();
    let before = s.save();
    let r = s.edit(|w| f.step(w, false, src::SourceMotion::Fixed, &mut b));
    assert!(
        matches!(r,Err(src::Refusal::Physics(StepError::Capacity{field:"max_map_row_slots",required,..})) if required>1)
    );
    assert_eq!(s.save(), before);
    assert_eq!(b.used(Charge::Retained), 0);
    s.edit(|w| w.resource_mut::<Limits>().max_map_row_slots = 256);
    s.edit(|w| f.step(w, false, src::SourceMotion::Fixed, &mut b))
        .unwrap();
}
