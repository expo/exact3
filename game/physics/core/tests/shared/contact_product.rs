// A case number names a point of the product. The coprime stride permutes
// the entire grid, so increasing the prefix never replaces an earlier draw.
const PRODUCT: usize = 3 * 6 * 5 * 3 * 3 * 2 * 3 * 2 * 2;

#[derive(Clone, Copy, Debug)]
struct Draw {
    kind: u8,
    solid: usize,
    motion: usize,
    contacts: usize,
    partner: usize,
    far: bool,
    rate: usize,
    exhausted: bool,
    substeps: u32,
}
impl Draw {
    fn new(seed: usize) -> Self {
        let mut k = (seed * 7919 + 1777) % PRODUCT;
        let mut draw = |n| {
            let v = k % n;
            k /= n;
            v
        };
        Self {
            kind: draw(3) as u8,
            solid: draw(6),
            motion: draw(5),
            contacts: draw(3) + 1,
            partner: draw(3),
            far: draw(2) != 0,
            rate: draw(3),
            exhausted: draw(2) != 0,
            substeps: [1, 4][draw(2)],
        }
    }
}

#[derive(Clone, Copy)]
struct Actor {
    obj: Object,
    kind: u8,
    travel: Vec3,
}
fn actor(shape: Shape, p: Vec3, kind: u8, travel: Vec3) -> Actor {
    Actor {
        obj: object(shape, p),
        kind,
        travel,
    }
}

fn contact_product_case(seed: usize, draw: Draw, edge: Option<f32>, touching: bool) {
    run_product(seed, draw, edge, touching, false);
}

// Fixed roots and terrain cannot receive a moving target, spin or ride.
// Exercise that motion on an incident solid, preserving the authored root.
fn needs_incident(d: Draw) -> bool {
    d.kind == 0 && d.motion != 0
        || d.kind == 2 && d.motion == 3
        || d.motion == 4 && (d.kind != 2 || d.solid == 5)
        || d.partner == 2 && d.solid == 5 && d.contacts == 1
}

