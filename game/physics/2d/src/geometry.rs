use super::*;
use exact_game_collide::Collider;
#[path = "query_shapes.rs"]
pub(super) mod query_shapes;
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
    inner_radius: f32,
    count: usize,
    pub(super) chain: bool,
    interior_ends: [bool; 2],
    radius: f32,
    axis: Option<V>,
}
impl Geometry {
    #[cfg(physics_profile)]
    pub(crate) fn profile_shape(&self) -> usize {
        match (
            self.chain,
            self.axis.is_some(),
            self.radius > 0.,
            self.count,
        ) {
            (true, _, _, _) => 4,
            (_, true, _, _) => 0,
            (_, _, true, 1) => 1,
            (_, _, true, _) => 2,
            _ => 3,
        }
    }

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
        let Some(c) = c else {
            return Ok(Self::default());
        };
        let reference = w.get::<ShapeRef>(e).map(|row| *row);
        if reference.is_some() && tables.is_none() {
            *tables = w.try_resource::<Shapes2D>().map(|table| table.clone());
        }
        Self::from_shape(c, reference, tables.as_ref())
    }

    pub(super) fn from_shape(
        c: Collider,
        reference: Option<ShapeRef>,
        table: Option<&Shapes2D>,
    ) -> Result<Self, StepError> {
        use exact_game_collide::Shape::*;
        let mut shape = Self::default();
        if let Some(r) = reference {
            let table = table.ok_or(StepError::Invalid("shape reference"))?;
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
        let v = shape.vertices();
        shape.inner_radius = if shape.chain {
            0.
        } else if v.len() <= 2 {
            shape.radius
        } else {
            let centre = mean(v);
            (0..v.len())
                .map(|i| {
                    let edge = v[(i + 1) % v.len()] - v[i];
                    cross(edge, centre - v[i]).abs() / edge.length()
                })
                .fold(f32::INFINITY, f32::min)
        };
        for p in shape.vertices_mut() {
            *p = check_vec2(*p + xy(c.offset))?;
        }
        Ok(shape)
    }
    pub fn attach(&mut self, local: Pose) {
        let turn = basis(orthonormal(local.rotation));
        for p in self.vertices_mut() {
            *p = xy(local.translation) + rotate(turn, *p);
        }
        self.axis = self.axis.map(|axis| rotate(turn, axis));
    }
    pub fn placed(&self, b: &Body) -> Self {
        let mut out = self.clone();
        self.place(b, &mut out);
        out
    }
    /// Part `i` placed by `b` about a nearby `origin`, keeping its own
    /// extent where the placement's coordinates are coarse (LLP 1188 D4): a
    /// chain segment with its two ghosts, or the whole of any other shape;
    /// with the part's index in the result.
    #[inline(never)]
    pub fn placed_about(&self, b: &Body, i: usize, origin: V) -> (Self, usize) {
        let (mut out, from, part) = if self.chain {
            let window = Self {
                count: 4,
                chain: true,
                interior_ends: [
                    i != 0 || self.interior_ends[0],
                    i + 1 != self.len() || self.interior_ends[1],
                ],
                ..Self::default()
            };
            (window, i, 0)
        } else {
            (self.clone(), 0, i)
        };
        let at = b.origin() - origin;
        for (dst, &v) in out.vertices_mut().iter_mut().zip(&self.vertices()[from..]) {
            *dst = at + rotate(b.rot, v);
        }
        out.axis = self.axis.map(|axis| rotate(b.rot, axis));
        (out, part)
    }
    /// Part `i` alone, placed by `b`: a chain segment with its two ghosts, or
    /// the whole of any other shape; with the part's index in the result and
    /// how many vertices were transformed.
    pub fn placed_part(&self, b: &Body, i: usize) -> (Self, usize, usize) {
        let (g, part) = self.placed_about(b, i, V::ZERO);
        let count = g.vertices().len();
        (g, part, count)
    }
    /// The whole shape placed: how a search placed a chain before it placed
    /// one segment.
    #[cfg(test)]
    pub fn placed_whole(&self, b: &Body, i: usize) -> (Self, usize, usize) {
        (self.placed(b), i, self.vertices().len())
    }
    pub fn place(&self, b: &Body, out: &mut Self) {
        let origin = b.origin();
        for (dst, &v) in out.vertices_mut().iter_mut().zip(self.vertices()) {
            *dst = origin + rotate(b.rot, v);
        }
        out.axis = self.axis.map(|axis| rotate(b.rot, axis));
    }
    /// Area, centroid and central polar moment at unit density, in binary32,
    /// in the frame of the vertices.
    /// The area moments with every length multiplied by `scale`, a power of
    /// two, so a tiny or huge shape's products stay representable.
    pub fn moment(&self, scale: f32) -> Option<assembly::Moment> {
        use assembly::Moment;
        let vertices = self.vertices();
        let &origin = vertices.first().filter(|_| !self.chain)?;
        let origin = origin * scale;
        if self.radius > 0. {
            let end = *vertices.last()? * scale;
            let length = (end - origin).length();
            let r = self.radius * scale;
            let disk = std::f32::consts::PI * r * r;
            let rect = 2. * r * length;
            return Some(Moment {
                area: disk + rect,
                centre: (origin + end) * 0.5,
                inertia: disk * (0.5 * r * r + 0.25 * length * length)
                    + rect * (length * length + 4. * r * r) / 12.
                    + (4. / 3.) * length * r * r * r,
            });
        }
        let (mut twice, mut centre, mut inertia) = (0f32, V::ZERO, 0f32);
        for (&a, &b) in vertices.iter().zip(vertices.iter().cycle().skip(1)) {
            let (p, q) = (a * scale - origin, b * scale - origin);
            let weight = p.x * q.y - p.y * q.x;
            twice += weight;
            centre = V::new(
                centre.x + weight * (p.x + q.x),
                centre.y + weight * (p.y + q.y),
            );
            inertia += weight * (p.dot(p) + p.dot(q) + q.dot(q));
        }
        if twice <= 0. {
            return None;
        }
        let centre = V::new(centre.x / (3. * twice), centre.y / (3. * twice));
        let area = 0.5 * twice;
        Some(Moment {
            area,
            centre: origin + centre,
            inertia: inertia / 12. - area * centre.dot(centre),
        })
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
            exposed: [
                i == 0 && !self.interior_ends[0],
                i + 1 == self.len() && !self.interior_ends[1],
            ],
            radius: self.radius,
            axis: self.axis,
        }
    }
    pub fn bounds(&self, margin: f32) -> exact_game_spatial::Aabb {
        bounds(self.vertices(), self.radius + margin)
    }
    pub fn disc_radius(&self) -> f32 {
        if self.vertices().len() == 1 {
            self.radius
        } else {
            0.
        }
    }
    /// No penetration allowance for a part too thin to contain a disc of
    /// the slop's radius. The mean of a convex polygon's vertices is inside.
    pub fn solid_radius(&self) -> f32 {
        if self.chain || self.len() == 0 {
            f32::INFINITY
        } else {
            self.inner_radius
        }
    }
    pub fn sweep_slop(&self, slop: f32) -> f32 {
        self.inner_radius.min(slop)
    }

    pub fn reach(&self, centre: V) -> f32 {
        self.turn(centre) + self.radius
    }
    pub fn part_turn(&self, i: usize, centre: V) -> f32 {
        self.part(i)
            .v
            .iter()
            .map(|&p| (p - centre).length())
            .fold(0., f32::max)
    }
    pub fn turn(&self, centre: V) -> f32 {
        self.vertices()
            .iter()
            .map(|&p| (p - centre).length())
            .fold(0., f32::max)
    }
}
#[derive(Clone, Copy)]
pub(crate) struct Hull<'a> {
    v: &'a [V],
    radius: f32,
    ghosts: Option<[V; 2]>,
    exposed: [bool; 2],
    axis: Option<V>,
}
impl Proxy {
    pub(crate) fn support_plane(&self, part: usize, body: &Body, origin: Vec3, n: V) -> f64 {
        self.authored_support(part, body, origin, space(n).into())
    }
    pub(crate) fn authored_support(
        &self,
        part: usize,
        body: &Body,
        origin: Vec3,
        n: wide::Point,
    ) -> f64 {
        let axis = wide::SupportAxis::new(body.pose, origin, n).through(self.inputs.relative);
        let hull = self.source.as_deref().unwrap_or(&self.parts).part(part);
        let [x, y, _] = axis.direction.0;
        let core = hull
            .v
            .iter()
            .map(|p| f64::from(p.x) * x + f64::from(p.y) * y)
            .fold(f64::INFINITY, f64::min);
        axis.offset + core - axis.length * f64::from(hull.radius)
    }
}
#[inline(never)]
fn mean(vertices: &[V]) -> V {
    vertices.iter().copied().fold(V::ZERO, |a, b| a + b) / vertices.len() as f32
}
impl Hull<'_> {
    /// Whether this part is a chain segment, a surface rather than a solid.
    pub(crate) fn bounds(&self, slop: f32) -> exact_game_spatial::Aabb {
        bounds(self.v, self.radius + slop)
    }
    pub(crate) fn is_segment(&self) -> bool {
        self.ghosts.is_some()
    }
    pub(crate) fn lowest(&self, n: V, origin: V) -> f32 {
        (self.v[self.support(-n)] - origin).dot(n) - self.radius
    }

    pub(crate) fn separating_axis(&self, other: &Self, first: V) -> V {
        let gap = |n: V| self.lowest(-n, V::ZERO) + other.lowest(n, V::ZERO);
        let mut best = (first, gap(first));
        let mut axis = |n: V| {
            let n = n.normalize_or_zero();
            if n != V::ZERO && gap(n) > best.1 {
                best = (n, gap(n));
            }
        };
        for (a, b, sign) in [(self, other, 1.), (other, self, -1.)] {
            for i in 0..a.v.len() {
                axis(tangent_2d(a.edge(i)) * sign);
                for &v in b.v {
                    axis((v - closest(v, a.v[i], a.v[(i + 1) % a.v.len()])) * sign);
                }
            }
        }
        best.0
    }
    pub(crate) fn face_height(&self, other: &Self) -> f32 {
        let centre = mean(other.v);
        self.front().unwrap().dot(centre - self.v[0])
    }
    pub(crate) fn covers(&self, other: &Self) -> bool {
        let edge = self.edge(0).normalize_or_zero();
        other.lowest(edge, self.v[1]) <= 0. && other.lowest(-edge, self.v[0]) <= 0.
    }
    pub(crate) fn front(&self) -> Option<V> {
        self.ghosts
            .map(|_| tangent_2d(self.edge(0)).normalize_or_zero())
    }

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
    /// Each side's point on its core and the rounding radius out to `a`
    /// or `b`, unrounded by the placement's coordinates.
    pub core: [V; 2],
    pub reach: [V; 2],
}
#[derive(Default, Clone)]
pub(crate) struct Patch {
    pub n: V,
    pub points: [Witness; 2],
    pub count: usize,
    pub lower_bound: Option<f32>,
}
impl Patch {
    #[inline]
    pub fn nearest(&self) -> Option<(f32, Witness)> {
        self.points[..self.count]
            .iter()
            .map(|p| ((p.b - p.a).dot(self.n), p))
            .min_by(|a, b| norm_zero(a.0).total_cmp(&norm_zero(b.0)))
            .map(|(gap, point)| (gap, *point))
    }
}
fn closest(p: V, a: V, b: V) -> V {
    let d = b - a;
    if d == V::ZERO {
        return a;
    }
    a + d * ((p - a).dot(d) / d.length_squared()).clamp(0., 1.)
}
#[cfg_attr(target_arch = "wasm32", inline)]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn box_side(s: &Hull, axis: V, dir: V, t: V) -> (usize, usize, f32, f32) {
    let local = unrotate(axis, dir);
    let face = if local.x.abs() > local.y.abs() {
        1 + 2 * usize::from(local.x < 0.)
    } else {
        2 * usize::from(local.y > 0.)
    };
    let mut i = face;
    let mut j = (face + 1) & 3;
    if s.v[i].dot(t) > s.v[j].dot(t) {
        std::mem::swap(&mut i, &mut j);
    }
    (i, j, s.v[i].dot(t), s.v[j].dot(t))
}

