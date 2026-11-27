use super::*;
use exact_game_collide::{Collider, Shape};
use exact_game_core::Data;
use exact_game_data::{About, DecodeError, Named, Reader, SavedField, Shared, Writer};

#[derive(Clone, Debug, PartialEq, Data)]
#[data(name = "exact.physics.shapes_2d")]
struct ShapeTables {
    polygons: Shared<Vec<Vec<V>>>,
    chains: Shared<Vec<Vec<V>>>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Shapes2D(ShapeTables);

impl Named for Shapes2D {
    const NAME: &'static str = ShapeTables::NAME;
}

impl SavedField for Shapes2D {
    const INLINE: bool = ShapeTables::INLINE;
}

impl Data for Shapes2D {
    fn encode(&self, w: &mut Writer) {
        self.0.encode(w);
    }

    fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
        let at = r.position();
        let tables = ShapeTables::decode(r)?;
        Self::validate(&tables.polygons, &tables.chains).map_err(|error| {
            let StepError::Invalid(what) = error else {
                unreachable!("shape sealing only checks validity")
            };
            DecodeError::Invalid { at, what }
        })?;
        Ok(Self(tables))
    }

    fn shape() -> exact_game_data::Shape {
        ShapeTables::shape()
    }

    fn about() -> About {
        ShapeTables::about()
    }
}

impl Shapes2D {
    /// Polygon vertices are counterclockwise. Each left-facing chain includes a ghost at both ends.
    /// Shape references select a polygon (kind 1) or chain (kind 2) by its ordinal in that list.
    pub fn seal(polygons: Vec<Vec<V>>, chains: Vec<Vec<V>>) -> Result<Self, StepError> {
        Self::validate(&polygons, &chains)?;
        Ok(Self(ShapeTables {
            polygons: Shared::new(polygons),
            chains: Shared::new(chains),
        }))
    }