fn run_product(seed: usize, draw: Draw, edge: Option<f32>, touching: bool, incident: bool) {
    let Draw {
        kind,
        solid,
        motion: drive,
        contacts,
        partner,
        far,
        rate,
        exhausted,
        substeps,
    } = draw;
    let origin = edge.unwrap_or(if far { 524288. } else { 1. });
    let x = Vec3::X * origin;
    let speed = [0.05, 18., 8_388_608.][rate];
    // Keep the fastest flights local: the speed, duration and advance cap are
    // separate inputs. This also puts the tilted high-speed planes within reach.
    let dt = if rate == 2 { 1. / speed } else { H };
    let distance = speed * dt;
    let vertical = drive == 4;
    let normal = if vertical { Vec3::X } else { Vec3::Y };
    let tangent = if vertical { Vec3::Y } else { Vec3::X };
    let plate = solid == 4;
    let ground = solid == 5;
    let extent = if plate { 0.001 } else { 0.25 };
    let mut actors = Vec::new();
    // Finite terrain is fixed. For an incident moving or carried partner,
    // put that root on the next face and let the swept probe meet both.
    let moving_wall = partner != 0 && !ground || drive == 4 && !ground;
    let wall_kind = if moving_wall {
        if partner == 2 {
            2
        } else {
            1
        }
    } else {
        0
    };
    let wall_at = if ground { x } else { x - normal * extent };
    let wall_shape = match solid {
        0 => circle(extent),
        2 => Shape::Capsule {
            radius: extent,
            half_height: 0.5,
        },
        _ => cuboid(2., extent, 1.),
    };
    let mut wall = actor(wall_shape, wall_at, wall_kind, normal * (0.05 * dt));
    if vertical != (solid == 2) {
        wall.obj.pose.rotation = angle(std::f32::consts::FRAC_PI_2);
    }
    actors.push(wall);
    let same_shape = seed % 2 == 1 && drive != 4;
    let probe_shape = match solid {
        0 => circle(0.25),
        2 if same_shape => Shape::Capsule {
            radius: 0.125,
            half_height: 0.125,
        },
        4 if same_shape => cuboid(0.25, 0.00000095367431640625, 0.25),
        _ if drive == 4 => circle(0.25),
        _ => cuboid(0.25, 0.25, 0.25),
    };
    let radius = if solid == 4 && same_shape {
        0.00000095367431640625
    } else {
        0.25
    };
    let depth = if plate && !same_shape { 0.0015 } else { 0. };
    let probe_at = x + normal * (radius - depth)
        - if ground && !PLANAR && !vertical {
            Vec3::X
        } else {
            Vec3::ZERO
        };
    let travel = match drive {
        0 => Vec3::ZERO,
        1 | 3 => tangent * distance,
        2 => -normal * (0.006 + 0.25 * distance),
        _ => tangent * distance - normal * (3. * dt),
    };
    actors.push(actor(probe_shape, probe_at, kind, travel));
    if drive == 2 {
        actors[1].obj.spin = Vec3::Z * speed;
    }
    if kind == 0 && !ground && wall_kind == 0 && drive != 0 {
        actors[0].kind = 1;
        actors[0].travel = -travel;
    }
    // A sloping face reaches a probe already held by its first support.
    // The third face supplies an opposing constraint. Round partners have
    // disjoint interiors even when all three contacts are simultaneous.
    for k in 1..contacts {
        let n = if touching && k == 1 {
            tangent
        } else if k == 1 {
            (tangent + normal).normalize_or_zero()
        } else {
            -tangent
        };
        let gap = if touching {
            0.
        } else if exhausted {
            0.002
        } else {
            0.006
        };
        // Orthogonal faces touch the actual support at the first clock, even
        // for a motionless root. Their offsets are dyadic at both world scales.
        let arm = if touching {
            match probe_shape {
                Shape::Sphere { radius } => radius,
                Shape::Capsule {
                    radius,
                    half_height,
                } => radius + n.y.abs() * half_height,
                Shape::Box { half } => n.x.abs() * half.x + n.y.abs() * half.y,
                _ => unreachable!("generated primitive"),
            }
        } else if matches!(probe_shape, Shape::Sphere { .. }) {
            0.25
        } else {
            0.25 * (n.x.abs() + n.y.abs())
        };
        let other_kind = if partner == 0 {
            0
        } else if partner == 2 {
            2
        } else {
            1
        };
        actors.push(actor(
            circle(0.125),
            probe_at + n * (arm + 0.125 + gap),
            other_kind,
            -tangent * (distance * 0.5),
        ));
    }
    // The backing prescription first catches its dynamic partner. A moving
    // primary at a later contact then has a plane to a carried body.
    if partner == 2 {
        let j = if ground && contacts > 1 { 2 } else { 0 };
        if actors[j].kind == 2 {
            let p = actors[j].obj.pose.translation;
            let reach = if j == 0 { extent } else { 0.125 };
            actors.push(actor(
                circle(0.125),
                p - normal * (reach + 0.125),
                1,
                normal * (0.0625 * dt),
            ));
        }
    }
    if incident {
        // Approach the exposed side of the probe. The carrier and its load
        // meet on the perpendicular axis, so their contact can coexist.
        let p = probe_at - tangent * 0.375;
        let load = drive == 4 || ground && partner == 2 && contacts == 1;
        if load {
            actors.push(actor(
                circle(0.125),
                p,
                2,
                tangent * distance - normal * (3. * dt),
            ));
            actors.push(actor(
                cuboid(0.125, 0.125, 0.125),
                p - normal * 0.25,
                1,
                normal * (0.05 * dt),
            ));
        } else {
            let mut mover = actor(cuboid(0.125, 0.125, 0.125), p, 1, normal * distance);
            if drive == 2 {
                mover.obj.spin = Vec3::Z * speed;
            }
            actors.push(mover);
        }
    }
    let mut sim = scene();
    let ids = sim.edit(|w| {
        no_gravity(w);
        if exhausted {
            w.resource_mut::<Limits>().max_ccd_advances = 0;
        }
        let mut c = w.resource_mut::<PhysicsConfig>();
        c.substeps = substeps;
        c.dt = dt;
        c.contact_hertz = 12.;
        drop(c);
        let ids: Vec<_> = actors
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let p = a.obj.pose;
                let e = body(w, p.translation.x, p.translation.y, a.kind, a.obj.shape);
                w.insert(e, Transform(p));
                w.insert(
                    e,
                    Material {
                        friction: 0.,
                        restitution: 0.,
                    },
                );
                select_sweep(w, e, true);
                if i == 0 && ground {
                    if PLANAR {
                        chain(w, e, 4.)
                    } else {
                        terrain(w, e, 4., 4., false)
                    }
                }
                if a.kind == 1 {
                    let mut pose = p;
                    pose.translation += a.travel;
                    if a.obj.spin != Vec3::ZERO {
                        pose.rotation = angle(a.obj.spin.z * dt);
                    }
                    w.insert(e, KinematicTarget { active: 1, pose });
                } else if a.kind == 2 {
                    motion(w, e, a.travel / dt, a.obj.spin);
                }
                e
            })
            .collect();
        let mut roots = ids.clone();
        let mut objects: Vec<_> = actors.iter().map(|a| a.obj).collect();
        if solid == 3 {
            let local = Pose {
                translation: tangent * 1.8,
                ..Pose::IDENTITY
            };
            let tip = w.spawn((Transform(local), Collider::new(circle(0.125))));
            w.set_parent(tip, Some(ids[0])).unwrap();
            let mut child = object(circle(0.125), wall.obj.pose.translation);
            child.child = Some(local);
            roots.push(ids[0]);
            objects.push(child);
        }
        if solid == 3 && same_shape {
            let local = Pose {
                translation: tangent * 0.15 + normal * 0.2,
                ..Pose::IDENTITY
            };
            let child = w.spawn((Transform(local), Collider::new(circle(0.125))));
            w.set_parent(child, Some(ids[1])).unwrap();
            let mut tip = object(circle(0.125), probe_at);
            tip.child = Some(local);
            roots.push(ids[1]);
            objects.push(tip);
        }
        let mut tri = vec![];
        if ground {
            let at = |p: Vec3| wall.obj.pose.translation + wall.obj.pose.rotation.rotate(p);
            if PLANAR {
                let v = [
                    Vec3::new(-4., 0., -10.),
                    Vec3::new(-4., 0., 10.),
                    Vec3::new(4., 0., 10.),
                    Vec3::new(4., 0., -10.),
                ]
                .map(at);
                tri.extend([[v[0], v[1], v[2]], [v[0], v[2], v[3]]]);
            } else {
                tri.push([Vec3::new(0., 0., -4.), -Vec3::X * 4., Vec3::new(0., 0., 4.)].map(at));
            }
        }
        rec(w, seed, 1, &roots, &objects, Surface::Volumes, tri);
        w.capability_mut::<Tier>().state.2.ccd.audit.law = Some(vec![]);
        ids
    });
    let before = sim.save();
    let mut loaded = Sim::load::<Scene>(&before).unwrap();
    let outcome = sim.edit(step);
    let replay = loaded.edit(step);
    assert_eq!(
        outcome.as_ref().err(),
        replay.as_ref().err(),
        "reload {seed}"
    );
    assert_eq!(sim.save(), loaded.save(), "save {seed}");
    if outcome.is_ok() {
        let pp: Vec<_> = ids
            .iter()
            .map(|e| sim.world().require::<Transform>(*e).0)
            .collect();
        sim.edit(|w| end(w, &pp));
        let r = super::clamp_law::measure(&mut sim);
        if r.1 > 1. || r.2 > 1. {
            println!("product-law {seed} {r:?}");
        }
    } else if let Err(StepError::SweepDomain {
        body,
        bound,
        value_bits,
    }) = outcome
    {
        use exact_game_physics_core::{SweepBound, SWEEP_MAX_RATE};
        assert!(ids.iter().any(|&id| EntityKey::from_entity(id) == body));
        let limit = match bound {
            SweepBound::Rate => SWEEP_MAX_RATE,
            SweepBound::Coordinate => exact_game_physics_core::SWEEP_MAX_COORDINATE,
            _ => panic!("unexpected bound {bound:?}"),
        };
        assert!(f64::from_bits(value_bits) > f64::from(limit));
        assert_eq!(before, sim.save());
    } else {
        assert_eq!(before, sim.save());
        assert!(
            matches!(
                outcome,
                Err(StepError::PrescribedSqueeze { .. } | StepError::IncompatiblePrescribedPaths(_))
            ),
            "seed {seed} {outcome:?}"
        );
    }
    if let Some(dir) = std::env::var_os("SWEEP_RECORD") {
        use std::io::Write;
        let mut f =
            std::fs::File::create(std::path::Path::new(&dir).join(format!("{seed}-1.path")))
                .unwrap();
        let pair = match outcome {
            Err(StepError::IncompatiblePrescribedPaths(p)) => {
                [p.low.index as i64, p.high.index as i64]
            }
            Err(StepError::PrescribedSqueeze { .. }) => [-2, -2],
            _ => [-1, -1],
        };
        writeln!(f, "{} {}", pair[0], pair[1]).unwrap();
        for a in actors {
            let mut p = a.obj.pose;
            if a.kind == 1 {
                p.translation += a.travel;
                if a.obj.spin != Vec3::ZERO {
                    p.rotation = angle(a.obj.spin.z * dt);
                }
            }
            write!(f, "{}", a.kind).unwrap();
            for v in crate::capture::seven(p) {
                write!(f, " {v:e}").unwrap();
            }
            writeln!(f).unwrap();
        }
    }
}