#[cfg_attr(target_arch = "wasm32", inline)]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn sample_box_end(
    s: &Hull,
    (i, j, l, h): (usize, usize, f32, f32),
    dir: V,
    x: f32,
    end: u32,
) -> (V, V, u32) {
    let p = if x <= l || h == l {
        s.v[i]
    } else if x >= h {
        s.v[j]
    } else {
        s.v[i] + (s.v[j] - s.v[i]) * ((x - l) / (h - l))
    };
    let edge = if ((i + 1) & 3) == j { i } else { j };
    let id = 0x8000_0000 | ((edge as u32) * 2) | end;
    (p, dir * s.radius, id)
}

fn patch_box_box(a: &Hull, b: &Hull, ax: V, bx: V, last: V) -> Patch {
    let mut n = if last == V::ZERO { V::X } else { last };
    let mut gap = f32::NEG_INFINITY;
    let mut select = |unit, separation| {
        if separation > gap {
            gap = separation;
            n = unit;
        }
    };
    let av = [a.v[0], a.v[1], a.v[2], a.v[3]];
    let bv = [b.v[0], b.v[1], b.v[2], b.v[3]];
    let ex = [(av[1] - av[0]) * 0.5, (av[3] - av[0]) * 0.5];
    let ey = [(bv[1] - bv[0]) * 0.5, (bv[3] - bv[0]) * 0.5];
    let delta = (bv[0] - av[0]) + (ey[0] - ex[0]) + (ey[1] - ex[1]);
    for axis in [-tangent_2d(ax), ax, tangent_2d(bx), -bx] {
        let d = axis.dot(delta);
        let ra = axis.dot(ex[0]).abs() + axis.dot(ex[1]).abs();
        let rb = axis.dot(ey[0]).abs() + axis.dot(ey[1]).abs();
        let normal = if d >= 0. { axis } else { -axis };
        select(normal, d.abs() - ra - rb);
    }
    let t = tangent_2d(n);
    let sa = box_side(a, ax, n, t);
    let sb = box_side(b, bx, -n, t);
    let lo = norm_zero(sa.2.max(sb.2));
    let hi = norm_zero(sa.3.min(sb.3));
    let mut points = [Witness::default(); 2];
    let (ca0, ra0, fa0) = sample_box_end(a, sa, n, lo, 0);
    let (cb0, rb0, fb0) = sample_box_end(b, sb, -n, lo, 0);
    points[0] = Witness {
        a: ca0 + ra0,
        b: cb0 + rb0,
        feature: [fa0, fb0],
        core: [ca0, cb0],
        reach: [ra0, rb0],
    };
    let two = hi > lo;
    if two {
        let (ca1, ra1, fa1) = sample_box_end(a, sa, n, hi, 1);
        let (cb1, rb1, fb1) = sample_box_end(b, sb, -n, hi, 1);
        points[1] = Witness {
            a: ca1 + ra1,
            b: cb1 + rb1,
            feature: [fa1, fb1],
            core: [ca1, cb1],
            reach: [ra1, rb1],
        };
    }
    Patch {
        n,
        points,
        count: 1 + usize::from(two),
        lower_bound: None,
    }
}

