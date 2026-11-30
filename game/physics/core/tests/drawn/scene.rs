//! A drawn scene: a small value that prints as the lines that rebuild it,
//! and the seeded draw over the product (LLP 1188 D4).
use super::solid::{add, cross, dot, mul, sub, unit, wide, Form, Frame, Piece, V};
use std::fmt;

/// The coordinate a far scene is drawn about.
pub const FAR: f32 = 524288.;

/// The swept domain D4 admits, inclusive: a rate component, a root
/// coordinate, and the least radius of a volumetric part.
pub const MOST_RATE: f64 = 8_388_608.;
pub const MOST_COORDINATE: f64 = 2_097_152.;
pub const LEAST_RADIUS: f64 = 1. / 1_048_576.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Fixed,
    Prescribed,
    Dynamic,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Solid {
    Round(f32),
    /// Radius and half height, along the body's y.
    Capsule(f32, f32),
    /// Half extents; one below the contact slop makes a thin plate.
    Box([f32; 3]),
    /// A box of half extents `(s, s/2, s)` and a ball of radius `s/2` beside it.
    Compound(f32),
    /// A planar chain's vertices with a ghost at each end, or a mesh's
    /// triangles three points at a time, in the body's frame.
    Terrain(Vec<[f32; 3]>),
}

/// The seven solids of the product.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Class {
    Round,
    Box,
    Capsule,
    Compound,
    Plate,
    Chain,
    Mesh,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Body {
    pub kind: Kind,
    pub swept: bool,
    pub solid: Solid,
    /// Placement relative to the scene's origin.
    pub at: [f32; 3],
    /// Radians about `axis` (0 is z, 1 is x, 2 is y); the spin turns about it too.
    pub turn: f32,
    pub axis: u8,
    /// A dynamic body's first velocity, or a prescribed body's rate: its
    /// target each tick is one more `v * dt` and `spin * dt` from its start.
    pub v: [f32; 3],
    pub spin: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub spatial: bool,
    pub substeps: u32,
    pub advances: u32,
    pub origin: [f32; 3],
    pub friction: f32,
    pub ticks: u32,
    pub bodies: Vec<Body>,
    /// Drawn with its subject outside the swept domain D4 admits.
    pub outside: bool,
}

/// A convex part as `(radius, half height)` or half extents, with its place
/// in the body.
pub type Part = (Result<(f32, f32), [f32; 3]>, [f32; 3]);

impl Solid {
    pub fn class(&self, spatial: bool) -> Class {
        match self {
            Solid::Round(_) => Class::Round,
            Solid::Capsule(..) => Class::Capsule,
            Solid::Box(h) if h.iter().any(|x| *x < 0.005) => Class::Plate,
            Solid::Box(_) => Class::Box,
            Solid::Compound(_) => Class::Compound,
            Solid::Terrain(_) if spatial => Class::Mesh,
            Solid::Terrain(_) => Class::Chain,
        }
    }
    /// Its convex parts.
    pub fn parts(&self) -> Vec<Part> {
        match *self {
            Solid::Round(r) => vec![(Ok((r, 0.)), [0.; 3])],
            Solid::Capsule(r, h) => vec![(Ok((r, h)), [0.; 3])],
            Solid::Box(h) => vec![(Err(h), [0.; 3])],
            Solid::Compound(s) => vec![
                (Err([s, s * 0.5, s]), [0.; 3]),
                (Ok((s * 0.5, 0.)), [s * 1.25, s * 0.25, 0.]),
            ],
            Solid::Terrain(_) => vec![],
        }
    }
    /// The pieces of the solid under a body's frame.
    pub fn pieces(&self, body: &Frame, spatial: bool) -> Vec<Piece> {
        if let Solid::Terrain(points) = self {
            let p: Vec<V> = points.iter().map(|p| wide(*p)).collect();
            let faces: Vec<(Vec<V>, V)> = if spatial {
                p.chunks(3)
                    .map(|t| (t.to_vec(), unit(cross(sub(t[1], t[0]), sub(t[2], t[0])))))
                    .collect()
            } else {
                (1..p.len() - 2)
                    .map(|i| {
                        let e = unit(sub(p[i + 1], p[i]));
                        (vec![p[i], p[i + 1]], [-e[1], e[0], 0.])
                    })
                    .collect()
            };
            return faces
                .into_iter()
                .map(|(pts, n)| Piece {
                    form: Form::Face(pts, n),
                    at: *body,
                })
                .collect();
        }
        self.parts()
            .into_iter()
            .map(|(form, at)| Piece {
                form: match form {
                    Ok((r, h)) => Form::Round(r as f64, h as f64),
                    Err(h) => Form::Box(wide(h)),
                },
                at: body.compose(&Frame {
                    c: wide(at),
                    ..Frame::IDENTITY
                }),
            })
            .collect()
    }
}

