//! The generated runs of the sliding instrument and the surfaces they cross.
use super::common::{self, *};
#[path = "../common/field.rs"]
mod field;
use field::{field_scene, Heightfield};

pub const FLAT_CASES: usize = 384;
pub const CURVED_CASES: usize = 192;
pub const GRAVITY: f64 = 10.;
/// A run on a tessellated flat mesh against one slab: the height and the
/// velocity agree to these, and no manifold tilts from the faces' normal.
pub const HEIGHT_TOLERANCE: f32 = 1e-3;
pub const VELOCITY_TOLERANCE: f32 = 1e-2;
/// A run on the faceted valley against its binary64 reference: the depth
/// of the soft contact, a lift off the surface it slides on, the normal
/// velocity a crossing may add, an energy gain, and a loss beyond the facet
/// turns' share as a fraction of what the run can spend.
pub const DEPTH_TOLERANCE: f32 = 0.02;
pub const LIFT_TOLERANCE: f32 = 0.1;
pub const GAIN_TOLERANCE: f32 = 0.5;
pub const ENERGY_GAIN: f64 = 0.05;
pub const ENERGY_LOSS: f64 = 0.2;
/// The valley's position check: a body's X against the sliding point's
/// may differ by this much and this share of the distance travelled, the
/// body's extent meeting a crossing before its centre does.
pub const POSITION_TOLERANCE: f64 = 0.05;
pub const POSITION_SHARE: f64 = 0.02;
const SPEEDS: [f32; 7] = [0., 0.5, 2., 6., 15., 40., 120.];
/// Half the side of the flat surfaces, in cells of one unit.
const HALF: i32 = 40;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BodyKind {
    Sphere,
    Capsule,
    Box,
    Hull,
}
impl BodyKind {
    pub fn name(self) -> &'static str {
        match self {
            BodyKind::Sphere => "sphere",
            BodyKind::Capsule => "capsule",
            BodyKind::Box => "box",
            BodyKind::Hull => "hull",
        }
    }
    /// The height of the body's centre when it rests on a surface at zero.
    pub fn rest(self) -> f32 {
        match self {
            BodyKind::Sphere => 0.25,
            BodyKind::Capsule => 0.2,
            BodyKind::Box | BodyKind::Hull => 0.25,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Travel {
    /// Frictionless sliding at the case's speed.
    Slide,
    /// Rolling without slip (round bodies) or sliding under friction.
    Roll,
    /// Falling onto the surface at the case's speed and sliding on.
    Land,
}
#[derive(Clone, Copy, Debug)]
pub struct Case {
    pub kind: BodyKind,
    pub motion: Travel,
    pub speed: f32,
    /// Direction of travel and the body's turn about +Y, in radians.
    pub angle: f32,
    pub yaw: f32,
    pub swept: bool,
    pub seed: u32,
    pub ticks: usize,
    /// Seeds of the instrument: one interior edge raised; a velocity added
    /// along +Y at tick 10; from tick 10 to 30 the body put back where it
    /// was each tick with its velocity kept, as a clamped sweep would leave
    /// it; and from tick 10 the body lowered by `sink` each tick.
    pub raised: bool,
    pub kick: f32,
    pub hold: bool,
    pub sink: f32,
    /// The recorded slider's surface: 8 by 4 unit cells, the sphere at z = 2.
    pub recorded: bool,
}
impl Case {
    /// The recorded slider: a sphere at 6 units/s along +X across an 8 by 4
    /// cell mesh, from x = 0.3 to x = 7.9, short of the far rim, where a slab
    /// would hold it on and the surface lets it fall.
    pub fn slider(swept: bool) -> Self {
        Self {
            kind: BodyKind::Sphere,
            motion: Travel::Slide,
            speed: 6.,
            angle: 0.,
            yaw: 0.,
            swept,
            seed: 0,
            ticks: 76,
            raised: false,
            kick: 0.,
            hold: false,
            sink: 0.,
            recorded: true,
        }
    }
}
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
    fn unit(&mut self) -> f32 {
        self.next() as f32 / (1u64 << 31) as f32
    }
}
pub fn generate(n: usize, seed: u64) -> Vec<Case> {
    let mut rng = Lcg(seed);
    let kinds = [
        BodyKind::Sphere,
        BodyKind::Capsule,
        BodyKind::Box,
        BodyKind::Hull,
    ];
    (0..n)
        .map(|i| {
            let kind = kinds[i % 4];
            let swept = (i / 4) % 2 == 1;
            let speed = SPEEDS[(i / 8) % SPEEDS.len()];
            let motion = match rng.next() % 3 {
                0 => Travel::Roll,
                1 if swept && speed > 0. => Travel::Land,
                _ => Travel::Slide,
            };
            // Every angle of crossing, edges and vertices alike: a turn of the
            // whole circle, with the axis directions and the diagonals kept.
            let angle = match i % 5 {
                0 => 0.,
                1 => std::f32::consts::FRAC_PI_4,
                _ => rng.unit() * std::f32::consts::TAU,
            };
            let travel = speed.max(1.) / 60.;
            let ticks = ((HALF as f32 * 1.5) / travel).min(90.) as usize;
            Case {
                kind,
                motion,
                speed,
                angle,
                yaw: rng.unit() * std::f32::consts::PI,
                swept,
                seed: rng.next(),
                ticks: ticks.max(20),
                raised: false,
                kick: 0.,
                hold: false,
                sink: 0.,
                recorded: false,
            }
        })
        .collect()
}

/// A valley across X, extruded along Z: nodes on a circle of radius `RADIUS`
/// one unit apart, so each facet turns by about a fortieth of a radian.
#[derive(Clone, Copy, Debug)]
pub struct Valley {
    pub width: f64,
}
const RADIUS: f64 = 40.;
pub const NODES: i32 = 24;
impl Valley {
    pub fn new(seed: u32) -> Self {
        Self {
            width: 0.75 + f64::from(seed % 4) * 0.125,
        }
    }
    fn node(&self, k: i32) -> [f64; 2] {
        let x = f64::from(k) * self.width;
        [x, RADIUS - (RADIUS * RADIUS - x * x).sqrt()]
    }
    /// The facet under `x`: nodes `k` and `k + 1`.
    pub fn facet(&self, x: f64) -> i32 {
        ((x / self.width).floor() as i32).clamp(-NODES, NODES - 1)
    }
    pub fn turn(&self) -> f64 {
        self.width / RADIUS
    }
    /// The slope of the facet under `x`, in radians.
    fn slope(&self, x: f64) -> f64 {
        let k = self.facet(x);
        let ([x0, y0], [x1, y1]) = (self.node(k), self.node(k + 1));
        (y1 - y0).atan2(x1 - x0)
    }
    /// The binary64 reference of a point sliding without friction on the
    /// faceted profile from `x` with velocity `(vx, vy)` in the profile's
    /// plane: its X after each of `ticks` ticks. A crossing keeps the
    /// velocity's share along the next facet, the contact being inelastic.
    pub fn slide(&self, x: f64, [vx, vy]: [f64; 2], ticks: usize) -> Vec<f64> {
        const SPLIT: usize = 200;
        let dt = 1. / 60. / SPLIT as f64;
        let (mut x, mut theta) = (x, self.slope(x));
        let mut s = vx * theta.cos() + vy * theta.sin();
        let mut out = Vec::with_capacity(ticks);
        for _ in 0..ticks {
            for _ in 0..SPLIT {
                s -= GRAVITY * theta.sin() * dt;
                x += s * theta.cos() * dt;
                let next = self.slope(x);
                s *= (next - theta).cos();
                theta = next;
            }
            out.push(x);
        }
        out
    }
    pub fn normal(&self, x: f64) -> [f64; 2] {
        let k = self.facet(x);
        let ([x0, y0], [x1, y1]) = (self.node(k), self.node(k + 1));
        let (dx, dy) = (x1 - x0, y1 - y0);
        let l = (dx * dx + dy * dy).sqrt();
        [-dy / l, dx / l]
    }
    /// The signed distance from a point in XY to the faceted profile,
    /// positive above it.
    pub fn distance(&self, [px, py]: [f64; 2]) -> f64 {
        let mut best = f64::INFINITY;
        for k in -NODES..NODES {
            let ([x0, y0], [x1, y1]) = (self.node(k), self.node(k + 1));
            let (dx, dy) = (x1 - x0, y1 - y0);
            let t = (((px - x0) * dx + (py - y0) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
            let (qx, qy) = (x0 + dx * t, y0 + dy * t);
            best = best.min(((px - qx).powi(2) + (py - qy).powi(2)).sqrt());
        }
        let k = self.facet(px);
        let ([x0, y0], [x1, y1]) = (self.node(k), self.node(k + 1));
        let below = (x1 - x0) * (py - y0) - (y1 - y0) * (px - x0) < 0.;
        if below {
            -best
        } else {
            best
        }
    }
    pub(super) fn mesh(&self) -> TriMesh3D {
        let mut v = Vec::new();
        let rows = 16;
        for k in -NODES..=NODES {
            let [x, y] = self.node(k);
            for z in -rows..=rows {
                v.push(Vec3::new(x as f32, y as f32, z as f32));
            }
        }
        grid_triangles(v, 2 * NODES as u32, 2 * rows as u32)
    }
}

/// Triangles over a grid of `(nx + 1) * (nz + 1)` vertices stored by
/// column, wound upward, the diagonal alternating by cell.
fn grid_triangles(v: Vec<Vec3>, nx: u32, nz: u32) -> TriMesh3D {
    let id = |x: u32, z: u32| x * (nz + 1) + z;
    let mut t = Vec::new();
    for x in 0..nx {
        for z in 0..nz {
            let [a, b, c, d] = [id(x, z), id(x, z + 1), id(x + 1, z), id(x + 1, z + 1)];
            if (x + z) % 2 == 0 {
                t.extend([[a, b, c], [c, b, d]]);
            } else {
                t.extend([[a, b, d], [a, d, c]]);
            }
        }
    }
    TriMesh3D::seal(v, t).unwrap()
}

/// The recorded slider's mesh: 8 by 4 unit cells at height zero; the seed
/// raises its interior column at x = 3.
fn recorded_mesh(raised: bool) -> TriMesh3D {
    let mut v = Vec::new();
    for x in 0..=8 {
        for z in 0..=4 {
            let y = if raised && x == 3 { 0.05 } else { 0. };
            v.push(Vec3::new(x as f32, y, z as f32));
        }
    }
    grid_triangles(v, 8, 4)
}

/// A flat mesh at height zero. For an odd seed its interior vertices are
/// moved within the plane, so its edges meet a body at every angle; for an
/// even one a body crosses vertices on the grid's lines.
pub(super) fn flat_mesh(seed: u32, raised: bool) -> TriMesh3D {
    let mut rng = Lcg(u64::from(seed) | 1);
    let n = 2 * HALF as u32;
    let mut v = Vec::new();
    for x in 0..=n {
        for z in 0..=n {
            let edge = x == 0 || z == 0 || x == n || z == n || seed.is_multiple_of(2);
            let (jx, jz) = if edge {
                (0., 0.)
            } else {
                ((rng.unit() - 0.5) * 0.5, (rng.unit() - 0.5) * 0.5)
            };
            let y = if raised && x == HALF as u32 + 1 {
                0.05
            } else {
                0.
            };
            v.push(Vec3::new(
                x as f32 - HALF as f32 + jx,
                y,
                z as f32 - HALF as f32 + jz,
            ));
        }
    }
    grid_triangles(v, n, n)
}

/// One surface: a single triangle at height zero covering the flat meshes'
/// square, so a body on it meets no edge or vertex where a run travels.
fn slab() -> TriMesh3D {
    let far = 2. * HALF as f32;
    let v = vec![
        Vec3::new(-far, 0., -far),
        Vec3::new(-far, 0., 3. * far),
        Vec3::new(3. * far, 0., -far),
    ];
    TriMesh3D::seal(v, vec![[0, 1, 2]]).unwrap()
}

#[derive(Clone, Copy, Debug)]
pub enum Surface {
    /// One triangle, the flat comparison's reference.
    Slab,
    Flat(u32),
    Valley(Valley),
}
#[derive(Clone, Copy, Debug)]
pub struct State {
    pub p: Vec3,
    pub v: Vec3,
}
pub struct Run {
    pub sim: Sim,
    pub body: Entity,
    #[allow(dead_code)]
    pub ground: Entity,
    kind: BodyKind,
    kick: f32,
    hold: bool,
    sink: f32,
    tick: usize,
}
fn hex_prism() -> ConvexHull3D {
    let mut v = Vec::new();
    for y in [-0.25f32, 0.25] {
        for k in 0..6 {
            let a = k as f32 * std::f32::consts::FRAC_PI_3;
            v.push(Vec3::new(0.35 * a.cos(), y, 0.35 * a.sin()));
        }
    }
    let mut faces = vec![(0..6).collect::<Vec<u32>>(), (6..12).rev().collect()];
    for k in 0..6 {
        let j = (k + 1) % 6;
        faces.push(vec![k, k + 6, j + 6, j]);
    }
    ConvexHull3D::seal(v, faces).unwrap()
}
impl Run {
    pub fn new(case: &Case, surface: Surface) -> Self {
        Self::on_surface(case, surface, false)
    }
    pub fn on_surface(case: &Case, surface: Surface, field: bool) -> Self {
        let mut sim = if field { field_scene() } else { scene() };
        let (body, ground) = sim.edit(|w| {
            let mut meshes = Vec::new();
            let ground = match surface {
                Surface::Slab => {
                    meshes.push(slab());
                    body(w, 0., 0., 0, circle(1.))
                }
                Surface::Flat(_) if field => {
                    let (n, origin) = if case.recorded {
                        (8, 0.)
                    } else {
                        (2 * HALF as u32, -HALF as f32)
                    };
                    let heights: Vec<_> = (0..=n)
                        .flat_map(|_| {
                            (0..=n).map(|x| if case.raised && x == 3 { 0.05 } else { 0. })
                        })
                        .collect();
                    meshes.push(
                        TriMesh3D::heightfield([n, n], [origin; 2], [1.; 2], &heights).unwrap(),
                    );
                    body(w, 0., 0., 0, circle(1.))
                }
                Surface::Valley(valley) if field => {
                    let heights: Vec<_> = (0..=32)
                        .flat_map(|_| (-NODES..=NODES).map(|k| valley.node(k)[1] as f32))
                        .collect();
                    meshes.push(
                        TriMesh3D::heightfield(
                            [2 * NODES as u32, 32],
                            [valley.node(-NODES)[0] as f32, -16.],
                            [valley.width as f32, 1.],
                            &heights,
                        )
                        .unwrap(),
                    );
                    body(w, 0., 0., 0, circle(1.))
                }
                Surface::Flat(_) if case.recorded => {
                    meshes.push(recorded_mesh(case.raised));
                    body(w, 0., 0., 0, circle(1.))
                }
                Surface::Flat(seed) => {
                    meshes.push(flat_mesh(seed, case.raised));
                    body(w, 0., 0., 0, circle(1.))
                }
                Surface::Valley(valley) => {
                    meshes.push(valley.mesh());
                    body(w, 0., 0., 0, circle(1.))
                }
            };
            w.insert_resource(Shapes3D::seal(vec![hex_prism()], meshes.clone()).unwrap());
            if !meshes.is_empty() {
                w.insert(
                    ground,
                    ShapeRef {
                        table_kind: 2,
                        ordinal: 0,
                    },
                );
            }
            let shape = match case.kind {
                BodyKind::Sphere => circle(0.25),
                BodyKind::Capsule => Shape::Capsule {
                    radius: 0.2,
                    half_height: 0.4,
                },
                BodyKind::Box => Shape::Box {
                    half: Vec3::new(0.4, 0.25, 0.3),
                },
                BodyKind::Hull => circle(1.),
            };
            // Across the valley the direction stays within 60 degrees of +X.
            let angle = match surface {
                Surface::Valley(_) => (case.angle - std::f32::consts::PI) / 3.,
                _ => case.angle,
            };
            let dir = Vec3::new(angle.cos(), 0., angle.sin());
            let start = match surface {
                Surface::Valley(_) => Vec3::new(-8., 0., 0.),
                _ if case.recorded => Vec3::new(0.3, 0., 2.),
                _ => dir * (-0.6 * HALF as f32),
            };
            let lift = match case.motion {
                Travel::Land => 1.5,
                _ => 0.,
            };
            let height = match surface {
                Surface::Valley(valley) => {
                    let [x0, y0] = valley.node(valley.facet(f64::from(start.x)));
                    let [x1, y1] = valley.node(valley.facet(f64::from(start.x)) + 1);
                    let t = (f64::from(start.x) - x0) / (x1 - x0);
                    // A body starts a little above its facet so that the
                    // reference's energy is not short of the contact's sag.
                    (y0 + (y1 - y0) * t) as f32 + 0.004
                }
                _ => 0.,
            };
            let e = body(w, start.x, case.kind.rest() + height + lift, 2, shape);
            let mut pose = w.require::<Transform>(e).0;
            pose.translation.z = start.z;
            let yaw = exact_game_math::Quat::from_axis_angle(Vec3::Y, case.yaw);
            pose.rotation = match case.kind {
                BodyKind::Capsule => {
                    yaw * exact_game_math::Quat::from_axis_angle(
                        Vec3::Z,
                        std::f32::consts::FRAC_PI_2,
                    )
                }
                _ => yaw,
            };
            if let Surface::Valley(valley) = surface {
                // Each body starts sitting on its facet as on level ground,
                // 0.004 above it, measured in binary64.
                let [nx, ny] = valley.normal(f64::from(start.x));
                let tilt = (-nx).atan2(ny) as f32;
                pose.rotation =
                    exact_game_math::Quat::from_axis_angle(Vec3::Z, tilt) * pose.rotation;
                pose.translation.y += (0.004 - separation(case.kind, pose, &valley)) as f32;
            }
            w.insert(e, Transform(pose));
            if case.kind == BodyKind::Hull {
                w.insert(
                    e,
                    ShapeRef {
                        table_kind: 1,
                        ordinal: 0,
                    },
                );
            }
            let friction = if case.motion == Travel::Roll { 0.5 } else { 0. };
            w.insert(
                e,
                Material {
                    friction,
                    restitution: 0.,
                },
            );
            w.insert(
                ground,
                Material {
                    friction,
                    restitution: 0.,
                },
            );
            if case.swept {
                let mut r = *w.require::<RigidBody3D>(e);
                r.ccd_mode = CcdMode::SWEPT;
                set(w, e, r);
            }
            let mut v = dir * case.speed;
            if case.motion == Travel::Land {
                v.y = -case.speed;
            }
            // On the valley a body starts moving along its facet, as the
            // sliding reference does, rather than launched off it.
            if let Surface::Valley(valley) = surface {
                let [nx, ny] = valley.normal(f64::from(start.x));
                v.y = v.x * (-nx / ny) as f32;
            }
            let round = matches!(case.kind, BodyKind::Sphere);
            let angular = if case.motion == Travel::Roll && round {
                Vec3::new(dir.z, 0., -dir.x) * (case.speed / 0.25)
            } else {
                Vec3::ZERO
            };
            set(
                w,
                e,
                Velocity3D {
                    linear: [v.x, v.y, v.z],
                    angular: [angular.x, angular.y, angular.z],
                    ..Default::default()
                },
            );
            (e, ground)
        });
        Self {
            sim,
            body,
            ground,
            kind: case.kind,
            // The seeds that move the body act on the surface under test.
            kick: if matches!(surface, Surface::Slab) {
                0.
            } else {
                case.kick
            },
            hold: case.hold && !matches!(surface, Surface::Slab),
            sink: if matches!(surface, Surface::Slab) {
                0.
            } else {
                case.sink
            },
            tick: 0,
        }
    }
    /// One tick, with the seeds of the case applied.
    pub fn step(&mut self) {
        let e = self.body;
        if self.tick == 10 && self.kick != 0. {
            let kick = self.kick;
            self.sim.edit(|w| {
                let mut v = *w.require::<Velocity3D>(e);
                v.linear[1] += kick;
                set(w, e, v);
            });
        }
        let before = self.sim.world().require::<Transform>(e).0;
        self.tick += 1;
        self.sim.step(1);
        let held = self.hold && (10..30).contains(&self.tick);
        if held || (self.sink != 0. && self.tick >= 10) {
            let sink = self.sink;
            self.sim.edit(|w| {
                let mut pose = w.require::<Transform>(e).0;
                if held {
                    pose.translation.x = before.translation.x;
                    pose.translation.z = before.translation.z;
                }
                pose.translation.y -= sink;
                w.insert(e, Transform(pose));
            });
        }
    }
    /// The height of the lowest point of the body's support.
    pub fn support(&self) -> f32 {
        let pose = self.sim.world().require::<Transform>(self.body).0;
        let (points, rounding) = core(self.kind, pose);
        points.iter().map(|p| p.y).fold(f32::INFINITY, f32::min) - rounding
    }
    pub fn state(&self) -> State {
        let w = self.sim.world();
        let v = w.require::<Velocity3D>(self.body).linear;
        State {
            p: w.require::<Transform>(self.body).0.translation,
            v: Vec3::new(v[0], v[1], v[2]),
        }
    }
    /// Manifolds this tick whose normal leaves `up` by more than 1e-3.
    pub fn spurious_normals(&self, up: Vec3) -> usize {
        let w = self.sim.world();
        w.resource::<ManifoldMetas3D>()
            .0
            .iter()
            .filter(|(_, m)| {
                let n = Vec3::new(m.normal[0], m.normal[1], m.normal[2]);
                n.dot(up).abs() < 1. - 1e-3
            })
            .count()
    }
    /// The body's separation from the valley in binary64: the least signed
    /// distance of its core's points less its rounding.
    pub fn separation(&self, valley: &Valley) -> f64 {
        let w = self.sim.world();
        separation(self.kind, w.require::<Transform>(self.body).0, valley)
    }
    /// Kinetic energy a unit of mass, from the body's own mass and inertia.
    pub fn energy(&self) -> f64 {
        let w = self.sim.world();
        let v = w.require::<Velocity3D>(self.body);
        let mass = w.require::<MassProps3D>(self.body);
        let turn = w.require::<Transform>(self.body).0.rotation;
        let spin = Vec3::new(v.angular[0], v.angular[1], v.angular[2]);
        let local = turn.inverse().rotate(spin);
        let w64 = [local.x, local.y, local.z].map(f64::from);
        let [xx, yy, zz, xy, xz, yz] = mass.inv_inertia.map(f64::from);
        let inv = [[xx, xy, xz], [xy, yy, yz], [xz, yz, zz]];
        // The inertia is the inverse of the stored inverse.
        let det = inv[0][0] * (inv[1][1] * inv[2][2] - inv[1][2] * inv[2][1])
            - inv[0][1] * (inv[1][0] * inv[2][2] - inv[1][2] * inv[2][0])
            + inv[0][2] * (inv[1][0] * inv[2][1] - inv[1][1] * inv[2][0]);
        let cof = |i: usize, j: usize| {
            let (r, c) = ([(i + 1) % 3, (i + 2) % 3], [(j + 1) % 3, (j + 2) % 3]);
            inv[r[0]][c[0]] * inv[r[1]][c[1]] - inv[r[0]][c[1]] * inv[r[1]][c[0]]
        };
        let mut rotational = 0.;
        for i in 0..3 {
            for j in 0..3 {
                rotational += w64[i] * cof(j, i) / det * w64[j];
            }
        }
        let linear = v.linear.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
        0.5 * linear + 0.5 * rotational * f64::from(mass.inv_mass)
    }
}
/// A body's separation from the valley in binary64: the least signed
/// distance of its core's points less its rounding.
pub fn separation(kind: BodyKind, pose: Pose, valley: &Valley) -> f64 {
    let (points, rounding) = core(kind, pose);
    points
        .into_iter()
        .map(|p| valley.distance([f64::from(p.x), f64::from(p.y)]))
        .fold(f64::INFINITY, f64::min)
        - f64::from(rounding)
}
/// The points of a body's core placed at `pose`, and its rounding.
pub fn core(kind: BodyKind, pose: Pose) -> (Vec<Vec3>, f32) {
    {
        let place = |v: Vec3| pose.transform(v);
        let points: Vec<Vec3> = match kind {
            BodyKind::Sphere => vec![place(Vec3::ZERO)],
            BodyKind::Capsule => (0..=64)
                .map(|i| place(Vec3::new(0., -0.4 + 0.8 * i as f32 / 64., 0.)))
                .collect(),
            BodyKind::Box => (0..8)
                .map(|i| {
                    let s = |b: u32, h: f32| if i & b == 0 { -h } else { h };
                    place(Vec3::new(s(1, 0.4), s(2, 0.25), s(4, 0.3)))
                })
                .collect(),
            BodyKind::Hull => (0..12)
                .map(|k| {
                    let a = (k % 6) as f32 * std::f32::consts::FRAC_PI_3;
                    let y = if k < 6 { -0.25 } else { 0.25 };
                    place(Vec3::new(0.35 * a.cos(), y, 0.35 * a.sin()))
                })
                .collect(),
        };
        let rounding = match kind {
            BodyKind::Sphere => 0.25,
            BodyKind::Capsule => 0.2,
            _ => 0.,
        };
        (points, rounding)
    }
}