pub(crate) fn patch(a: &Hull, b: &Hull, last: V) -> Patch {
    if let (Some(x), Some(y)) = (a.axis, b.axis) {
        return patch_box_box(a, b, x, y, last);
    }
    patch_general(a, b, last)
}

#[inline(never)]
fn patch_general(a: &Hull, b: &Hull, last: V) -> Patch {
    let mut n = if last == V::ZERO { V::X } else { last };
    let mut gap = f32::NEG_INFINITY;
    let mut select = |unit, separation| {
        if separation > gap {
            gap = separation;
            n = unit;
        }
    };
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
            let centre = mean(o.v);
            let d = s.edge(0);
            let u = (centre - s.v[0]).dot(d) / d.length_squared();
            if front.dot(centre - s.v[0]) < 0. && !(last.dot(front * sign) > 0. && s.covers(o))
                || (u < 0. && (centre - s.v[0]).dot(s.v[0] - prev) < 0.)
                || (u > 1. && (centre - s.v[1]).dot(next - s.v[1]) > 0.)
            {
                return Patch::default();
            }
            n = front * sign;
        }
    }
    let mut parallel_capsules = false;
    if a.radius > 0. && b.radius > 0. && a.v.len() == 2 && b.v.len() == 2 {
        let da = a.edge(0).normalize_or_zero();
        let db = b.edge(0).normalize_or_zero();
        if cross(da, db).abs() <= 0.01 {
            let t = (da + db * da.dot(db).signum()).normalize_or_zero();
            let [a0, a1] = [a.v[0].dot(t), a.v[1].dot(t)];
            let [b0, b1] = [b.v[0].dot(t), b.v[1].dot(t)];
            if a0.min(a1).max(b0.min(b1)) < a0.max(a1).min(b0.max(b1)) {
                let normal = tangent_2d(t);
                n = normal * normal.dot(n).signum();
                parallel_capsules = true;
            }
        }
    }
    let t = tangent_2d(n);
    // A capsule tilted from the other side by at most 30 degrees (its farther
    // end within half its core's length) keeps a point at each end, so the
    // farther end has its own point before it lands.
    let side = |s: &Hull, dir: V| {
        let [mut i, mut j] = s.side(dir);
        let core = s.v[j] - s.v[i];
        if !parallel_capsules && s.radius > 0. && core.dot(dir).abs() > 0.5 * core.length() {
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
            (p, dir * s.radius, id)
        };
        let (ca, ra, fa) = sample(a, sa, n);
        let (cb, rb, fb) = sample(b, sb, -n);
        Witness {
            a: ca + ra,
            b: cb + rb,
            feature: [fa, fb],
            core: [ca, cb],
            reach: [ra, rb],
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
        lower_bound: None,
    }
}