#[test]
#[ignore = "run by the sweep replay"]
fn contact_product() {
    for seed in std::env::var("SWEEP_CASES")
        .unwrap()
        .split(',')
        .map(|v| v.parse::<usize>().unwrap())
    {
        contact_product_case(seed, Draw::new(seed), None, false);
    }
}

#[test]
#[ignore = "run by the sweep replay"]
fn touching_product() {
    for seed in std::env::var("SWEEP_CASES")
        .unwrap()
        .split(',')
        .map(|s| s.parse::<usize>().unwrap())
    {
        contact_product_case(seed, Draw::new(seed), None, true);
    }
}

#[test]
#[ignore = "run by the sweep replay"]
fn incident_product() {
    let draws: Vec<_> = (0..PRODUCT)
        .map(Draw::new)
        .filter(|&d| needs_incident(d))
        .collect();
    for id in std::env::var("SWEEP_CASES").unwrap().split(',') {
        let seed = id.parse::<usize>().unwrap();
        run_product(seed, draws[seed], None, true, true);
    }
}

/// Exercise the same draws at the two inclusive coordinate endpoints and
/// their inward neighbours. Root and target admission use the authored keys.
#[test]
#[ignore = "run by the sweep replay"]
fn coordinate_endpoints() {
    for seed in std::env::var("SWEEP_CASES")
        .unwrap()
        .split(',')
        .map(|x| x.parse::<usize>().unwrap())
    {
        let limit = f32::from_bits(
            exact_game_physics_core::SWEEP_MAX_COORDINATE.to_bits() - (seed % 2) as u32,
        );
        let side = if seed % 4 < 2 { limit } else { -limit };
        contact_product_case(seed, Draw::new(seed), Some(side), false);
    }
}

