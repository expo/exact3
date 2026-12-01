use super::*;

fn box_extent(p: Pose, normal: Vec3) -> f32 {
    [Vec3::X, Vec3::Y, Vec3::Z]
        .iter()
        .map(|&axis| p.rotation.rotate(axis).dot(normal).abs())
        .sum::<f32>()
        * 0.5
}

// A unit-wide column keeps every centre over the half-width of its base.
// Read in the support's frame, including after a prescribed translation.
#[derive(Clone, Copy, Debug)]
struct Section {
    offset: f32,
    rise: f32,
}

impl Section {
    fn read(poses: &[Pose], support: Pose) -> Self {
        let local = |p: &Pose| {
            support
                .rotation
                .inverse()
                .rotate(p.translation - support.translation)
        };
        let mut section = Self {
            offset: 0.,
            rise: f32::INFINITY,
        };
        let mut below = None;
        for centre in poses.iter().map(local) {
            assert!(centre.x.is_finite() && centre.y.is_finite() && centre.z.is_finite());
            section.offset = section
                .offset
                .max((centre.x * centre.x + centre.z * centre.z).sqrt());
            if let Some(y) = below {
                section.rise = section.rise.min(centre.y - y);
            }
            below = Some(centre.y);
        }
        section
    }

    fn held(self) -> bool {
        self.offset <= 0.5 && self.rise > 0.
    }
}

#[derive(Debug)]
struct Column {
    end: Section,
    worst: Section,
    end_tick: u32,
    offset_tick: u32,
    rise_tick: u32,
}

impl Column {
    fn new() -> Self {
        let start = Section {
            offset: 0.,
            rise: f32::INFINITY,
        };
        Self {
            end: start,
            worst: start,
            end_tick: 0,
            offset_tick: 0,
            rise_tick: 0,
        }
    }

    fn read(&mut self, tick: u32, poses: &[Pose], support: Pose) {
        self.end_tick = tick;
        self.end = Section::read(poses, support);
        if self.end.offset > self.worst.offset {
            self.worst.offset = self.end.offset;
            self.offset_tick = tick;
        }
        if self.end.rise < self.worst.rise {
            self.worst.rise = self.end.rise;
            self.rise_tick = tick;
        }
    }

    fn held(&self) -> bool {
        self.worst.held() && self.end.held()
    }
}

#[test]
fn a_recovered_column_keeps_its_worst_offset_and_height_order() {
    let pose = |x, y, z| Pose {
        translation: Vec3::new(x, y, z),
        ..Pose::IDENTITY
    };
    let ground = pose(3., -0.5, 0.);
    let upright = [pose(3., 0.5, 0.), pose(3., 1.5, 0.)];
    for failed in [
        [upright[0], pose(3.4, 1.5, 0.4)],
        [upright[0], pose(3., 0.5, 0.)],
    ] {
        let mut column = Column::new();
        column.read(1, &upright, ground);
        assert!(column.held());
        column.read(2, &failed, ground);
        assert!(!column.end.held());
        column.read(3, &upright, ground);
        assert!(column.end.held());
        assert!(!column.held());
    }
}