impl Body {
    pub fn axis(&self) -> [f32; 3] {
        [[0., 0., 1.], [1., 0., 0.], [0., 1., 0.]][self.axis as usize % 3]
    }
    pub fn moving(&self) -> bool {
        self.kind != Kind::Fixed && (self.v != [0.; 3] || self.spin != 0.)
    }
}

fn floats(f: &mut fmt::Formatter<'_>, xs: &[f32]) -> fmt::Result {
    xs.iter().try_for_each(|x| write!(f, " {x:?}"))
}

impl fmt::Display for Scene {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tier = if self.spatial { "spatial" } else { "planar" };
        write!(
            f,
            "{tier} substeps {} advances {} origin",
            self.substeps, self.advances
        )?;
        floats(f, &self.origin)?;
        write!(f, " friction {:?} ticks {}", self.friction, self.ticks)?;
        writeln!(f, "{}", if self.outside { " outside" } else { "" })?;
        for b in &self.bodies {
            let kind = ["fixed", "prescribed", "dynamic"][b.kind as usize];
            write!(f, "{kind} {} ", if b.swept { "swept" } else { "plain" })?;
            match &b.solid {
                Solid::Round(r) => write!(f, "round {r:?}")?,
                Solid::Capsule(r, h) => write!(f, "capsule {r:?} {h:?}")?,
                Solid::Box(h) => {
                    write!(f, "box")?;
                    floats(f, h)?
                }
                Solid::Compound(s) => write!(f, "compound {s:?}")?,
                Solid::Terrain(p) => {
                    write!(f, "terrain {}", p.len())?;
                    p.iter().try_for_each(|p| floats(f, p))?
                }
            }
            write!(f, " at")?;
            floats(f, &b.at)?;
            write!(f, " turn {:?} {} v", b.turn, b.axis)?;
            floats(f, &b.v)?;
            writeln!(f, " spin {:?}", b.spin)?;
        }
        Ok(())
    }
}

impl Scene {
    /// Read a scene back from the lines it prints as.
    pub fn parse(text: &str) -> Scene {
        let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
        let head: Vec<&str> = lines.next().unwrap().split_whitespace().collect();
        let num = |s: &str| s.parse::<f32>().unwrap();
        let three = |t: &[&str]| [num(t[0]), num(t[1]), num(t[2])];
        let mut scene = Scene {
            spatial: head[0] == "spatial",
            substeps: head[2].parse().unwrap(),
            advances: head[4].parse().unwrap(),
            origin: three(&head[6..9]),
            friction: num(head[10]),
            ticks: head[12].parse().unwrap(),
            bodies: vec![],
            outside: head.get(13) == Some(&"outside"),
        };
        for line in lines {
            let t: Vec<&str> = line.split_whitespace().collect();
            let kind = match t[0] {
                "fixed" => Kind::Fixed,
                "prescribed" => Kind::Prescribed,
                _ => Kind::Dynamic,
            };
            let at = t.iter().position(|x| *x == "at").unwrap();
            let solid = match t[2] {
                "round" => Solid::Round(num(t[3])),
                "capsule" => Solid::Capsule(num(t[3]), num(t[4])),
                "box" => Solid::Box(three(&t[3..6])),
                "compound" => Solid::Compound(num(t[3])),
                _ => Solid::Terrain(t[4..at].chunks(3).map(three).collect()),
            };
            scene.bodies.push(Body {
                kind,
                swept: t[1] == "swept",
                solid,
                at: three(&t[at + 1..at + 4]),
                turn: num(t[at + 5]),
                axis: t[at + 6].parse().unwrap(),
                v: three(&t[at + 8..at + 11]),
                spin: num(t[at + 12]),
            });
        }
        scene
    }
    /// Where a body stands in the world before the first step.
    pub fn place(&self, body: &Body) -> [f32; 3] {
        [
            self.origin[0] + body.at[0],
            self.origin[1] + body.at[1],
            self.origin[2] + body.at[2],
        ]
    }
}