/// A second constraint arrives after the first contact. The two orientations
/// put the moving prescription on the first or the second face.
#[test]
#[ignore = "run by the sweep replay"]
fn successive_carriers() {
    for seed in std::env::var("SWEEP_CASES")
        .unwrap()
        .split(',')
        .map(|v| v.parse::<usize>().unwrap())
    {
        let wedge = seed % 2 != 0;
        let gap = [0., 0.006][seed / 2 % 2];
        let spin = [0., 8.][seed / 4];
        let mut sim = scene();
        let (ids, want) = sim.edit(|w| {
            super::clamp_law::setup(w);
            let centre = Vec3::new(0.5317, 0.7817, 0.);
            let pos = if wedge { centre } else { Vec3::X * 0.5 };
            let mut wall = object(cuboid(0.5, 0.5, 0.5), pos);
            if wedge {
                wall.pose.rotation = angle(std::f32::consts::FRAC_PI_4);
            }
            let platform = object(cuboid(2., 0.25, 2.), -Vec3::Y * 0.25);
            let ball = object(circle(0.25), Vec3::Y * (0.25 + gap));
            let mut objects = vec![wall, platform, ball];
            let mut tri = vec![];
            if !wedge && !PLANAR {
                objects[0].shape = cuboid(0.025, 1., 1.);
                objects[0].pose.translation = Vec3::new(0.525, 1., 0.);
            }
            let ids: [Entity; 3] = std::array::from_fn(|i| {
                let o = objects[i];
                let e = body(
                    w,
                    o.pose.translation.x,
                    o.pose.translation.y,
                    if i == 2 {
                        2
                    } else {
                        u8::from((i == 0) == wedge)
                    },
                    o.shape,
                );
                w.insert(e, Transform(o.pose));
                w.insert(
                    e,
                    Material {
                        friction: 0.,
                        restitution: 0.,
                    },
                );
                e
            });
            if !wedge && PLANAR {
                vertical_segment(w, ids[0]);
                let v = [
                    Vec3::new(0.5, 0.05, -2.),
                    Vec3::new(0.5, 0.05, 2.),
                    Vec3::new(0.5, 2., 2.),
                    Vec3::new(0.5, 2., -2.),
                ];
                tri.extend([[v[0], v[1], v[2]], [v[0], v[2], v[3]]]);
            }
            let owner = usize::from(!wedge);
            let mut pose = objects[owner].pose;
            pose.translation += if wedge {
                -Vec3::X * 0.05
            } else {
                Vec3::Y * (0.05 * H)
            };
            w.insert(ids[owner], KinematicTarget { active: 1, pose });
            select_sweep(w, ids[2], true);
            motion(
                w,
                ids[2],
                Vec3::new(if wedge { 0. } else { 60. }, -3., 0.),
                Vec3::Z * spin,
            );
            rec(w, seed, 1, &ids, &objects, Surface::Volumes, tri);
            (ids, if wedge { -Vec3::X * 3. } else { Vec3::Y * 0.05 })
        });
        let mut resumed = Sim::load::<Scene>(&sim.save()).unwrap();
        let r = sim.edit(step);
        assert_eq!(r.as_ref().err(), resumed.edit(step).as_ref().err());
        assert_eq!(sim.save(), resumed.save());
        if r.is_ok() {
            publish(&mut sim, ids);
            let audit = super::clamp_law::measure(&mut sim);
            let got = sim.world().require::<Velocity>(ids[2]).linear;
            let retained_spin = spin_value(&sim.world().require::<Velocity>(ids[2]));
            if (retained_spin - spin).abs() > 1e-4
                || audit.2 > 1.
                || (got[0] - want.x).abs() > 0.001
                || (got[1] - want.y).abs() > 0.001
            {
                println!("product-law {seed} {audit:?} velocity {got:?}");
            }
        } else {
            println!("product-law {seed} refused {r:?}");
        }
    }
}