    fn validate(polygons: &[Vec<V>], chains: &[Vec<V>]) -> Result<(), StepError> {
        for (chain, records) in [(false, polygons), (true, chains)] {
            for v in records {
                v.iter().try_for_each(|&p| check_vec2(p).map(drop))?;
                let enough = v.len() >= if chain { 4 } else { 3 };
                let distinct = v.windows(2).all(|p| p[0] != p[1]);
                valid(enough && distinct, "shape vertices")?;
                if chain {
                    continue;
                }
                for (i, &a) in v.iter().enumerate() {
                    let j = (i + 1) % v.len();
                    let edge = v[j] - a;
                    let mut others = v.iter().cycle().skip(j + 1).take(v.len() - 2);
                    valid(others.all(|&p| cross(edge, p - a) > 0.), "convex winding")?;
                }
            }
        }
        Ok(())
    }
}
#[derive(Clone, Default)]
pub(crate) struct Geometry {
    inline: [V; 4],
    sealed: Option<Box<[V]>>,
    count: usize,
    chain: bool,
    radius: f32,
    axis: Option<V>,
}
impl Geometry {
    fn vertices(&self) -> &[V] {
        self.sealed.as_deref().unwrap_or(&self.inline[..self.count])
    }
    fn vertices_mut(&mut self) -> &mut [V] {
        self.sealed
            .as_deref_mut()
            .unwrap_or(&mut self.inline[..self.count])
    }
    pub fn read(
        c: Option<Collider>,
        w: &World,
        e: Entity,
        tables: &mut Option<Shapes2D>,
    ) -> Result<Self, StepError> {
        use Shape::*;
        let mut shape = Self::default();
        let Some(c) = c else { return Ok(shape) };
        if let Some(r) = w.get::<ShapeRef>(e) {
            let table = tables.get_or_insert_with(|| w.resource::<Shapes2D>().clone());
            shape.chain = r.table_kind == 2;
            let tables = [&table.0.polygons, &table.0.chains];
            let points = r
                .table_kind
                .checked_sub(1)
                .and_then(|k| tables.get(k as usize))
                .and_then(|t| t.get(r.ordinal as usize))
                .ok_or(StepError::Invalid("shape reference"))?;
            shape.sealed = Some(points.as_slice().into());
        } else if let Box { half } = c.shape {
            let (x, y) = (half.x, half.y);
            valid(x > 0. && y > 0., "primitive")?;
            shape.inline = [V::new(-x, -y), V::new(x, -y), V::new(x, y), V::new(-x, y)];
            shape.axis = Some(V::X);
            shape.count = 4;
        } else {
            let (r, h) = match c.shape {
                Sphere { radius } => (radius, 0.),
                Capsule {
                    radius,
                    half_height: h,
                } => (radius, h),
                _ => return Err(StepError::Invalid("primitive")),
            };
            valid(check_finite(r)? > 0. && check_finite(h)? >= 0., "primitive")?;
            shape.radius = r;
            shape.inline[0].y = -h;
            shape.inline[1].y = h;
            shape.count = 1 + usize::from(h > 0.);
        }
        for p in shape.vertices_mut() {
            *p = check_vec2(*p + xy(c.offset))?;
        }
        Ok(shape)
    }
    pub fn placed(&self, b: &Body) -> Self {
        let mut out = self.clone();
        self.place(b, &mut out);
        out
    }
    pub fn place(&self, b: &Body, out: &mut Self) {
        let origin = b.origin();
        for (dst, &v) in out.vertices_mut().iter_mut().zip(self.vertices()) {
            *dst = origin + rotate(b.rot, v);
        }
        out.axis = self.axis.map(|_| b.rot);
    }
    pub fn len(&self) -> usize {
        let n = self.vertices().len();
        if self.chain {
            return n - 3;
        }
        usize::from(n > 0)
    }
    pub fn part(&self, i: usize) -> Hull<'_> {
        let v = self.vertices();
        let (v, ghosts) = if self.chain {
            (&v[i + 1..i + 3], Some([v[i], v[i + 3]]))
        } else {
            (v, None)
        };
        Hull {
            v,
            ghosts,
            radius: self.radius,
            axis: self.axis,
        }
    }
    pub fn bounds(&self, margin: f32) -> exact_game_spatial::Aabb {
        bounds(self.vertices(), self.radius + margin)
    }
    pub fn reach(&self, centre: V) -> f32 {
        self.vertices()
            .iter()
            .map(|&p| (p - centre).length() + self.radius)
            .fold(0., f32::max)
    }
}
pub(crate) struct Hull<'a> {
    v: &'a [V],
    radius: f32,
    ghosts: Option<[V; 2]>,
    axis: Option<V>,
}
impl Hull<'_> {
    fn edge(&self, i: usize) -> V {
        self.v[(i + 1) % self.v.len()] - self.v[i]
    }
    fn support(&self, n: V) -> usize {
        (0..self.v.len())
            .rev()
            .max_by(|&i, &j| norm_zero(self.v[i].dot(n)).total_cmp(&norm_zero(self.v[j].dot(n))))
            .unwrap()
    }
    fn side(&self, n: V) -> [usize; 2] {
        if let Some(axis) = self.axis {
            let local = unrotate(axis, n);
            let face = if local.x.abs() > local.y.abs() {
                1 + 2 * usize::from(local.x < 0.)
            } else {
                2 * usize::from(local.y > 0.)
            };
            return [face, (face + 1) % 4];
        }
        let i = self.support(n);
        let prev = (i + self.v.len() - 1) % self.v.len();
        let next = (i + 1) % self.v.len();
        let score = |j: usize| (self.v[j] - self.v[i]).normalize_or_zero().dot(n);
        let j = [next, prev][usize::from(score(prev) >= score(next))];
        [i, j]
    }
}
#[derive(Clone, Copy, Default)]
pub(crate) struct Witness {
    pub a: V,
    pub b: V,
    pub feature: [u32; 2],
}
#[derive(Default, Clone)]
pub(crate) struct Patch {
    pub n: V,
    pub points: [Witness; 2],
    pub count: usize,
}
impl Patch {
    pub fn nearest(&self) -> Option<(f32, Witness)> {
        self.points[..self.count]
            .iter()
            .map(|p| ((p.b - p.a).dot(self.n), *p))
            .min_by(|a, b| norm_zero(a.0).total_cmp(&norm_zero(b.0)))
    }
}
fn closest(p: V, a: V, b: V) -> V {
    let d = b - a;
    if d == V::ZERO {
        return a;
    }
    a + d * ((p - a).dot(d) / d.length_squared()).clamp(0., 1.)
}
pub(crate) fn patch(a: &Hull, b: &Hull, last: V) -> Patch {
    let mut n = if last == V::ZERO { V::X } else { last };
    let mut gap = f32::NEG_INFINITY;
    let mut select = |unit, separation| {
        if separation > gap {
            gap = separation;
            n = unit;
        }
    };
    if let (Some(x), Some(y)) = (a.axis, b.axis) {
        let [ex, ey] = [a, b].map(|s| [(s.v[1] - s.v[0]) * 0.5, (s.v[3] - s.v[0]) * 0.5]);
        let delta = (b.v[0] - a.v[0]) + (ey[0] - ex[0]) + (ey[1] - ex[1]);
        for axis in [-tangent_2d(x), x, tangent_2d(y), -y] {
            let d = axis.dot(delta);
            let radius = |e: [V; 2]| axis.dot(e[0]).abs() + axis.dot(e[1]).abs();
            let normal = if d >= 0. { axis } else { -axis };
            select(normal, d.abs() - radius(ex) - radius(ey));
        }
    } else {
        for (s, o, sign) in [(a, b, 1.), (b, a, -1.)] {
            for i in 0..s.v.len() {
                let normal = -tangent_2d(s.edge(i)).normalize_or_zero();
                if normal != V::ZERO {
                    select(normal * sign, normal.dot(o.v[o.support(-normal)] - s.v[i]));
                }
            }
            if a.radius + b.radius > 0. {
                for &v in s.v {
                    for i in 0..o.v.len() {
                        let point = closest(v, o.v[i], o.v[(i + 1) % o.v.len()]);
                        let axis = (point - v).normalize_or_zero() * sign;
                        if axis != V::ZERO {
                            select(axis, axis.dot(b.v[b.support(-axis)] - a.v[a.support(axis)]));
                        }
                    }
                }
            }
        }
        for (s, o, sign) in [(a, b, 1.), (b, a, -1.)] {
            if let Some([prev, next]) = s.ghosts {
                let front = tangent_2d(s.edge(0)).normalize_or_zero();
                let centre = o.v.iter().copied().fold(V::ZERO, |p, q| p + q) / o.v.len() as f32;
                let d = s.edge(0);
                let u = (centre - s.v[0]).dot(d) / d.length_squared();
                if front.dot(centre - s.v[0]) < 0.
                    || (u < 0. && (centre - s.v[0]).dot(s.v[0] - prev) < 0.)
                    || (u > 1. && (centre - s.v[1]).dot(next - s.v[1]) > 0.)
                {
                    return Patch::default();
                }
                n = front * sign;
            }
        }
    }
    let t = tangent_2d(n);
    let side = |s: &Hull, dir: V| {
        let [mut i, mut j] = s.side(dir);
        if s.radius > 0. && (s.v[j] - s.v[i]).dot(dir).abs() > 1e-6 {
            j = i;
        }
        if s.v[i].dot(t) > s.v[j].dot(t) {
            std::mem::swap(&mut i, &mut j);
        }
        (i, j, s.v[i].dot(t), s.v[j].dot(t))
    };
    let sa = side(a, n);
    let sb = side(b, -n);
    let lo = norm_zero(sa.2.max(sb.2));
    let hi = norm_zero(sa.3.min(sb.3));
    let endpoint = |x, end| {
        let sample = |s: &Hull, (i, j, l, h), dir: V| {
            let p = if x <= l || h == l {
                s.v[i]
            } else if x >= h {
                s.v[j]
            } else {
                s.v[i] + (s.v[j] - s.v[i]) * ((x - l) / (h - l))
            };
            // Each clipped edge interval has a low and a high tangent endpoint.
            let edge = if (i + 1) % s.v.len() == j { i } else { j };
            let id = if i == j {
                i as u32
            } else {
                0x8000_0000 | ((edge as u32) * 2) | end
            };
            (p + dir * s.radius, id)
        };
        let (pa, fa) = sample(a, sa, n);
        let (pb, fb) = sample(b, sb, -n);
        Witness {
            a: pa,
            b: pb,
            feature: [fa, fb],
        }
    };
    let mut points = [endpoint(lo, 0), Witness::default()];
    if hi > lo {
        points[1] = endpoint(hi, 1);
    }
    Patch {
        n,
        points,
        count: 1 + usize::from(hi > lo),
    }
}
