use super::*;
use src::rigid::{Accepted, Feature, Part, PartFeature};

fn course(d: &Draw, at: Pose) -> (Sim, Floor, Entity) {
    let mut s = sim();
    let (owner, mover) = s.edit(|w| {
        no_gravity(w);
        let owner = w.spawn(());
        let mover = body(w, at.translation.x, at.translation.y, 2, circle(0.25));
        w.insert(mover, Transform(at));
        (owner, mover)
    });
    (s, Floor::new(d, owner), mover)
}

fn drive(s: &mut Sim, f: &mut Floor, mover: Entity, vx: f32, vy: f32) {
    s.edit(|w| {
        velocity(w, mover, vx, vy);
        f.step(w, false, src::SourceMotion::Fixed, &mut ample())
    })
    .unwrap();
}

// Look the exposed edge up by its absolute cell, then read the name and
// patch numbers actually published in the body's contact seeds.
fn corner(s: &Sim, owner: Entity, x: i32) -> ([u32; 2], u32) {
    let saved = s.world().resource::<SavedGround>();
    let slots = &saved.iter().next().unwrap().slots;
    let part = Part::cell([x, 0]);
    let tile = tile_receipt(&saved, owner)
        .part(part, &mut ample())
        .unwrap()
        .unwrap();
    let patches = [0, 3].map(|face| slots.get(tile.patch(0, face).unwrap()).unwrap());
    let mut edge = tile.feature(0, Feature::Edge(10)).unwrap();
    assert!(edge.exposed);
    src::Names::default()
        .feature(slots, owner, part, &mut edge)
        .unwrap();
    assert!(edge.ordinal > PartFeature::FACE);
    let metas = s.world().resource::<Metas>();
    assert_eq!(metas.0.len(), 2);
    let mut found = false;
    for (key, meta) in metas.0.iter() {
        assert!(patches.contains(&key.low_subshape));
        for feature in &meta.features[..usize::from(meta.count)] {
            if feature[0] != PartFeature::FACE {
                assert_eq!(feature[0], edge.ordinal, "corner at {x}");
                found = true;
            }
        }
    }
    assert!(found, "the contact lost the exposed corner at {x}");
    (patches, edge.ordinal)
}

#[test]
fn distant_exposed_corners_keep_the_fresh_endpoints_names_and_seeds() {
    let mut n = 17u32;
    let mut d = draw(-8300, 1, SOLID);
    for _ in 0..8 {
        n = n.wrapping_mul(1664525).wrapping_add(1013904223);
        let x = d.tiles.last().unwrap().0 + 2 + (n >> 31) as i32;
        d.tiles.push((x, SOLID));
    }
    let at = Pose {
        translation: Vec3::new(d.offset as f32, 1.75, 0.),
        ..Pose::IDENTITY
    };
    let (mut s, mut f, mover) = course(&d, at);
    for &(cell, _) in &d.tiles {
        let x = (d.offset + cell) as f32 - 1. / 64.;
        let p = s.world().require::<Transform>(mover).0.translation;
        drive(&mut s, &mut f, mover, 0., (1.75 - p.y) * 60.);
        drive(&mut s, &mut f, mover, (x - p.x) * 60., 0.);
        let y = s.world().require::<Transform>(mover).0.translation.y;
        drive(&mut s, &mut f, mover, 0., (1.25 - y) * 60.);
        drive(&mut s, &mut f, mover, 0., -0.5);
        let p = s.world().require::<Transform>(mover).0.translation;
        assert!((p.x - x).abs() < 0.02 && (p.y - 1.25).abs() < DEPTH);
        corner(&s, f.owner, d.offset + cell);
    }
    let end = s.world().require::<Transform>(mover).0;
    let (mut fresh, mut local, other) = course(&d, end);
    let x = d.offset + d.tiles.last().unwrap().0;
    for (world, floor, ball) in [(&mut s, &mut f, mover), (&mut fresh, &mut local, other)] {
        world.edit(|w| w.resource_mut::<Gravity>().acceleration[1] = -10.);
        drive(world, floor, ball, 0., -0.5);
    }
    let names = corner(&s, f.owner, x);
    assert_eq!(names, corner(&fresh, local.owner, x));
    let slots = |s: &Sim| {
        s.world()
            .resource::<SavedGround>()
            .iter()
            .next()
            .unwrap()
            .slots
            .clone()
    };
    assert!(
        slots(&s) == slots(&fresh),
        "saved patch and far name maps differ"
    );
    let seeds = |s: &Sim| {
        let impulses = s.world().resource::<Impulses>();
        assert!(impulses.0.iter().any(|(_, i)| i.jn.iter().any(|j| *j > 0.)));
        s.world()
            .resource::<Metas>()
            .0
            .iter()
            .map(|(k, m)| (*k, *m, *impulses.0.get(k).unwrap()))
            .collect::<Vec<_>>()
    };
    assert_eq!(seeds(&s), seeds(&fresh));
    eprintln!(
        "{} exposed corners to {end:?}, patches and far name {names:?}, {} seeds",
        d.tiles.len(),
        seeds(&s).len()
    );
}