/// A splitmix64 stream: one seed, one scene.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x1188)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn pick<T: Clone>(&mut self, xs: &[T]) -> T {
        xs[(self.next() % xs.len() as u64) as usize].clone()
    }
    fn chance(&mut self, per_cent: u64) -> bool {
        self.next() % 100 < per_cent
    }
}

fn turned(turn: f64, axis: u8) -> Frame {
    let (s, c) = ((turn * 0.5).sin() as f32, (turn * 0.5).cos() as f32);
    let a = [[0., 0., 1.], [1., 0., 0.], [0., 1., 0.]][axis as usize % 3];
    Frame::of([0.; 3], [a[0] * s, a[1] * s, a[2] * s, c])
}

/// How far a solid reaches from its body's origin along a unit direction.
fn support(solid: &Solid, turn: f32, axis: u8, dir: V) -> f64 {
    solid
        .pieces(&turned(turn as f64, axis), true)
        .iter()
        .map(|p| {
            dot(p.at.c, dir)
                + match &p.form {
                    Form::Round(r, h) => r + h * dot(p.at.r[1], dir).abs(),
                    Form::Box(h) => (0..3).map(|i| h[i] * dot(p.at.r[i], dir).abs()).sum(),
                    Form::Face(..) => 0.,
                }
        })
        .fold(f64::MIN, f64::max)
}

fn narrow(v: V) -> [f32; 3] {
    [v[0] as f32, v[1] as f32, v[2] as f32]
}

