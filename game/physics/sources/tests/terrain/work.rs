//! Receipt visits, changed parts and actual awake bodies at the tick boundary.
use super::*;
use exact_game_physics_sources as src;
use src::rigid::{Change, Charge, Moved, RigidSource, RigidTiles, SourceError, TileReceipt};
use src::tiles::{Cell, Layer, Rect, SOLID};
use std::cell::Cell as Count;

struct CountTiles<'a> {
    source: RigidTiles<'a>,
    changes: Count<[u32; 3]>,
    visits: Count<u64>,
}
impl RigidSource for CountTiles<'_> {
    type Receipt = TileReceipt;
    fn binding(&self) -> src::Binding {
        self.source.binding()
    }
    fn motion(&self) -> src::SourceMotion {
        self.source.motion()
    }
    fn revise(
        &self,
        was: &mut Option<TileReceipt>,
        b: &mut src::Budget,
        each: &mut dyn FnMut(Change),
    ) -> Result<bool, SourceError> {
        let before = b.used(Charge::Visits);
        let known = self.source.revise(was, b, &mut |c| {
            let mut n = self.changes.get();
            n[match c.moved() {
                Moved::Shape => 0,
                Moved::Faces => 1,
                Moved::Adjacency => 2,
            }] += 1;
            self.changes.set(n);
            each(c);
        })?;
        self.visits.set(b.used(Charge::Visits) - before);
        Ok(known)
    }
}
fn binding(owner: Entity) -> src::Binding {
    src::Binding {
        collider: owner,
        root: None,
        on: 1,
        touches: !0,
        friction: 0.,
        restitution: 0.,
    }
}
fn read_tiles(size: i32) {
    let mut sim = super::judge::sim();
    let owner = sim.edit(|w| w.spawn(()));
    let mut layer = Layer::default();
    layer.fill(
        Rect {
            min: [0, 0],
            max: [size, size],
        },
        Cell {
            tile: 1,
            flags: SOLID,
        },
    );
    let mut edits = src::TileEdits::of(&layer);
    let mut watch = src::TileWatch::default();
    watch.observe(owner, &layer, &mut edits).unwrap();
    let chunks = layer.chunks() as u64;
    let step = |sim: &mut Sim,
                layer: &Layer,
                edits: &mut src::TileEdits,
                watch: &src::TileWatch,
                b: &mut src::Budget| {
        let source = CountTiles {
            source: RigidTiles {
                binding: binding(owner),
                motion: src::SourceMotion::Fixed,
                layer,
                edits,
                watch,
            },
            changes: Count::default(),
            visits: Count::default(),
        };
        let result = sim.edit(|w| sources::step(w, &mut [src::Input::TileSource(&source)], b));
        let reading = (source.changes.get(), source.visits.get());
        if result.is_ok() {
            let obstacles = sim.world().resource::<SavedGround>();
            let receipt = tile_receipt(&obstacles, owner);
            edits.settle(receipt);
        }
        (result, reading)
    };
    let mut b = src::Budget::new(64 * chunks, 44 + 200 * chunks);
    step(&mut sim, &layer, &mut edits, &watch, &mut b)
        .0
        .unwrap();
    assert_eq!(b.used(Charge::Visits), 64 * chunks);
    let first_bytes = b.used(Charge::Retained);
    let x = size / 2 / 8 * 8;
    let add = |w: &mut World, x| body(w, x as f32 + 0.5, size as f32 + 0.2, 2, circle(0.2));
    let (near, far) = sim.edit(|w| (add(w, x), add(w, x + 1)));
    for _ in 0..120 {
        step(
            &mut sim,
            &layer,
            &mut edits,
            &watch,
            &mut super::judge::ample(),
        )
        .0
        .unwrap();
    }
    let pose = sim.world().require::<Transform>(far).0;
    for e in [near, far] {
        assert_ne!(sim.world().require::<Speed>(e).flags & FLAG_ASLEEP, 0);
    }
    let mut idle = src::Budget::new(0, first_bytes);
    step(&mut sim, &layer, &mut edits, &watch, &mut idle)
        .0
        .unwrap();
    layer.set([x, size - 1], Cell::EMPTY);
    let before = watch.compared();
    watch.observe(owner, &layer, &mut edits).unwrap();
    let compared = watch.compared() - before;
    let mut budget = super::judge::ample();
    let (report, (changes, revise)) = step(&mut sim, &layer, &mut edits, &watch, &mut budget);
    let active = report.unwrap().active_bodies;
    let list = budget.used(Charge::Visits) - revise;
    let held = budget.used(Charge::Retained);
    eprintln!("tiles {size}x{size}, first {} visits {first_bytes} bytes, idle {} visits, edit chunks={compared} revise={revise} changes={changes:?} list={list} retained={held} active={active}",64*chunks,idle.used(Charge::Visits));
    assert_eq!(compared, 1);
    assert_eq!(revise, 9);
    assert_eq!(changes[0], 1);
    assert!(changes.iter().sum::<u32>() <= 9);
    assert!((1..=4).contains(&list));
    assert_eq!(held, first_bytes + 8);
    assert_eq!(active, 1);
    assert_eq!(sim.world().require::<Speed>(near).flags & FLAG_ASLEEP, 0);
    assert_ne!(sim.world().require::<Speed>(far).flags & FLAG_ASLEEP, 0);
    assert_eq!(sim.world().require::<Transform>(far).0, pose);
}
fn read_heights(side: i32) {
    let mut sim = super::judge::sim();
    let owner = sim.edit(|w| w.spawn(()));
    let mut read = 0u64;
    let mut heights = src::Heights::read(Vec3::ZERO, 1., [0, 0], [side - 1, side - 1], |_| {
        read += 1;
        0.
    });
    let samples = (side as u64).pow(2);
    assert_eq!(read, samples);
    let held = 68 + 12 * samples;
    let mut step = |sim: &mut Sim, b: &mut src::Budget| {
        sim.edit(|w| {
            sources::step(
                w,
                &mut [src::Input::Heights {
                    binding: binding(owner),
                    motion: src::SourceMotion::Fixed,
                    heights: &mut heights,
                }],
                b,
            )
        })
    };
    let before = sim.hash();
    for charge in [Charge::Visits, Charge::Retained] {
        let mut b = src::Budget::new(
            samples - u64::from(charge == Charge::Visits),
            held - u64::from(charge == Charge::Retained),
        );
        assert!(
            matches!(step(&mut sim,&mut b),Err(src::Refusal::Source(SourceError::Capacity{charge:c,..})) if c==charge)
        );
        assert_eq!(sim.hash(), before);
        assert_eq!(b.used(Charge::Visits), 0);
        assert_eq!(b.used(Charge::Retained), 0);
    }
    let mut b = src::Budget::new(samples, held);
    step(&mut sim, &mut b).unwrap();
    assert_eq!(b.used(Charge::Visits), samples);
    assert_eq!(b.used(Charge::Retained), held);
    let e = sim.edit(|w| {
        let e = body(w, 2.5, 0.2, 2, circle(0.2));
        let mut p = w.require::<Transform>(e).0;
        p.translation.z = 2.5;
        w.insert(e, Transform(p));
        e
    });
    for _ in 0..120 {
        step(&mut sim, &mut super::judge::ample()).unwrap();
    }
    assert_ne!(sim.world().require::<Speed>(e).flags & FLAG_ASLEEP, 0);
    let mut idle = src::Budget::new(0, held);
    let report = step(&mut sim, &mut idle).unwrap();
    assert_eq!(report.active_bodies, 0);
    eprintln!("heights {side}x{side}, initializer={read} first visits={} bytes={}, idle visits={} bytes={} active={}",b.used(Charge::Visits),b.used(Charge::Retained),idle.used(Charge::Visits),idle.used(Charge::Retained),report.active_bodies);
}
#[test]
fn a_local_write_counts_only_its_neighbours_and_one_body() {
    read_tiles(32);
}
#[test]
fn a_kept_height_receipt_needs_no_cell_visits_asleep() {
    if SPATIAL {
        read_heights(16);
    }
}
#[test]
fn one_write_in_a_million_tiles() {
    read_tiles(1000);
}
#[test]
fn an_asleep_1024_by_1024_height_field() {
    if SPATIAL {
        read_heights(1024);
    }
}