/// Three authored faces share a tilted corridor. Vary one neighbouring
/// binary32 tangent component on either side of the parallel constraints.
#[test]
#[ignore = "run by the sweep replay"]
fn parallel_corridors() {
    for seed in std::env::var("SWEEP_CASES")
        .unwrap()
        .split(',')
        .map(|s| s.parse::<usize>().unwrap())
    {
        let speed = [18., 1_048_576., 8_388_608.][seed / 5];
        let y = f32::from_bits((f32::to_bits(speed * 0.75) as i32 + (seed % 5) as i32 - 2) as u32);
        let incoming = Vec3::new(-speed, y, 0.);
        let n = Vec3::new(0.6, 0.8, 0.);
        let axis = Vec3::new(-0.8, 0.6, 0.);
        let length = 1.3 * speed * H + 2.;
        let mut sim = scene();
        let ids = sim.edit(|w| {
            super::clamp_law::setup(w);
            let mut objects = [object(cuboid(length, 0.25, 2.), Vec3::ZERO); 4];
            let ids: [Entity; 4] = std::array::from_fn(|i| {
                let mobile = i == 3;
                let shape = if mobile {
                    circle(0.125)
                } else {
                    objects[i].shape
                };
                let position = match i {
                    0 => -n * 0.375,
                    1 => -n * 0.375 + axis * (length * 0.5),
                    2 => n * 0.375,
                    _ => Vec3::ZERO,
                };
                objects[i] = object(shape, position);
                let e = body(w, position.x, position.y, if mobile { 2 } else { 0 }, shape);
                if mobile {
                    select_sweep(w, e, true);
                    motion(w, e, incoming, Vec3::ZERO);
                } else {
                    objects[i].pose.rotation = angle(-0.6435011);
                    w.insert(e, Transform(objects[i].pose));
                }
                w.insert(
                    e,
                    Material {
                        friction: 0.,
                        restitution: 0.,
                    },
                );
                e
            });
            rec(w, seed, 1, &ids, &objects, Surface::Volumes, vec![]);
            ids
        });
        let mut loaded = Sim::load::<Scene>(&sim.save()).unwrap();
        let result = sim.edit(step);
        assert_eq!(result.as_ref().err(), loaded.edit(step).as_ref().err());
        assert_eq!(sim.save(), loaded.save());
        if result.is_ok() {
            publish(&mut sim, ids);
            let v = sim.world().require::<Velocity>(ids[3]).linear;
            let tangent = Vec3::new(v[0], v[1], 0.).dot(axis);
            let law = super::clamp_law::measure(&mut sim);
            if (tangent - incoming.dot(axis)).abs() > speed * 3e-5 || law.1 > 1. || law.2 > 1. {
                println!("product-law {seed} tangent {tangent} law {law:?}");
            }
        } else {
            println!("product-law {seed} refused {result:?}");
        }
    }
}