#[test]
#[ignore = "prints the default-cap load series"]
fn default_column_readings() {
    for (count, mass, acceleration) in [
        (10, 10., 3.5),
        (10, 100., 9.),
        (10, 1000., 9.),
        (20, 1., 10.),
    ] {
        for swept in [false, true] {
            let mut sim = scene();
            let (floor, bodies) = sim.edit(|w| {
                w.resource_mut::<Limits>().max_impacts = 8192;
                let (floor, bodies) = stack(w, 1, count, false);
                column_load(w, bodies[count - 1], mass, acceleration);
                for &e in &bodies {
                    select_sweep(w, e, swept);
                }
                (floor, bodies)
            });
            let poses = |sim: &Sim| {
                bodies
                    .iter()
                    .map(|&e| sim.world().require::<Transform>(e).0)
                    .collect::<Vec<_>>()
            };
            let mut column = Column::new();
            let support = sim.world().require::<Transform>(floor).0;
            let mut sleep = None;
            for tick in 1..=1200 {
                sim.step(1);
                column.read(tick, &poses(&sim), support);
                if bodies
                    .iter()
                    .all(|&e| sim.world().require::<Velocity>(e).flags == FLAG_ASLEEP)
                {
                    sleep = Some(tick);
                    break;
                }
            }
            let rest = poses(&sim);
            let mut surface = 0.;
            let mut depth = 0f32;
            for &p in &rest {
                let half = box_extent(p, Vec3::Y);
                depth = depth.max(surface - (p.translation.y - half));
                surface = p.translation.y + half;
            }
            let fixture = Stack {
                bodies: bodies.iter().map(|&e| (e, block(0.5, 0.5))).collect(),
                ground: vec![(floor, sim.world().require::<Collider>(floor).shape)],
                moving: false,
                column: true,
                depth_bar: if mass <= 10. { 0.01 } else { 0.08 },
            };
            let contact_depth = fixture.depth(&sim);
            let at_settle = column.end;
            let settled = sleep.unwrap_or(1200);
            for tick in settled + 1..=settled + 600 {
                sim.step(1);
                column.read(tick, &poses(&sim), support);
            }
            println!(
                "{DIMENSION}D bodies={count} load={mass} swept={swept} column={depth:.7} contact={contact_depth:.7} sleep={sleep:?} at_settle={at_settle:?} column_held={} {column:?} fixed={}",
                column.held(), poses(&sim) == rest
            );
            let loses_column = mass == 1000. && (!swept || DIMENSION == 3);
            assert_eq!(column.held(), !loses_column, "{column:?}");
        }
    }
}

#[allow(dead_code)]
#[path = "../drawn/solid.rs"]
mod solid;
use solid::{Form, Frame, Piece};

struct Draw(u32);
impl Draw {
    fn next(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        ((u64::from(self.0) * u64::from(n)) >> 32) as u32
    }
}

struct Stack {
    bodies: Vec<(Entity, Shape)>,
    ground: Vec<(Entity, Shape)>,
    moving: bool,
    column: bool,
    depth_bar: f64,
}

