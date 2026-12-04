//! Live and reloaded obstacle-source integration tests: a tile layer and a moving
//! wall through `exact_game_collide::Source` via `exact_game_physics_sources`
//! (LLP 1188 D9). This test fixture sits in `exact-game-physics-hulls`, which no
//! ordinary physics shipment links, so its dev-dependencies add zero shipped bytes.
use exact_game_collide::{self as collision, Changes, Part, Placed, Shape, Source, Touch};
use exact_game_core::math::{Pose, Vec2, Vec3};
use exact_game_core::{Entity, Game, Identity, Input, Registration, Sim, Transform, World};
use exact_game_physics_2d as rigid;
use exact_game_tiles::{Cell, Layer, Obstacles, Rect, SOLID};
use std::any::Any;
use std::rc::Rc;

struct Playground;
impl Game for Playground {
    type Args = ();
    fn registration() -> Registration {
        rigid::register(
            Registration::new()
                .list(exact_game_tiles::list())
                .paged::<Layer>(),
        )
    }

    fn setup(w: &mut World, _: &()) {
        rigid::initialize(
            w,
            Some(rigid::Limits {
                max_bodies: 8,
                max_colliders: 8,
                max_active_pairs: 32,
                max_manifolds: 32,
                max_touching_pairs: 32,
                max_constraint_rows: 128,
                max_scratch_bytes: 1 << 20,
                max_entity_slots: 16,
                max_map_row_slots: 32,
                ..rigid::Limits::default()
            }),
        );
        let mut layer = Layer::default();
        let solid = Cell {
            tile: 1,
            flags: SOLID,
        };
        layer.fill(
            Rect {
                min: [-8, -1],
                max: [8, 0],
            },
            solid,
        );
        layer.fill(
            Rect {
                min: [3, 0],
                max: [4, 5],
            },
            solid,
        );
        w.insert_resource(layer);
    }

    fn tick(_: &mut World, _: &Input, _: &()) {}
}

fn shape() -> Shape {
    Shape::Box {
        half: Vec3::new(0.35, 0.65, 0.35),
    }
}

fn at(translation: Vec3) -> Pose {
    Pose {
        translation,
        ..Pose::IDENTITY
    }
}

fn placed(shape: Shape, position: Vec3) -> Placed {
    Placed::new(&shape, Vec3::ZERO, &at(position)).unwrap()
}

fn player(world: &mut World, start: Vec3, velocity: Vec2) -> Entity {
    let mut def = rigid::BodyDef::new(rigid::Motion::Dynamic, at(start));
    def.linear_velocity = velocity;
    rigid::spawn_body(world, def, &[rigid::BodyShape::new(shape())]).unwrap()
}

fn hit(source: &dyn Source, from: Vec3, motion: Vec3) -> (Part, Touch) {
    let mut out: Vec<(Part, Touch)> = Vec::new();
    source.sweep(&placed(shape(), from), motion, &mut |part, touch| {
        out.push((part, touch))
    });
    out.into_iter()
        .min_by(|a, b| a.1.distance.total_cmp(&b.1.distance).then(a.0.cmp(&b.0)))
        .unwrap()
}

#[test]
fn falling_and_sliding_bodies_at_a_tile_layer() {
    let mut game = Sim::new::<Playground>((), 19, Identity::default()).unwrap();
    let drop = Vec3::new(-2.5, 4., 0.);
    let slide = Vec3::new(2.5, 0.75, 0.);
    let owner = game.edit(|w| {
        let owner = w.spawn(());
        player(w, drop, Vec2::new(0., -2.));
        player(w, slide, Vec2::new(0., 3.));
        owner
    });
    game.edit(|w| {
        let layer = w.resource::<Layer>();
        let tiles = Obstacles {
            layer: &layer,
            entity: owner,
            on: 1,
        };
        let (cell, floor) = hit(&tiles, drop, Vec3::new(0., -8., 0.));
        assert_eq!(cell.as_cell(), [-3, -1]);
        assert!(floor.exact && (floor.distance - 3.35).abs() < 1e-5 && floor.normal.y > 0.99);
        let (cell, wall) = hit(&tiles, slide, Vec3::new(2., 1., 0.));
        assert_eq!(cell.as_cell()[0], 3);
        assert!(wall.exact && wall.normal.x < -0.99);
        println!("tile layer source: floor {:?}, wall {:?}", floor, wall);
    });

    for _ in 0..6 {
        game.edit(rigid::step).unwrap();
    }
    let saved = game.save();
    let mut loaded = Sim::load::<Playground>(&saved).unwrap();
    assert_eq!(loaded.save(), saved);
    let mut readings = Vec::new();
    for world in [&mut game, &mut loaded] {
        readings.push(world.edit(|w| {
            let layer = w.resource::<Layer>();
            let tiles = Obstacles {
                layer: &layer,
                entity: owner,
                on: 1,
            };
            [
                hit(&tiles, drop, Vec3::new(0., -8., 0.)),
                hit(&tiles, slide, Vec3::new(2., 1., 0.)),
            ]
        }));
        assert_eq!(world.save(), saved, "reading a source writes nothing");
    }
    assert_eq!(readings[0], readings[1], "the reopened save reads the same");
}

struct MovingWall {
    owner: Entity,
    position: Vec3,
}

impl MovingWall {
    fn shape(&self) -> Placed {
        placed(
            Shape::Box {
                half: Vec3::new(0.25, 2., 1.),
            },
            self.position,
        )
    }
}

impl Source for MovingWall {
    fn owner(&self) -> Entity {
        self.owner
    }
    fn on(&self) -> u32 {
        1
    }

    fn sweep(&self, shape: &Placed, motion: Vec3, hit: &mut dyn FnMut(Part, Touch)) {
        if let Some(contact) = collision::sweep(shape, motion, &self.shape()) {
            hit(Part::index(0), contact);
        }
    }