/// Draw one scene of the product: a swept subject at the origin of a frame
/// (a normal, a tangent and the axis across them) and one to three solids
/// placed about it by direction, gap and shift, so that they meet at once.
pub fn draw(spatial: bool, seed: u64) -> Scene {
    let mut r = Rng::new(seed);
    let substeps = r.pick(&[1, 4]);
    let advances = r.pick(&[0, 16]);
    let origin = r.pick(&[
        [0.; 3],
        [0.; 3],
        [0.; 3],
        [0.; 3],
        [FAR, 0., 0.],
        [FAR, FAR, 0.],
    ]);
    let friction = if r.chance(15) { 0.5 } else { 0. };
    let mut normals = vec![[0., 1., 0.]; 4];
    normals.extend([[0.6, 0.8, 0.], [0.707_106_77, 0.707_106_77, 0.]]);
    if spatial {
        normals.push([0., 0., 1.]);
    }
    let n: V = r.pick(&normals);
    let t: V = if n[2] != 0. {
        [1., 0., 0.]
    } else {
        [n[1], -n[0], 0.]
    };
    let b = cross(t, n);
    let lean = if n[2] != 0. {
        0.
    } else {
        (t[1]).atan2(t[0]) as f32
    };

    let dynamic = r.chance(60);
    let solid = r.pick(&[
        Solid::Round(0.25),
        Solid::Round(0.125),
        Solid::Box([0.5, 0.25, 0.5]),
        Solid::Box([0.25; 3]),
        Solid::Capsule(0.125, 0.25),
        Solid::Compound(0.25),
        Solid::Box([0.5, 0.001, 0.5]),
    ]);
    let at: V = r.pick(&[[0.; 3], [0.; 3], [1., 0.25, 0.], [0.3, 0.7, 0.]]);
    let turn = lean + r.pick(&[0., 0., 0., 0.3, std::f32::consts::FRAC_PI_4]);
    let mut subject = Body {
        kind: if dynamic {
            Kind::Dynamic
        } else {
            Kind::Prescribed
        },
        swept: true,
        solid,
        at: narrow(at),
        turn,
        axis: 0,
        v: [0.; 3],
        spin: 0.,
    };
    let reach = |dir: V| support(&subject.solid, subject.turn, 0, dir);

    let count = r.pick(&[1, 1, 2, 2, 3]);
    let floor = r.chance(70);
    let mut others = Vec::new();
    let mut dirs: Vec<V> = Vec::new();
    let mut level = None;
    for i in 0..count {
        let below = mul(n, -1.);
        let d: V = if i == 0 && floor {
            below
        } else {
            let mut ds = vec![t, t, t, n, n, mul(t, -1.), below, unit(sub(t, n))];
            if spatial {
                ds.extend([b, mul(b, -1.)]);
            }
            r.pick(&ds)
        };
        let across: V = if d[2] != 0. {
            [1., 0., 0.]
        } else {
            [-d[1], d[0], 0.]
        };
        let gap = if i == 0 && floor {
            r.pick(&[0., 0., 0., 0.002, -0.0015, 0.02, 0.25])
        } else {
            r.pick(&[0., 0.002, 0.02, 0.25, 0.25, 1.])
        };
        let kind = if i == 0 && floor {
            r.pick(&[
                Kind::Fixed,
                Kind::Fixed,
                Kind::Prescribed,
                Kind::Prescribed,
                Kind::Dynamic,
            ])
        } else {
            r.pick(&[Kind::Fixed, Kind::Fixed, Kind::Prescribed, Kind::Dynamic])
        };
        let long = r.pick(&[0.5f32, 2., 4.]);
        let walls = [
            Solid::Box([long, 0.25, long]),
            Solid::Box([long, 0.25, long]),
            Solid::Box([long, 0.001, long]),
            Solid::Terrain(vec![]),
        ];
        let loose = [
            Solid::Round(0.25),
            Solid::Box([0.25; 3]),
            Solid::Capsule(0.125, 0.25),
            Solid::Compound(0.25),
        ];
        let mut solid = if i == 0 && floor || r.chance(60) {
            r.pick(&walls)
        } else {
            r.pick(&loose)
        };
        if kind != Kind::Fixed && matches!(solid, Solid::Terrain(_)) {
            solid = Solid::Box([long, 0.25, long]);
        }
        let wall = matches!(solid, Solid::Box(h) if h[0] == long);
        let (mut turn, mut axis) = (r.pick(&[0f32, 0., 0.3]), 0);
        if wall && d[2] == 0. {
            // The wall's top, its own y, faces the subject.
            turn = (d[0]).atan2(-d[1]) as f32;
        } else if wall {
            (turn, axis) = (std::f32::consts::FRAC_PI_2 * d[2] as f32, 1);
        }
        let edge = long as f64;
        let shift = r.pick(&[0., 0., 0., edge, -edge, edge * 0.5]);
        let mut touch = add(add(at, mul(d, reach(d) + gap)), mul(across, shift));
        if i == 0 && floor {
            level = Some(dot(at, n) - reach(below) - gap);
        }
        // Beside the subject and over its floor: a mobile solid stands on the
        // floor, carried, and a wall most often ends a little above it.
        let beside = if i > 0 && dot(d, n) == 0. {
            level
        } else {
            None
        };
        let stands = match (beside, kind == Kind::Dynamic) {
            (Some(level), true) => Some(level),
            (Some(level), false) if !loose.contains(&solid) && r.chance(70) => {
                Some(level + r.pick(&[0.01, 0.05, 0.3]))
            }
            _ => None,
        };
        let mut body = Body {
            kind,
            swept: kind != Kind::Fixed && r.chance(50),
            solid,
            at: [0.; 3],
            turn,
            axis,
            v: [0.; 3],
            spin: 0.,
        };
        if let Solid::Terrain(points) = &mut body.solid {
            (body.turn, body.axis) = (0., 0);
            let (e, f) = (mul(across, 1.), cross(d, across));
            let (l0, l1) = (edge, r.pick(&[0.5, 2., 4.]));
            if let Some(low) = stands {
                let (x, y) = (dot(e, n), dot(f, n));
                let under = if spatial {
                    -l0 * x.abs() - l1 * y.abs()
                } else {
                    (-l0 * x).min(l1 * x)
                };
                touch = add(touch, mul(n, low - under - dot(touch, n)));
            }
            if spatial {
                let corner = |x: f64, y: f64| narrow(add(touch, add(mul(e, x), mul(f, y))));
                let (a, bb, c, dd) = (
                    corner(-l0, -l1),
                    corner(l0, -l1),
                    corner(l0, l1),
                    corner(-l0, l1),
                );
                *points = vec![a, c, bb, a, dd, c];
            } else {
                let on = |x: f64| narrow(add(touch, mul(e, x)));
                *points = vec![on(-l0 - 1.), on(-l0)];
                if r.chance(40) {
                    points.push(on(0.25));
                }
                points.extend([on(l1), on(l1 + 1.)]);
            }
        } else {
            let mut c = add(
                touch,
                mul(d, support(&body.solid, body.turn, body.axis, mul(d, -1.))),
            );
            if let Some(level) = stands {
                let low = support(&body.solid, body.turn, body.axis, below);
                c = add(c, mul(n, level + low - dot(c, n)));
            }
            body.at = narrow(c);
        }
        let speed = r.pick(&[0.05f64, 3., 3., 60.]);
        let way: V = match (kind, r.pick(&[0, 1, 2, 3, 4])) {
            (Kind::Fixed, _) | (Kind::Dynamic, 0..=2) | (Kind::Prescribed, 0) => [0.; 3],
            (_, 1 | 3) => mul(d, -1.),
            (Kind::Prescribed, 2) => d,
            _ => mul(across, r.pick(&[1., -1.])),
        };
        body.v = narrow(mul(way, speed));
        if i == 0 && floor && kind == Kind::Prescribed && r.chance(50) {
            // A platform creeping up under its rider, or carrying it along.
            body.v = narrow(r.pick(&[mul(n, 0.05), mul(t, 3.), mul(t, -3.), mul(t, 60.)]));
        }
        if kind == Kind::Prescribed && r.chance(10) {
            body.spin = 3.;
        }
        dirs.push(d);
        others.push(body);
    }

    let speed = r.pick(&[0.05f64, 3., 3., 60., 60., 1_310_720., 16_384.5]);
    let into = r.pick(&[0., 0., 1e-7, 0.05, 0.125]);
    let way: V = match r.pick(&[0, 1, 1, 1, 2, 2, 2, 2, 3, 4, 4, 5]) {
        0 => [0.; 3],
        1 => r.pick(&dirs),
        2 => add(mul(t, r.pick(&[1., 1., -1.])), mul(dirs[0], into)),
        3 => mul(dirs[0], -1.),
        4 => add(dirs[0], *dirs.last().unwrap()),
        _ => add(mul(t, 0.8), mul(n, r.pick(&[0.6, -0.6]))),
    };
    let mut v = mul(way, speed);
    if spatial && r.chance(15) {
        v = add(v, mul(b, speed * 0.3));
    }
    subject.v = narrow(v);
    if r.chance(25) {
        subject.spin = r.pick(&[3., -3., 30.]);
        if spatial {
            subject.axis = r.pick(&[0, 1, 2]);
            subject.turn = if subject.axis == 0 { subject.turn } else { 0. };
        }
    }
    let ticks = if speed <= 3. { 3 } else { 2 };
    let mut bodies = vec![subject];
    bodies.extend(others);
    Scene {
        spatial,
        substeps,
        advances,
        origin,
        friction,
        ticks,
        bodies,
        outside: false,
    }
}

