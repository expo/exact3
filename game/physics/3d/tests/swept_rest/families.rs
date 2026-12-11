// The four generated families of `swept_rest.rs` and their seeds.

/// A run of the sliding family. `fall` is the travel's direction in the
/// ground's plane: an angle from the rising direction toward +Z.
#[derive(Clone, Copy, Debug)]
pub struct Slide {
    pub kind: Kind,
    pub ground: Ground,
    pub slope: f32,
    pub speed: f32,
    pub fall: f32,
    pub yaw: f32,
    pub spin: f32,
    pub friction: bool,
    pub swept: bool,
}
pub const SLIDES: usize = 384;
/// The sliding family's tolerances: position along the path (what a
/// velocity error of 1e-2 a unit of speed can move a body, a tick of the
/// discretized acceleration, and a share of the acceleration's travel: a
/// soft contact settling into the slop carries a little less than the
/// body's weight, and dry friction a little less than its bound), the depth below the slop a contact may
/// sag, a lift off the surface, and the spin about the normal.
const POSITION: f64 = 1e-3;
const SPEED_SHARE: f64 = 1e-2;
const ACCEL_TRAVEL: f64 = 0.05;
const SAG: f64 = 0.005;
const LIFT: f64 = 0.01;
const SPIN: f64 = 0.05;

pub fn slides(swept: bool) -> Vec<Slide> {
    let mut rng = Lcg(0x51de);
    (0..SLIDES)
        .map(|i| {
            let kind = KINDS[i % 4];
            let (ground, slope) = match (i / 4) % 3 {
                0 => (Ground::Box, 0.),
                1 => (Ground::Box, 0.15),
                _ => (
                    Ground::Hull,
                    if (i / 12).is_multiple_of(2) { 0. } else { 0.1 },
                ),
            };
            let speed = SPEEDS[(i / 12) % SPEEDS.len()];
            let friction = (i / 96) % 2 == 1;
            let spin = if !friction && (i / 192) % 2 == 1 {
                3.
            } else {
                0.
            };
            // Under friction on a ramp a body travels along the fall line,
            // where the deceleration is known; elsewhere in any direction.
            let fall = if friction && slope != 0. {
                if rng.next().is_multiple_of(2) {
                    0.
                } else {
                    std::f32::consts::PI
                }
            } else {
                rng.unit() * std::f32::consts::TAU
            };
            Slide {
                kind,
                ground,
                slope,
                speed,
                fall,
                yaw: rng.unit() * std::f32::consts::PI,
                spin,
                friction,
                swept,
            }
        })
        .collect()
}