pub(crate) fn sweep_patch(a: &Hull, b: &Hull, last: V) -> Patch {
    let p = patch(a, b, last);
    for (segment, other, sign) in [(a, b, 1.), (b, a, -1.)] {
        if segment.ghosts.is_none() {
            continue;
        }
        let edge = segment.edge(0).normalize_or_zero();
        let front = tangent_2d(edge);
        let centre = mean(other.v);
        if -other.lowest(-front, segment.v[0]) < 0. && last.dot(front * sign) <= 0. {
            return p;
        }
        // The first and last actual endpoints remain finite. A ghost supplies
        // the adjoining direction; it contributes no collision geometry.
        let along = (centre - segment.v[0]).dot(edge);
        let length = (segment.v[1] - segment.v[0]).dot(edge);
        if (along < 0. && segment.exposed[0]) || (along > length && segment.exposed[1]) {
            let segment = Hull {
                ghosts: None,
                ..*segment
            };
            let closed = if sign > 0. {
                patch(&segment, other, V::ZERO)
            } else {
                patch(other, &segment, V::ZERO)
            };
            if closed.n.dot(front * sign) >= 0. {
                return closed;
            }
        }
        let gap =
            |n: V| n.dot(other.v[other.support(-n)] - segment.v[segment.support(n)]) - other.radius;
        let mut separation = (front, gap(front));
        // Beside an end the gap is measured toward that end vertex too.
        let toward = |end: V| {
            let n = other.v.len();
            let q = (0..n)
                .map(|i| closest(end, other.v[i], other.v[(i + 1) % n]))
                .min_by(|p, q| {
                    norm_zero((*p - end).length_squared())
                        .total_cmp(&norm_zero((*q - end).length_squared()))
                })
                .unwrap_or(end);
            (q - end).normalize_or_zero()
        };
        let ends = [toward(segment.v[0]), toward(segment.v[1])];
        for (i, axis) in [edge, -edge, ends[0], ends[1]].into_iter().enumerate() {
            if axis == V::ZERO || i >= 2 && axis.dot(front) < 0. {
                continue;
            }
            let sigma = gap(axis);
            if sigma > separation.1 {
                separation = (axis, sigma);
            }
        }
        for i in 0..other.v.len() {
            let n = tangent_2d(other.edge(i)).normalize_or_zero();
            if n.dot(front) > 0. && gap(n) > separation.1 {
                separation = (n, gap(n));
            }
        }
        if p.count != 0 && (separation.0 == front || separation.1 <= 0.) {
            return p;
        }
        return Patch {
            n: separation.0 * sign,
            lower_bound: Some(separation.1),
            ..p
        };
    }
    p
}