/// Whether every body begins within the swept domain D4 admits.
pub fn admitted(scene: &Scene) -> bool {
    scene.bodies.iter().all(|b| {
        let at = scene.place(b);
        let rates = b.v.iter().chain([&b.spin]);
        let radius = match &b.solid {
            Solid::Round(r) | Solid::Capsule(r, _) => *r as f64,
            Solid::Box(h) => h.iter().fold(f64::MAX, |m, x| m.min(*x as f64)),
            Solid::Compound(s) => *s as f64 * 0.5,
            Solid::Terrain(_) => f64::MAX,
        };
        at.iter().all(|x| x.abs() as f64 <= MOST_COORDINATE)
            && rates.into_iter().all(|x| x.abs() as f64 <= MOST_RATE)
            && radius >= LEAST_RADIUS
    })
}

/// Push an admitted scene's swept subject outside the domain by one of
/// its bounds: a coordinate, a rate, a spin or the radius of its solid.
pub fn outside(mut scene: Scene, seed: u64) -> Scene {
    let mut r = Rng::new(seed ^ 0xd0_3a14);
    let beyond = 2. * MOST_RATE as f32;
    let subject = &mut scene.bodies[0];
    // A prescribed turn is a target angle, which a step reads modulo a
    // whole turn: its rate leaves the domain by its travel alone.
    let spins = if subject.kind == Kind::Dynamic { 2 } else { 1 };
    match r.pick(&[0, 1, spins, 3]) {
        0 => scene.origin[0] = 1.5 * MOST_COORDINATE as f32,
        1 => {
            let most = subject.v.iter().fold(0f32, |m, x| m.max(x.abs()));
            subject.v = if most > 0. {
                subject.v.map(|x| x * (beyond / most))
            } else {
                [beyond, 0., 0.]
            };
        }
        2 => subject.spin = beyond,
        _ => subject.solid = Solid::Round(0.5 * LEAST_RADIUS as f32),
    }
    scene.outside = true;
    scene
}