impl Stack {
    fn draw(w: &mut World, cell: u32) -> Self {
        // Replay each 1000:1 pile with the same geometry and nine units of gravity.
        let full_load = cell >= 27;
        let seed = if full_load {
            [6, 7, 14, 15, 22, 23][(cell - 27) as usize]
        } else {
            cell
        };
        let mut draw = Draw(seed + 1747);
        let canonical = seed >= 24;
        let support = seed / 8;
        let moving = support == 1;
        let slope = if support == 2 { 0.04 } else { 0. };
        let rotation = Quat::from_axis_angle(Vec3::Z, slope);
        let count = if canonical {
            10
        } else {
            2 + (seed * 23 % 29) as usize
        };
        let count = if seed == 23 { 30 } else { count };
        let width = if canonical || seed.is_multiple_of(3) {
            1
        } else {
            2 + draw.next(4) as usize
        };
        let ratio = if seed >= 25 {
            1000.
        } else if canonical {
            100.
        } else {
            [1., 10., 100., 1000.][(seed as usize / 2) % 4]
        };
        // At 30 Hz equilibrium compression is proportional to supported weight.
        // Each 1000:1 pile has a matched-weight and a full-gravity reading.
        let g = if canonical || full_load {
            9.
        } else if ratio >= 100. {
            900. / ratio
        } else {
            3.5
        };
        let heavy = if (canonical && seed != 26) || (!canonical && seed.is_multiple_of(2)) {
            count - 1
        } else {
            0
        };
        let place = |w: &mut World, x, y, kind, shape| {
            let pos = rotation.rotate(Vec3::new(x, y, 0.));
            let e = body(w, pos.x, pos.y, kind, shape);
            w.insert(
                e,
                Transform(Pose {
                    translation: pos,
                    rotation,
                    ..Pose::IDENTITY
                }),
            );
            e
        };
        let floor = Shape::Box {
            half: Vec3::new(60., 0.5, 60.),
        };
        let mut ground = vec![(
            place(
                w,
                0.,
                -0.5,
                if moving {
                    MotionKind::KINEMATIC
                } else {
                    MotionKind::STATIC
                },
                floor,
            ),
            floor,
        )];
        // The lower end of the incline catches rolling bodies.
        if slope != 0. {
            let wall = Shape::Box {
                half: Vec3::new(0.5, 4., 60.),
            };
            ground.push((place(w, -5., 4., MotionKind::STATIC, wall), wall));
        }
        let bodies = (0..count)
            .map(|i| {
                let layer = i / width;
                let x =
                    (i % width) as f32 * 1.04 + if width > 1 && layer % 2 == 1 { 0.4 } else { 0. };
                let shape = if canonical {
                    block(0.5, 0.5)
                } else {
                    match draw.next(3) {
                        0 => block(0.5, 0.5),
                        1 => circle(0.5),
                        _ => Shape::Capsule {
                            radius: 0.3,
                            half_height: 0.2,
                        },
                    }
                };
                let e = place(w, x, layer as f32 + 0.5, MotionKind::DYNAMIC, shape);
                if !canonical {
                    w.insert(
                        e,
                        Material {
                            friction: 0.3 + draw.next(70) as f32 / 100.,
                            restitution: draw.next(31) as f32 / 100.,
                        },
                    );
                    let mut rigid = *w.require::<Rigid>(e);
                    rigid.linear_damping = 2.;
                    rigid.angular_damping = 2.;
                    set(w, e, rigid);
                    select_sweep(w, e, seed % 5 == 1);
                }
                (e, shape)
            })
            .collect::<Vec<_>>();
        column_load(w, bodies[heavy].0, ratio, g);
        Self {
            bodies,
            ground,
            moving,
            column: width == 1,
            depth_bar: if ratio <= 10. { 0.01 } else { 0.08 },
        }
    }

    fn advance(&self, sim: &mut Sim, tick: u32) {
        if self.moving && tick <= 20 {
            let e = self.ground[0].0;
            sim.edit(|w| {
                let mut pose = w.require::<Transform>(e).0;
                pose.translation.x = tick as f32 / 1024.;
                w.insert(e, KinematicTarget { active: 1, pose });
            });
        }
        sim.step(1);
    }

    fn poses(&self, sim: &Sim) -> Vec<Pose> {
        self.bodies
            .iter()
            .map(|&(e, _)| sim.world().require::<Transform>(e).0)
            .collect()
    }

    fn depth(&self, sim: &Sim) -> f64 {
        let pieces = self
            .bodies
            .iter()
            .chain(&self.ground)
            .map(|&(e, shape)| {
                let p = sim.world().require::<Transform>(e).0;
                let (t, q) = (p.translation, p.rotation);
                Piece {
                    at: Frame::of([t.x, t.y, t.z], [q.x, q.y, q.z, q.w]),
                    form: match shape {
                        Shape::Box { half } => {
                            Form::Box([half.x.into(), half.y.into(), half.z.into()])
                        }
                        Shape::Sphere { radius } => Form::Round(radius.into(), 0.),
                        Shape::Capsule {
                            radius,
                            half_height,
                        } => Form::Round(radius.into(), half_height.into()),
                        _ => unreachable!("undrawn shape"),
                    },
                }
            })
            .collect::<Vec<_>>();
        let mut worst = 0f64;
        for (i, p) in pieces.iter().take(self.bodies.len()).enumerate() {
            for other in &pieces[i + 1..] {
                worst = worst.max(-solid::gap(p, other, [0.; 3], DIMENSION == 2).0);
            }
        }
        worst
    }
}

// A compressed centre can take several ticks to cross its incident side.
fn crossed(side: &mut Vec3, before: Vec3, after: Vec3, inside: impl Fn(Vec3, f32) -> bool) -> bool {
    if !inside(before, 0.) {
        *side = before;
    }
    let from = before.dot(*side);
    let to = after.dot(*side);
    if from <= 0. || to > 0. {
        return false;
    }
    let t = from / (from - to);
    inside(before + (after - before) * t, t)
}