#[cfg(physics_sweep_progress)]
#[path = "../tests/unit/progress_shapes.rs"]
mod progress_shapes;

impl Geometry {
    pub(super) fn source_material(
        m: exact_game_physics_sources::MaterialShape,
    ) -> Result<Self, StepError> {
        use exact_game_physics_sources::MaterialShape;
        match m {
            MaterialShape::Box(b) => {
                let mut c = exact_game_collide::Collider::new(exact_game_collide::Shape::Box {
                    half: (b.max - b.min) * 0.5,
                });
                c.offset = (b.min + b.max) * 0.5;
                Self::from_shape(c, None, None)
            }
            MaterialShape::Line(v) => {
                let mut g = Self {
                    count: 2,
                    inner_radius: f32::INFINITY,
                    ..Default::default()
                };
                g.inline[..2].copy_from_slice(&v.map(vec2));
                Ok(g)
            }
            MaterialShape::Facet(_) => {
                Err(StepError::Invalid("spatial terrain in planar material"))
            }
        }
    }
    pub(super) fn source_segment(s: exact_game_physics_sources::rigid::Segment) -> Self {
        let [a, b] = s.ends.map(vec2);
        let [prev, next] = s.ghosts.map(|g| g.map(vec2));
        Self {
            inline: [prev.unwrap_or(a), a, b, next.unwrap_or(b)],
            count: 4,
            chain: true,
            interior_ends: s.corners.map(|f| !f.exposed),
            ..Self::default()
        }
    }
}