impl Slide {
    fn ticks(&self) -> usize {
        ((150. / (self.speed.max(1.) / 60.)) as usize).clamp(20, 90)
    }
    fn name(&self) -> String {
        format!(
            "{} {} {} slope {} speed {} fall {} yaw {} spin {} friction {}",
            self.kind.name(),
            if self.swept { "swept" } else { "unswept" },
            match self.ground {
                Ground::Box => "box",
                Ground::Hull => "hull",
                Ground::Mesh => "mesh",
                Ground::Crease => "crease",
            },
            self.slope,
            self.speed,
            self.fall,
            self.yaw,
            self.spin,
            self.friction
        )
    }
    /// The travel direction in the ground frame, and the body's own turn: a
    /// capsule lies along its travel so that it slides rather than rolls.
    fn travel(&self) -> (Vec3, Quat) {
        let dir = Vec3::new(self.fall.cos(), 0., self.fall.sin());
        let own = match self.kind {
            Kind::Capsule => {
                Quat::from_axis_angle(Vec3::Y, -self.fall)
                    * Quat::from_axis_angle(Vec3::Z, std::f32::consts::FRAC_PI_2)
            }
            _ => Quat::from_axis_angle(Vec3::Y, self.yaw),
        };
        (dir, own)
    }
    pub fn world(&self) -> World3 {
        let mut sim = scene();
        let friction = if self.friction { MU as f32 } else { 0. };
        let (body, other) = sim.edit(|w| {
            gravity(w, true);
            shapes(w, ground_mesh(None));
            let g = ground(w, self.ground, self.slope, friction);
            let frame = Quat::from_axis_angle(Vec3::Z, self.slope);
            let (dir, own) = self.travel();
            let mut angular = Vec3::new(0., self.spin, 0.);
            if self.kind == Kind::Sphere && self.friction {
                // A sphere under friction starts rolling.
                angular = Vec3::new(dir.z, 0., -dir.x) * (self.speed / 0.25);
            }
            let at = Vec3::new(0., rest(self.kind), 0.);
            let e = place_body(
                w,
                self.kind,
                frame,
                at,
                own,
                self.swept,
                friction,
                (dir * self.speed, angular),
            );
            (e, g)
        });
        World3 {
            sim,
            body,
            other,
            kind: self.kind,
        }
    }
    /// The closed form: the displacement along the plane after `t` seconds.
    fn expected(&self, t: f64) -> D3 {
        let (n, rise) = plane(f64::from(self.slope));
        let across = D3(0., 0., 1.);
        let dir = rise
            .scale(f64::from(self.fall).cos())
            .add(across.scale(f64::from(self.fall).sin()));
        let v0 = f64::from(self.speed);
        // Gravity along the plane.
        let g = D3(0., -G, 0.);
        let tangential = g.sub(n.scale(g.dot(n)));
        if !self.friction {
            return dir.scale(v0 * t).add(tangential.scale(0.5 * t * t));
        }
        if self.kind == Kind::Sphere {
            // Rolling without slip: five sevenths of gravity along the plane.
            return dir
                .scale(v0 * t)
                .add(tangential.scale(5. / 7. * 0.5 * t * t));
        }
        // Along the fall line: gravity's share and the dry friction opposing
        // the motion until it stops; below the friction angle it then rests.
        let along = tangential.dot(dir);
        let normal = G * f64::from(self.slope).cos();
        let a = along - MU * normal;
        if v0 == 0. {
            let creep = (along.abs() - MU * normal).max(0.) * along.signum();
            return dir.scale(0.5 * creep * t * t);
        }
        let stop = v0 / -a;
        let s = if a < 0. && t > stop {
            v0 * stop + 0.5 * a * stop * stop
        } else {
            v0 * t + 0.5 * a * t * t
        };
        dir.scale(s)
    }
}

pub fn judge_slides(runs: &[Slide], seeds: Seeds, failures: &mut Failures) -> usize {
    for (index, run) in runs.iter().enumerate() {
        let mut w = run.world();
        let start = D3::of(w.pose().translation);
        let (n, _) = plane(f64::from(run.slope));
        let (_, spin0) = w.velocity();
        let [mut lag, mut deep, mut lift, mut spin] = [Worst::default(); 4];
        let accel = G * f64::from(run.slope).sin() + if run.friction { MU * G } else { 0. };
        for tick in 0..run.ticks() {
            w.step(tick, seeds);
            let t = (tick + 1) as f64 / 60.;
            let p = D3::of(w.pose().translation).sub(start);
            let off = p.sub(run.expected(t));
            let off = off.sub(n.scale(off.dot(n))).length();
            let tolerance = POSITION
                + SPEED_SHARE * (1. + f64::from(run.speed)) * t
                + accel * t / 60.
                + ACCEL_TRAVEL * 0.5 * accel * t * t;
            lag.see(off / tolerance, tick);
            let sep = separation(run.kind, w.pose(), &[n]);
            deep.see(-sep / (SLOP + SAG), tick);
            lift.see(sep / LIFT, tick);
            if !run.friction {
                let (_, s) = w.velocity();
                spin.see((s.dot(n) - spin0.dot(n)).abs() / SPIN, tick);
            }
        }
        let name = run.name();
        failures.add("slide", index, &name, "lag", lag);
        failures.add("slide", index, &name, "sink", deep);
        failures.add("slide", index, &name, "lift", lift);
        failures.add("slide", index, &name, "spin", spin);
    }
    runs.len()
}