fn contains(shape: Shape, turns: [Quat; 2], point: Vec3, at: f32) -> bool {
    use exact_game_math::Lerp;
    let local = || {
        let q = if at == 0. {
            turns[0]
        } else {
            turns[0].lerp(turns[1], at)
        };
        q.inverse().rotate(point)
    };
    let length2 = point.length_squared();
    match shape {
        Shape::Box { half } => {
            if length2 >= half.length_squared() {
                return false;
            }
            let p = local();
            p.x.abs() < half.x && p.y.abs() < half.y && p.z.abs() < half.z
        }
        Shape::Capsule {
            radius,
            half_height,
        } => {
            if length2 >= (radius + half_height).powi(2) {
                return false;
            }
            let mut p = local();
            p.y -= p.y.clamp(-half_height, half_height);
            p.length_squared() < radius * radius
        }
        Shape::Sphere { radius } => length2 < radius * radius,
        _ => unreachable!("undrawn shape"),
    }
}

#[derive(Debug, Default)]
struct Laws {
    depth: bool,
    sleep: Option<pile_sleep::Miss>,
    fell: bool,
    through: bool,
    energy: bool,
    lanes: bool,
    continuation: bool,
}

// A stationary pile can keep a zero-energy pose without setting its sleep flags.
fn gained_energy(quiet: &mut u32, required: u32, fixed: bool, energized: bool) -> bool {
    let gained = *quiet >= required && energized;
    *quiet = if fixed && !energized { *quiet + 1 } else { 0 };
    gained
}

fn crossed_support(from: Vec3, to: Vec3, half: Vec3, wall: bool) -> bool {
    let (a, b) = if wall { (from.x, to.x) } else { (from.y, to.y) };
    if a == 0. || (a > 0. && b > 0.) || (a < 0. && b < 0.) {
        return false;
    }
    let p = from + (to - from) * (a / (a - b));
    p.z.abs() < half.z
        && if wall {
            p.y.abs() < half.y
        } else {
            p.x.abs() < half.x
        }
}

#[path = "pile_sleep.rs"]
mod pile_sleep;