/// A source endpoint keeps the closed segment's normal only inside the
/// outward region bounded by its two incident directions.
pub(crate) fn obstacle(a: &Hull, b: &Hull, last: V, end: usize, swept: bool) -> Patch {
    let mut patch = obstacle_patch(a, b, last, end, swept);
    let segment = [a, b][end];
    // Ordinary clipped edges name their low and high witnesses. At an exposed
    // segment endpoint the saved name belongs to the terrain vertex.
    for point in &mut patch.points[..patch.count] {
        if let Some(i) = (0..2).find(|&i| segment.exposed[i] && point.core[end] == segment.v[i]) {
            point.feature[end] = i as u32;
        }
    }
    patch
}
fn obstacle_patch(a: &Hull, b: &Hull, last: V, end: usize, swept: bool) -> Patch {
    let (s, o, sign) = if end == 0 { (a, b, 1.) } else { (b, a, -1.) };
    let d = s.edge(0).normalize_or_zero();
    let front = tangent_2d(d);
    let centre = mean(o.v);
    if front.dot(centre - s.v[0]) < 0. && last.dot(front * sign) <= 0. {
        return Patch::default();
    }
    let along = (centre - s.v[0]).dot(d);
    let i = usize::from(along > 0.);
    if (along < 0. || along > (s.v[1] - s.v[0]).dot(d)) && s.exposed[i] {
        let raw = Hull { ghosts: None, ..*s };
        let closed = if end == 0 {
            patch(&raw, o, V::ZERO)
        } else {
            patch(o, &raw, V::ZERO)
        };
        let dir = closed.n * sign;
        let ghost = s.ghosts.unwrap()[i] - s.v[i];
        let cuts = [
            -front,
            ghost.normalize_or_zero(),
            (s.v[1 - i] - s.v[i]).normalize_or_zero(),
        ];
        let fits = |n: V| cuts.iter().all(|c| n.dot(*c) <= 2e-6);
        if fits(dir) {
            return closed;
        }
        // Outside a corner's cone, its nearest allowed direction is the
        // perpendicular of an incident edge or the boundary of its front.
        // Only an actual finite encounter can produce a clamped witness.
        if let Some((gap, mut w)) = closed.nearest() {
            if gap <= 0. && dir.dot(front) >= 0. {
                let mut best = 0.;
                let mut normal = V::ZERO;
                for line in cuts {
                    let t = tangent_2d(line);
                    for n in [t, -t] {
                        let score = dir.dot(n);
                        if score > best && fits(n) {
                            normal = n;
                            best = score;
                        }
                    }
                }
                if best > 0. {
                    w.core[end] = s.v[i];
                    w.feature[end] = i as u32;
                    w.reach[1 - end] = -normal * o.radius;
                    w.a = w.core[0] + w.reach[0];
                    w.b = w.core[1] + w.reach[1];
                    return Patch {
                        n: normal * sign,
                        points: [w, Witness::default()],
                        count: 1,
                        lower_bound: None,
                    };
                }
            }
        }
    }
    if swept {
        sweep_patch(a, b, last)
    } else {
        patch(a, b, last)
    }
}