/// A run of the resting family: a body at rest on a slope.
#[derive(Clone, Copy, Debug)]
pub struct Rest {
    pub kind: Kind,
    pub ground: Ground,
    pub slope: f32,
    pub swept: bool,
}
pub const RESTS: usize = 60;
const RESTING_SLOPES: [f32; 5] = [0.1, 0.25, 0.4, 0.55, 0.7];
/// Tick by tick from the tenth (a body placed touching settles into the
/// slop with no warm start first), the velocity along the slope against the
/// closed form, and across it against zero: below the friction angle the
/// body rests; above it the velocity grows at the closed form's rate from
/// what it was at the tenth tick, to within a share of the friction bound
/// (a box's patch tips its load forward and slides with up to five and a
/// half percent less than `mu` of its weight, swept or not).
const CREEP: f64 = 2e-3;
const FRICTION_SHARE: f64 = 0.06;
const SETTLE: usize = 10;
const REST_TICKS: usize = 70;

pub fn rests(swept: bool) -> Vec<Rest> {
    (0..RESTS)
        .map(|i| Rest {
            kind: KINDS[i % 4],
            ground: [Ground::Box, Ground::Hull, Ground::Mesh][(i / 4) % 3],
            slope: RESTING_SLOPES[(i / 12) % 5],
            swept,
        })
        .collect()
}
impl Rest {
    fn name(&self) -> String {
        format!(
            "{} {} {:?} slope {}",
            self.kind.name(),
            if self.swept { "swept" } else { "unswept" },
            self.ground,
            self.slope
        )
    }
    /// The closed form of the acceleration down the fall line.
    fn accel(&self) -> f64 {
        let s = f64::from(self.slope);
        match self.kind {
            Kind::Sphere => 5. / 7. * G * s.sin(),
            _ => (G * s.sin() - MU * G * s.cos()).max(0.),
        }
    }
}

pub fn judge_rests(runs: &[Rest], seeds: Seeds, failures: &mut Failures) -> usize {
    for (index, run) in runs.iter().enumerate() {
        let slide = Slide {
            kind: run.kind,
            ground: run.ground,
            slope: run.slope,
            speed: 0.,
            fall: std::f32::consts::PI,
            yaw: 0.,
            spin: 0.,
            friction: true,
            swept: run.swept,
        };
        let mut w = slide.world();
        let (n, rise) = plane(f64::from(run.slope));
        let [mut creep, mut accel] = [Worst::default(); 2];
        let h = 1. / (60. * f64::from(w.sim.world().resource::<PhysicsConfig>().substeps));
        let mut previous = D3(0., 0., 0.);
        let mut increment = Worst::default();
        let mut settled = D3(0., 0., 0.);
        for tick in 0..REST_TICKS {
            w.step(tick, seeds);
            let (v, _) = w.velocity();
            // The velocity in the slope's plane.
            let v = v.sub(n.scale(v.dot(n)));
            let delta = v.sub(previous);
            previous = v;
            if tick + 1 == SETTLE {
                settled = v;
            }
            if tick < SETTLE {
                continue;
            }
            let t = (tick + 1 - SETTLE) as f64 / 60.;
            let a = run.accel();
            let bound = MU * G * f64::from(run.slope).cos();
            increment.see(
                delta.add(rise.scale(a / 60.)).length() / (CREEP + h * bound),
                tick,
            );
            let expected = if a == 0. {
                D3(0., 0., 0.)
            } else {
                settled.sub(rise.scale(a * t))
            };
            let error = v.sub(expected).length();
            if a == 0. {
                creep.see(error / CREEP, tick);
            } else {
                let bound = MU * G * f64::from(run.slope).cos();
                accel.see(error / (CREEP + FRICTION_SHARE * bound * t), tick);
            }
        }
        let name = run.name();
        failures.add("rest", index, &name, "creep", creep);
        failures.add("rest", index, &name, "accel", accel);
        failures.add("rest", index, &name, "increment", increment);
    }
    runs.len()
}

