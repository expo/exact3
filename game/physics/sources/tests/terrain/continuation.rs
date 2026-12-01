//! A saved write and a prescribed target on the far side of a checkpoint.
use super::*;
use exact_game_core::{Capability, Cost, Data, ForkBudget};
use exact_game_data::{DecodeError, Hasher, Reader, Writer};
use sources::{
    rigid::Endpoint,
    tiles::{Cell, Layer, ONE_WAY},
    SourceMotion, TileWatch,
};
use std::any::Any;

#[derive(Clone, PartialEq, Data)]
#[data(name = "exact.physics.fixture.ground")]
struct TileGround {
    tiles: Entity,
    resting: Entity,
    layer: Layer,
    edits: sources::TileEdits,
    motion: SourceMotion,
}
exact_game_core::components! { resources:[TileGround], }

mod height {
    use super::*;
    #[derive(Clone, PartialEq, Data)]
    #[data(name = "exact.physics.fixture.height_ground")]
    pub(super) struct Ground {
        pub owner: Entity,
        pub heights: sources::Heights,
    }
    exact_game_core::components! { resources:[Ground], }
}

/// On a load the first observation proves the saved layer against its record.
#[derive(Default)]
struct Watch(TileWatch);
impl Capability for Watch {
    fn name(&self) -> &'static str {
        "ground watch"
    }
    fn checkpoint(&self) -> Box<dyn Any> {
        Box::new(())
    }
    fn checkpoint_cost(&self) -> Cost {
        Cost::Bytes(0)
    }
    fn restore(&mut self, _: &dyn Any) {
        *self = Self::default();
    }
    fn save(&self, _: &mut Writer) {}
    fn load(&mut self, _: &mut Reader) -> Result<(), DecodeError> {
        *self = Self::default();
        Ok(())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
struct Course<const TILES: bool, const FIELD: bool>;
impl<const TILES: bool, const FIELD: bool> Game for Course<TILES, FIELD> {
    type Args = ();
    fn registration() -> Registration {
        let mut r = ground_registration::<TILES, FIELD>();
        if TILES {
            r = r.list(list()).capability(None, |_| Box::<Watch>::default());
        }
        if FIELD {
            r = r.list(height::list());
        }
        r
    }
    fn setup(w: &mut World, _: &()) {
        initialize(w, Some(limits()));
        if TILES {
            let tiles = body(w, 0., 0., MotionKind::KINEMATIC, circle(0.1));
            w.remove::<Collider>(tiles);
            let mut layer = Layer::default();
            for x in 0..4 {
                layer.set(
                    [x, 0],
                    Cell {
                        tile: 1,
                        flags: ONE_WAY,
                    },
                );
            }
            let resting = body(w, 0.5, 1.25, 2, circle(0.25));
            select_sweep(w, resting, true);
            let edits = sources::TileEdits::of(&layer);
            w.insert_resource(TileGround {
                tiles,
                resting,
                layer,
                edits,
                motion: SourceMotion::Advance {
                    previous: Pose::IDENTITY,
                    current: Pose::IDENTITY,
                },
            });
        }
        if FIELD {
            let owner = w.spawn(());
            let heights =
                sources::Heights::read(Vec3::new(5., 0., -1.), 1., [0, 0], [4, 2], |[x, z]| {
                    if x == 3 && z == 1 {
                        0.25
                    } else {
                        0.
                    }
                });
            body(w, 6., 0.25, 2, block(0.25, 0.25));
            w.insert_resource(height::Ground { owner, heights });
        }
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        let mut tile = TILES.then(|| w.resource::<TileGround>().clone());
        let mut field = FIELD.then(|| w.resource::<height::Ground>().clone());
        let mut watch = TILES.then(|| std::mem::take(&mut w.capability_mut::<Watch>().0));
        let binding = |collider, root| sources::Binding {
            collider,
            root,
            on: 1,
            touches: !0,
            friction: 0.,
            restitution: 0.,
        };
        let mut inputs = Vec::new();
        if let (Some(a), Some(watch)) = (&mut tile, &mut watch) {
            watch.observe(a.tiles, &a.layer, &mut a.edits).unwrap();
            inputs.push(sources::Input::Tiles {
                binding: binding(a.tiles, Some(a.tiles)),
                motion: a.motion,
                layer: &a.layer,
                edits: &mut a.edits,
                watch,
            });
        }
        if let Some(h) = &mut field {
            inputs.push(sources::Input::Heights {
                binding: binding(h.owner, None),
                motion: SourceMotion::Fixed,
                heights: &mut h.heights,
            });
        }
        sources::step(w, &mut inputs, &mut sources::Budget::new(1 << 20, 1 << 24)).unwrap();
        drop(inputs);
        if let (Some(mut a), Some(watch)) = (tile, watch) {
            let end = a.motion.placement(Endpoint::End).unwrap();
            a.motion = SourceMotion::Advance {
                previous: end,
                current: end,
            };
            w.insert_resource(a);
            w.capability_mut::<Watch>().0 = watch;
        }
        if let Some(h) = field {
            w.insert_resource(h);
        }
    }
}
fn edit<const FIELD: bool>(w: &mut World, jump: bool) {
    let mut a = w.resource::<TileGround>().clone();
    a.layer.set([if jump { 1 } else { 0 }, 0], Cell::EMPTY);
    w.capability_mut::<Watch>()
        .0
        .observe(a.tiles, &a.layer, &mut a.edits)
        .unwrap();
    assert_eq!(a.edits.pending(), 1);
    if FIELD {
        let mut h = w.resource_mut::<height::Ground>();
        assert!(h.heights.set([if jump { 2 } else { 1 }, 1], -0.75));
        assert_eq!(h.heights.pending(), 1);
    }
    let previous = a.motion.placement(Endpoint::End).unwrap();
    if jump {
        let current = Pose {
            translation: previous.translation + Vec3::new(0.05, 0., 0.),
            ..previous
        };
        w.insert(a.tiles, Transform(current));
        a.motion = SourceMotion::Jump {
            previous: Some(previous),
            current,
        };
    } else {
        let current = Pose {
            translation: previous.translation + Vec3::new(0.125, 0.125, 0.),
            ..previous
        };
        move_kinematic(w, a.tiles, KinematicMotion::Pose(current)).unwrap();
        a.motion = SourceMotion::Advance { previous, current };
    }
    w.insert_resource(a);
}
pub fn scene_with_sources<const TILES: bool, const FIELD: bool>() -> Sim {
    Sim::new::<Course<TILES, FIELD>>((), 0, Identity::default()).unwrap()
}
pub fn digest<const FIELD: bool>() -> u64 {
    let mut live = scene_with_sources::<true, FIELD>();
    live.step(100);
    let resting = live.world().resource::<TileGround>().resting;
    let height = live.world().require::<Transform>(resting).0.translation.y;
    assert!((height - 1.25).abs() < 0.025);
    let mut digest = Hasher::new();
    for jump in [true, false] {
        live.edit(|w| edit::<FIELD>(w, jump));
        let mut fork = live
            .fork(ForkBudget {
                ticks: 64,
                bytes: 256,
            })
            .unwrap();
        let mut loaded = Sim::load::<Course<true, FIELD>>(&live.save()).unwrap();
        for i in 0..=60 {
            if i != 0 {
                live.step(1);
                fork.step(1);
                loaded.step(1);
            }
            if jump {
                assert!(
                    (live.world().require::<Transform>(resting).0.translation.y - height).abs()
                        < 0.025
                );
            }
            let h = live.hash();
            assert_eq!(h, fork.hash(), "fork tick {i}");
            assert_eq!(h, loaded.hash(), "load tick {i}");
            digest.bytes(&h.to_le_bytes());
        }
    }
    digest.finish()
}