fn judge(seed: u32) -> Laws {
    let mut live = scene();
    let stack = live.edit(|w| Stack::draw(w, seed));
    let mut scalar = Sim::load::<Scene>(&live.save()).unwrap();
    scalar.edit(|w| w.capability_mut::<Tier>().state.2.scalar = true);
    let mut continuations = None;
    let mut before = stack.poses(&live);
    let mut column = stack.column.then(Column::new);
    let mut sleep = pile_sleep::Sleep::new(&before);
    let mut final_tick = 0;
    let ground_poses = |sim: &Sim| {
        stack
            .ground
            .iter()
            .map(|&(e, _)| sim.world().require::<Transform>(e).0)
            .collect::<Vec<_>>()
    };
    let mut previous_ground = ground_poses(&live);
    let quiet_ticks = live.world().resource::<PhysicsConfig>().quiet_ticks;
    let mut quiet = 0;
    let mut sides = vec![vec![Vec3::ZERO; before.len()]; before.len()];
    let mut first_asleep = None;
    let mut failures = Laws::default();
    let (mut floor_crossing, mut body_crossing) = (None, None);
    for tick in 1..=1800 {
        final_tick = tick;
        if tick == 12 {
            live.hold_confirmation();
            let fork = live
                .fork(exact_game_core::ForkBudget {
                    bytes: u64::MAX,
                    ticks: 1800,
                })
                .unwrap();
            continuations = Some([fork, Sim::load::<Scene>(&live.save()).unwrap()]);
        }
        stack.advance(&mut live, tick);
        stack.advance(&mut scalar, tick);
        let hash = live.hash();
        failures.lanes |= hash != scalar.hash();
        if let Some(twins) = &mut continuations {
            let boundary = (tick <= 43 || tick.is_multiple_of(60)).then(|| live.save());
            for sim in twins {
                stack.advance(sim, tick);
                failures.continuation |= sim.hash() != hash;
                if let Some(saved) = &boundary {
                    failures.continuation |= sim.save() != *saved;
                }
            }
        }
        let poses = stack.poses(&live);
        sleep.read(&stack, &live, tick, &poses);
        let current_ground = ground_poses(&live);
        if let Some(column) = &mut column {
            column.read(tick, &poses, current_ground[0]);
        }
        let asleep = stack
            .bodies
            .iter()
            .all(|&(e, _)| live.world().require::<Velocity>(e).flags == FLAG_ASLEEP);
        if tick > 20 {
            let energized = stack
                .bodies
                .iter()
                .any(|&(e, _)| kinetic(live.world(), e) != 0.);
            failures.energy |= gained_energy(&mut quiet, quiet_ticks, poses == before, energized)
                || ((asleep || first_asleep.is_some()) && energized);
        }
        if first_asleep.is_none() || poses != before {
            for (i, &(_, shape)) in stack.bodies.iter().enumerate() {
                for (j, &(_, ground)) in stack.ground.iter().enumerate() {
                    let Shape::Box { half } = ground else {
                        unreachable!("drawn support")
                    };
                    let local = |body: Pose, support: Pose| {
                        support
                            .rotation
                            .inverse()
                            .rotate(body.translation - support.translation)
                    };
                    if crossed_support(
                        local(before[i], previous_ground[j]),
                        local(poses[i], current_ground[j]),
                        half,
                        j != 0,
                    ) {
                        floor_crossing.get_or_insert((tick, i));
                    }
                }
                for (j, &(_, other)) in stack.bodies.iter().enumerate().skip(i + 1) {
                    if crossed(
                        &mut sides[i][j],
                        before[i].translation - before[j].translation,
                        poses[i].translation - poses[j].translation,
                        |point, t| {
                            contains(other, [before[j].rotation, poses[j].rotation], point, t)
                                || contains(
                                    shape,
                                    [before[i].rotation, poses[i].rotation],
                                    -point,
                                    t,
                                )
                        },
                    ) {
                        body_crossing.get_or_insert((tick, i, j));
                    }
                }
            }
            if first_asleep.is_none() && asleep && tick >= 20 {
                failures.lanes |= live.save() != scalar.save();
                first_asleep = Some(tick);
            }
        }
        if first_asleep.is_some_and(|start| tick - start == 600) {
            break;
        }
        before = poses;
        previous_ground = current_ground;
    }
    let saved = live.save();
    failures.lanes |= scalar.save() != saved;
    for other in continuations.expect("the mid-run fork and load") {
        failures.continuation |= other.save() != saved;
    }
    failures.through = floor_crossing.is_some() || body_crossing.is_some();
    let depth = stack.depth(&live);
    failures.depth = depth > stack.depth_bar;
    let fastest = stack
        .bodies
        .iter()
        .enumerate()
        .map(|(i, &(e, _))| (i, speeds(&live.world().require::<Velocity>(e)).0))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    let (fast_body, max_speed) = fastest;
    let position = stack.poses(&live)[fast_body].translation;
    failures.sleep = sleep.finish(&stack, &mut live, final_tick, &mut column, seed);
    failures.fell = column.as_ref().is_some_and(|c| !c.held());
    println!(
        "{DIMENSION}D seed={seed} depth={depth:.6} first_sleep={:?} last_topple={} column={column:?} speed={max_speed:.6} body={fast_body} at={position:?} floor_crossing={floor_crossing:?} body_crossing={body_crossing:?} {failures:?}",
        sleep.first_sleep(),
        sleep.last_topple
    );
    failures
}