/// A run of the rediscovery family. A push: a swept body at rest, a convex
/// obstacle along +X beyond its first bounds, and a force toward it for one
/// tick. A joint: a swept body swinging at the run's speed on a rigid joint
/// of length `SWING` about a static pivot at the origin, from +X toward +Y,
/// and an obstacle across its circle at +Y: the solve turns the velocity
/// within the tick, so the straight path its first bounds held misses the
/// obstacle at the faster speeds.
#[derive(Clone, Copy, Debug)]
pub struct Reach {
    pub kind: Kind,
    pub obstacle: Obstacle,
    pub joint: bool,
    pub speed: f32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Obstacle {
    Wall,
    Ball,
    Rod,
    Hull,
}
pub const REACHES: usize = 128;
const REACH_SPEEDS: [f32; 4] = [15., 40., 120., 240.];
const REACH_TICKS: usize = 30;
/// How deep past the slop a body may reach into the obstacle.
const REACH_DEPTH: f64 = 0.01;
const SWING: f32 = 1.5;

pub fn reaches() -> Vec<Reach> {
    (0..REACHES)
        .map(|i| Reach {
            kind: KINDS[i % 4],
            obstacle: [
                Obstacle::Wall,
                Obstacle::Ball,
                Obstacle::Rod,
                Obstacle::Hull,
            ][(i / 4) % 4],
            joint: (i / 16) % 2 == 1,
            speed: REACH_SPEEDS[(i / 32) % 4],
        })
        .collect()
}
impl Reach {
    fn name(&self) -> String {
        format!(
            "{} {:?} {} speed {}",
            self.kind.name(),
            self.obstacle,
            if self.joint { "joint" } else { "push" },
            self.speed
        )
    }
    /// The obstacle's near face: past half a tick's travel, and past the
    /// body's reach with a margin its first bounds do not hold.
    fn near(&self) -> f32 {
        0.6 + 0.5 * self.speed / 60.
    }
    /// The obstacle's half thickness along the approach.
    fn half(&self) -> f32 {
        match self.obstacle {
            Obstacle::Wall | Obstacle::Hull => 0.1,
            Obstacle::Ball => 0.6,
            Obstacle::Rod => 0.3,
        }
    }
    /// The obstacle's centre: along +X for a push, across the swing's circle
    /// at +Y for a joint, its near side meeting the circle.
    fn centre(&self) -> Vec3 {
        if self.joint {
            // A tangent drift over a substep stretches the distance joint.
            // Put the compact targets on that arc at the fastest speed.
            let travel = self.speed / 240.;
            let sag = if matches!(self.obstacle, Obstacle::Ball | Obstacle::Rod) {
                travel * travel / (2. * SWING)
            } else {
                0.
            };
            Vec3::new(-self.half(), SWING + sag, 0.)
        } else {
            Vec3::new(self.near() + self.half(), 0., 0.)
        }
    }
    /// Intersect the whole centre chord with the open obstacle. For a rod,
    /// its cylinder and two spherical ends cover the capsule.
    fn crosses(&self, start: D3, end: D3) -> bool {
        let origin = start.sub(D3::of(self.centre()));
        let delta = end.sub(start);
        let closest = |p: D3, v: D3, lo: f64, hi: f64| {
            if lo > hi {
                return f64::INFINITY;
            }
            let speed = v.dot(v);
            let t = if speed > 0. {
                (-p.dot(v) / speed).clamp(lo, hi)
            } else {
                lo
            };
            p.add(v.scale(t)).length()
        };
        match self.obstacle {
            Obstacle::Wall | Obstacle::Hull => chord::crosses_box(
                [origin.0, origin.1, origin.2],
                [delta.0, delta.1, delta.2],
                [0.1, 3., 3.],
            ),
            Obstacle::Ball => closest(origin, delta, 0., 1.) < 0.6,
            Obstacle::Rod => {
                let (lo, hi) = chord::slab(origin.2, delta.2, 1.);
                closest(D3(origin.0, origin.1, 0.), D3(delta.0, delta.1, 0.), lo, hi) < 0.3
                    || [-1., 1.]
                        .into_iter()
                        .any(|z| closest(origin.sub(D3(0., 0., z)), delta, 0., 1.) < 0.3)
            }
        }
    }
    /// The signed distance from a point to the obstacle.
    fn distance(&self, p: D3) -> f64 {
        let c = D3::of(self.centre());
        match self.obstacle {
            Obstacle::Wall | Obstacle::Hull => {
                let h = [0.1, 3., 3.];
                let d = p.sub(c);
                let q = [d.0.abs() - h[0], d.1.abs() - h[1], d.2.abs() - h[2]];
                let outside = D3(q[0].max(0.), q[1].max(0.), q[2].max(0.)).length();
                outside + q[0].max(q[1]).max(q[2]).min(0.)
            }
            Obstacle::Ball => p.sub(c).length() - 0.6,
            Obstacle::Rod => {
                let d = p.sub(c);
                let z = d.2.clamp(-1., 1.);
                D3(d.0, d.1, d.2 - z).length() - 0.3
            }
        }
    }
    fn world(&self) -> World3 {
        let mut sim = scene();
        let (body, other) = sim.edit(|w| {
            gravity(w, false);
            shapes(w, ground_mesh(None));
            let (shape, table) = match self.obstacle {
                Obstacle::Wall => (
                    Shape::Box {
                        half: Vec3::new(0.1, 3., 3.),
                    },
                    None,
                ),
                Obstacle::Hull => (circle(1.), Some(2)),
                Obstacle::Ball => (circle(0.6), None),
                Obstacle::Rod => (
                    Shape::Capsule {
                        radius: 0.3,
                        half_height: 1.,
                    },
                    None,
                ),
            };
            let o = body(w, 0., 0., MotionKind::STATIC, shape);
            let rotation = if self.obstacle == Obstacle::Rod {
                Quat::from_axis_angle(Vec3::X, std::f32::consts::FRAC_PI_2)
            } else {
                Quat::IDENTITY
            };
            let pose = Pose {
                translation: self.centre(),
                rotation,
                ..Pose::IDENTITY
            };
            w.insert(o, Transform(pose));
            if let Some(ordinal) = table {
                w.insert(
                    o,
                    ShapeRef {
                        table_kind: 1,
                        ordinal,
                    },
                );
            }
            let own = match self.kind {
                Kind::Capsule => Quat::from_axis_angle(Vec3::Z, std::f32::consts::FRAC_PI_2),
                _ => Quat::IDENTITY,
            };
            let (at, v) = if self.joint {
                (Vec3::new(SWING, 0., 0.), Vec3::new(0., self.speed, 0.))
            } else {
                (Vec3::ZERO, Vec3::ZERO)
            };
            let e = place_body(
                w,
                self.kind,
                Quat::IDENTITY,
                at,
                own,
                true,
                0.,
                (v, Vec3::ZERO),
            );
            w.resource_mut::<PhysicsConfig>().quiet_ticks = 65535;
            if self.joint {
                let pivot = body(w, 0., 0., MotionKind::STATIC, circle(0.05));
                let j = w.spawn(());
                set(
                    w,
                    j,
                    Joint3D {
                        endpoints: [pivot, e].map(EntityKey::from_entity),
                        rest_length: SWING,
                        hertz: 0.,
                        damping_ratio: 1.,
                        ..Default::default()
                    },
                );
            } else {
                set(
                    w,
                    e,
                    Forces3D {
                        force: [self.speed * 60., 0., 0.],
                        torque: [0.; 3],
                    },
                );
            }
            (e, o)
        });
        World3 {
            sim,
            body,
            other,
            kind: self.kind,
        }
    }
}

pub fn judge_reaches(runs: &[Reach], seeds: Seeds, failures: &mut Failures) -> usize {
    for (index, run) in runs.iter().enumerate() {
        let mut w = run.world();
        let [mut deep, mut crossed] = [Worst::default(); 2];
        if seeds.skip_sweep {
            let e = w.body;
            let o = w.other;
            w.sim.edit(|world| {
                if !run.joint {
                    let mut c = *world.require::<Collider>(o);
                    c.sensor = true;
                    world.insert(o, c);
                }
                let mut r = *world.require::<RigidBody3D>(e);
                r.ccd_mode = CcdMode::SPECULATIVE;
                set(world, e, r);
            });
        }
        let mut closest = f64::INFINITY;
        let mut last = D3::of(w.pose().translation);
        let mut fastest = 0f64;
        for tick in 0..REACH_TICKS {
            w.step(tick, seeds);
            if tick == 0 && !run.joint {
                let e = w.body;
                w.sim.edit(|w| set(w, e, Forces3D::default()));
            }
            fastest = fastest.max(w.velocity().0.length());
            let (points, r) = core(run.kind, w.pose());
            let sep = points
                .iter()
                .map(|p| run.distance(*p))
                .fold(f64::INFINITY, f64::min)
                - r;
            deep.see(-sep / (SLOP + REACH_DEPTH), tick);
            closest = closest.min(sep);
            let here = D3::of(w.pose().translation);
            if run.crosses(last, here) {
                crossed.see(2., tick);
            }
            last = here;
        }
        let name = format!("{} fastest {fastest:.1}", run.name());
        failures.add(
            "reach",
            index,
            &name,
            "missed",
            Worst(closest / 0.03, REACH_TICKS),
        );
        failures.add("reach", index, &name, "sink", deep);
        failures.add("reach", index, &name, "crossed", crossed);
    }
    runs.len()
}

/// A run of the landing family: a capsule laid level on a slope, its upper
/// end touching, moving down the slope; it pivots onto its lower end.
#[derive(Clone, Copy, Debug)]
pub struct Landing {
    pub ground: Ground,
    pub slope: f32,
    pub speed: f32,
    pub swept: bool,
    /// The control: the capsule laid along the slope, both ends seated.
    pub seated: bool,
}
pub const LANDINGS: usize = 48;
const LANDING_TICKS: usize = 60;
pub fn landings(swept: bool, seated: bool) -> Vec<Landing> {
    (0..LANDINGS)
        .map(|i| Landing {
            ground: [Ground::Box, Ground::Hull, Ground::Mesh, Ground::Crease][i % 4],
            slope: [0.1, 0.2, 0.3][(i / 4) % 3],
            speed: [0.5, 2., 6., 15.][(i / 12) % 4],
            swept,
            seated,
        })
        .collect()
}
impl Landing {
    fn name(&self) -> String {
        format!(
            "capsule {} {:?} slope {} speed {}{}",
            if self.swept { "swept" } else { "unswept" },
            self.ground,
            self.slope,
            self.speed,
            if self.seated { " seated" } else { "" }
        )
    }
    /// The surface's planes: for a crease, the shallow part at negative X
    /// and the steep part at positive X.
    fn normals(&self) -> Vec<D3> {
        let s = f64::from(self.slope);
        match self.ground {
            Ground::Crease => vec![plane(s).0, plane(s + 0.15).0],
            _ => vec![plane(s).0],
        }
    }
    fn world(&self) -> World3 {
        self.ordered_world(false)
    }
    fn ordered_world(&self, capsule_first: bool) -> World3 {
        let mut sim = scene();
        let s = f64::from(self.slope);
        let crease = (self.ground == Ground::Crease).then_some((s, s + 0.15));
        let (body, other) = sim.edit(|w| {
            gravity(w, true);
            shapes(w, ground_mesh(crease));
            let surface = |w: &mut World| ground(w, self.ground, self.slope, MU as f32);
            let g = (!capsule_first).then(|| surface(w));
            // On a crease the capsule starts on the steep part.
            let face = if crease.is_some() { s + 0.15 } else { s };
            let (n, rise) = plane(face);
            let x0 = if crease.is_some() { 1.5 } else { 0. };
            let on = D3(x0, x0 * face.tan(), 0.);
            let lying = Quat::from_axis_angle(Vec3::Z, std::f32::consts::FRAC_PI_2);
            let (centre, own) = if self.seated {
                let c = on.add(n.scale(0.2));
                (c, Quat::from_axis_angle(Vec3::Z, face as f32) * lying)
            } else {
                // Level: the axis along X, its upper end at +X touching.
                // directly above the point `on`.
                let end = D3(0.4, 0., 0.);
                (on.sub(end).add(D3(0., 0.2 / n.1, 0.)), lying)
            };
            let v = rise.scale(-f64::from(self.speed));
            let e = place_body(
                w,
                Kind::Capsule,
                Quat::IDENTITY,
                Vec3::new(centre.0 as f32, centre.1 as f32, centre.2 as f32),
                own,
                self.swept,
                MU as f32,
                (Vec3::new(v.0 as f32, v.1 as f32, 0.), Vec3::ZERO),
            );
            (e, g.unwrap_or_else(|| surface(w)))
        });
        World3 {
            sim,
            body,
            other,
            kind: Kind::Capsule,
        }
    }
}

pub fn judge_landings(runs: &[Landing], seeds: Seeds, failures: &mut Failures) -> usize {
    for (index, run) in runs.iter().enumerate() {
        let mut w = run.world();
        let normals = run.normals();
        let mut deep = Worst::default();
        let mut lift = Worst::default();
        let mut nearest = f64::INFINITY;
        let end_gap = |pose| {
            let (ends, r) = core(Kind::Capsule, pose);
            ends.iter()
                .map(|p| {
                    normals
                        .iter()
                        .map(|n| p.dot(*n) - r)
                        .fold(f64::INFINITY, f64::min)
                })
                .fold(f64::NEG_INFINITY, f64::max)
        };
        let initial = end_gap(w.pose());
        for tick in 0..LANDING_TICKS {
            w.step(tick, seeds);
            let sep = separation(w.kind, w.pose(), &normals);
            let gap = end_gap(w.pose());
            nearest = nearest.min(gap);
            lift.see((gap - initial) / 0.01, tick);
            deep.see(-sep / 0.008, tick);
        }
        failures.add("landing", index, &run.name(), "lift", lift);
        failures.add(
            "landing",
            index,
            &run.name(),
            "missed",
            Worst(nearest / 0.008, LANDING_TICKS),
        );
        failures.add("landing", index, &run.name(), "deep", deep);
    }
    runs.len()
}

#[test]
#[ignore = "hourly: trace sliding travel at a clamp"]
fn sliding_at_a_clamp_keeps_tangent_travel() {
    for index in [270, 282] {
        let run = slides(true)[index];
        let mut w = run.world();
        let start = D3::of(w.pose().translation);
        let n = plane(f64::from(run.slope)).0;
        let spin = w.velocity().1;
        assert!(spin.length() > 0. && spin.sub(n.scale(n.dot(spin))).length() < 1e-5);
        let mut previous = start;
        for tick in 1..=run.ticks() {
            w.sim.step(1);
            let t = tick as f64 / 60.;
            let expected = run.expected(t).sub(run.expected((tick - 1) as f64 / 60.));
            let now = D3::of(w.pose().translation);
            let error = now.sub(previous).sub(expected);
            let tangent = error.sub(n.scale(error.dot(n))).length();
            assert!(
                tangent < 0.0001,
                "slide {index}, tick {tick}, error {tangent}"
            );
            previous = now;
        }
    }
}

#[test]
fn capsules_cross_a_concave_crease_without_sinking() {
    for seated in [false, true] {
        for slope in [0.1, 0.2, 0.3] {
            for speed in [6., 12., 13., 14., 15., 16., 17., 18.] {
                let run = Landing {
                    ground: Ground::Crease,
                    slope,
                    speed,
                    swept: false,
                    seated,
                };
                let normals = run.normals();
                for capsule_first in [false, true] {
                    let mut w = run.ordered_world(capsule_first);
                    let tangent = plane(f64::from(slope)).1;
                    let mut previous = D3::of(w.pose().translation);
                    let mut depth = Worst::default();
                    for tick in 1..=LANDING_TICKS {
                        w.sim.step(1);
                        let sep = separation(w.kind, w.pose(), &normals);
                        depth.see(-sep, tick);
                        let now = D3::of(w.pose().translation);
                        let downhill = previous.sub(now).dot(tangent) * 60.;
                        previous = now;
                        // Allow 15% speed loss at the fold and full dry friction
                        // throughout the slide, ignoring downhill gravity.
                        let minimum = 0.85 * f64::from(speed) - MU * G * tick as f64 / 60.;
                        assert!(
                            downhill >= minimum,
                            "{run:?}, tick {tick}, downhill speed {downhill}, minimum {minimum}"
                        );
                        assert!(
                            (-0.008..=3. * SLOP).contains(&sep),
                            "{run:?}, capsule first {capsule_first}, tick {tick}, gap {sep}"
                        );
                    }
                    let pos = w.pose().translation;
                    let gap = separation(w.kind, w.pose(), &normals[..1]);
                    assert!(
                        pos.x < -1. && gap <= SLOP,
                        "{run:?}, ended at {pos:?}, gap {gap}"
                    );
                    println!(
                        "{} capsule first {capsule_first}: depth {:.7} at tick {}",
                        run.name(),
                        depth.0,
                        depth.1
                    );
                }
            }
        }
    }
}