    fn overlaps(&self, shape: &Placed) -> bool {
        collision::overlaps(shape, &self.shape())
    }
}

impl Changes for MovingWall {
    fn changes(
        &self,
        seen: &mut Option<Rc<dyn Any>>,
        changed: &mut dyn FnMut(Part, Vec3, Vec3),
    ) -> bool {
        let before = seen
            .as_ref()
            .and_then(|s| s.downcast_ref::<Vec3>())
            .copied();
        if before != Some(self.position) {
            let half = Vec3::new(0.25, 2., 1.);
            for centre in before.into_iter().chain([self.position]) {
                changed(Part::index(0), centre - half, centre + half);
            }
            *seen = Some(Rc::new(self.position));
        }
        before.is_some()
    }
}

#[test]
fn a_moving_obstacle_is_recreated_from_a_midplay_save() {
    let mut game = Sim::new::<Playground>((), 23, Identity::default()).unwrap();
    let owner = game.edit(|w| {
        player(w, Vec3::ZERO, Vec2::new(3., 0.));
        w.spawn(Transform(at(Vec3::new(3., 0., 0.))))
    });
    for _ in 0..6 {
        game.edit(|w| {
            let mut wall = *w.require::<Transform>(owner);
            wall.0.translation.x -= 0.125;
            w.insert(owner, wall);
            rigid::step(w)
        })
        .unwrap();
    }
    let saved = game.save();
    let mut loaded = Sim::load::<Playground>(&saved).unwrap();
    let mut outcomes = Vec::new();
    for world in [&mut game, &mut loaded] {
        outcomes.push(world.edit(|w| {
            let source = MovingWall {
                owner,
                position: w.require::<Transform>(owner).0.translation,
            };
            let (part, touch) = hit(&source, Vec3::ZERO, Vec3::new(4., 0., 0.));
            assert_eq!(part, Part::index(0));
            assert!(touch.exact && (touch.distance - 1.65).abs() < 1e-5 && touch.normal.x < -0.99);
            touch
        }));
        assert_eq!(world.save(), saved);
    }
    assert_eq!(outcomes[0], outcomes[1]);
    println!("moving obstacle source: {:?}", outcomes[0]);
}

#[test]
fn tile_changes_are_chunk_bounds_and_a_reload_has_no_source_receipt() {
    let mut game = Sim::new::<Playground>((), 31, Identity::default()).unwrap();
    let owner = game.edit(|w| w.spawn(()));
    let mut seen = None;
    let mut dirty = Vec::new();
    let mut observe = |game: &mut Sim, seen: &mut Option<Rc<dyn Any>>| {
        dirty.clear();
        let (had_snapshot, occupancy) = game.edit(|w| {
            let layer = w.resource::<Layer>();
            let tiles = Obstacles {
                layer: &layer,
                entity: owner,
                on: 1,
            };
            let known = tiles.changes(seen, &mut |part, lo, hi| dirty.push((part, lo, hi)));
            let occupancy = [1.5, 4.5].map(|x| {
                tiles.overlaps(&placed(
                    Shape::Sphere { radius: 0.1 },
                    Vec3::new(x, -0.5, 0.),
                ))
            });
            (known, occupancy)
        });
        (had_snapshot, occupancy, dirty.clone())
    };
    let (known, occupied, _) = observe(&mut game, &mut seen);
    assert!(!known);
    assert_eq!(occupied, [true, true]);
    game.edit(|w| w.resource_mut::<Layer>().set([1, -1], Cell::EMPTY));
    let (known, occupied, dirty) = observe(&mut game, &mut seen);
    assert!(known);
    assert_eq!(occupied, [false, true]);
    assert_eq!(
        dirty,
        vec![(
            Part::cell([0, -8]),
            Vec3::new(0., -8., -1024.),
            Vec3::new(8., 0., 1024.)
        )]
    );
    println!(
        "one tile removed: chunk {:?}; occupancy {occupied:?}",
        dirty[0]
    );
    let saved = game.save();
    let mut load = Sim::load::<Playground>(&saved).unwrap();
    assert_eq!(observe(&mut game, &mut seen), (true, occupied, vec![]));
    assert_eq!(observe(&mut load, &mut None), (false, occupied, vec![]));
    assert_eq!(load.save(), saved);
}

#[test]
fn a_placed_source_has_no_motion_to_distinguish_an_advance_from_a_teleport() {
    let mut game = Sim::new::<Playground>((), 37, Identity::default()).unwrap();
    let owner = game.edit(|w| w.spawn(()));
    let history = |midpoint: Option<f32>| {
        let mut changes = Vec::new();
        let mut seen = None;
        let source = |position| MovingWall {
            owner,
            position: Vec3::X * position,
        };
        source(-2.).changes(&mut seen, &mut |_, _, _| ());
        // One history sweeps through the ball at the origin. The other
        // only installs its endpoint, without visiting the middle.
        let through_middle = midpoint.is_some_and(|x| {
            source(x).overlaps(&placed(Shape::Sphere { radius: 0.1 }, Vec3::ZERO))
        });
        let end = source(2.);
        end.changes(&mut seen, &mut |part, lo, hi| changes.push((part, lo, hi)));
        (through_middle, changes, hit(&end, Vec3::ZERO, Vec3::X * 4.))
    };
    let continuous = history(Some(0.));
    let discontinuous = history(None);
    assert!(continuous.0 && !discontinuous.0);
    assert_eq!(continuous.1, discontinuous.1);
    assert_eq!(continuous.2, discontinuous.2);
    println!(
        "both endpoint source reads report {:?} and the same sweep",
        continuous.1
    );
}