fn awaited_seeds(row: &str) -> Vec<u32> {
    let table = include_str!("../../../awaited.toml")
        .split_once("[resting_stacks]\n")
        .unwrap()
        .1;
    let value = table
        .lines()
        .take_while(|line| !line.starts_with('['))
        .filter_map(|line| line.split_once(" = "))
        .find(|(name, _)| *name == row)
        .expect("recorded seed list")
        .1;
    value
        .strip_prefix('"')
        .unwrap()
        .strip_suffix('"')
        .unwrap()
        .split_whitespace()
        .map(|seed| seed.parse().unwrap())
        .collect()
}

#[test]
#[ignore = "drawn columns and piles with a 600-tick sleep witness"]
fn drawn_resting_stacks() {
    let awake = awaited_seeds("awake_on_stopped_support");
    let fallen = awaited_seeds(if DIMENSION == 2 {
        "fallen_planar"
    } else {
        "fallen_spatial"
    });
    let mut unexpected = Vec::new();
    let seeds = match std::env::var("PHYSICS_STACK_SEED") {
        Ok(value) => {
            let seed = value.parse::<u32>().expect("a stack seed from 0 to 32");
            assert!(seed <= 32);
            seed..=seed
        }
        Err(_) => 0..=32,
    };
    // Each simulation and its three continuation controls stay on one thread.
    // Independent scenes can share the hourly row's wall-clock allowance.
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4)
        .min(seeds.clone().count());
    let read = |worker| {
        seeds
            .clone()
            .skip(worker)
            .step_by(workers)
            .map(|seed| (seed, judge(seed)))
            .collect::<Vec<_>>()
    };
    let readings = std::thread::scope(|scope| {
        let handles: Vec<_> = (1..workers)
            .map(|worker| scope.spawn(move || read(worker)))
            .collect();
        let mut readings = read(0);
        for handle in handles {
            readings.extend(handle.join().unwrap());
        }
        readings
    });
    for (seed, f) in readings {
        let sleep_miss = awake.contains(&seed).then_some(pile_sleep::Miss::Solver);
        if sleep_miss.is_some() && f.sleep == sleep_miss {
            pile_sleep::check_discrete_control(seed);
        }
        if f.sleep != sleep_miss
            || f.fell != fallen.contains(&seed)
            || f.depth
            || f.through
            || f.energy
            || f.lanes
            || f.continuation
        {
            unexpected.push((seed, f));
        }
    }
    assert!(
        unexpected.is_empty(),
        "{DIMENSION}D unexpected law readings: {unexpected:?}"
    );
}

#[test]
fn crossing_judges_the_relative_chord() {
    let mut side = Vec3::ZERO;
    let disc = |p, t| contains(circle(0.5), [Quat::IDENTITY; 2], p, t);
    assert!(!crossed(&mut side, Vec3::Y, Vec3::Y * 0.3, disc));
    assert!(crossed(&mut side, Vec3::Y * 0.3, -Vec3::Y * 0.2, disc));
    assert!(crossed(&mut side, Vec3::Y, -Vec3::Y, disc));
    assert!(!crossed(
        &mut side,
        Vec3::X + Vec3::Y,
        Vec3::X - Vec3::Y,
        disc
    ));
    // The incident plane cuts this chord inside the box and outside its inscribed ball.
    let near_edge = Vec3::Y * 0.49;
    assert!(crossed(
        &mut side,
        Vec3::X + near_edge,
        -Vec3::X + near_edge,
        |p, t| contains(block(0.5, 0.5), [Quat::IDENTITY; 2], p, t)
    ));
}

#[test]
fn rest_energy_and_finite_support_do_not_require_sleep_flags() {
    let mut quiet = 0;
    for _ in 0..3 {
        assert!(!gained_energy(&mut quiet, 3, true, false));
    }
    assert!(gained_energy(&mut quiet, 3, false, true));
    let half = Vec3::splat(1.);
    assert!(crossed_support(Vec3::Y, -Vec3::Y, half, false));
    assert!(crossed_support(Vec3::X, -Vec3::X, half, true));
    let beyond = Vec3::Z * 2.;
    assert!(!crossed_support(
        beyond + Vec3::Y,
        beyond - Vec3::Y,
        half,
        false
    ));
}

#[path = "rest_transitions.rs"]
mod transitions;
