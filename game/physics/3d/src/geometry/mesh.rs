use super::*;
use exact_game_physics_core::query::geometry::Point;

const END: u32 = u32::MAX;
#[derive(Clone, Copy, Debug, PartialEq)]
struct Node {
    lo: V,
    hi: V,
    end: u32,
    triangle: u32,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TriMesh3D {
    pub(super) vertices: Vec<V>,
    pub(super) triangles: Vec<[u32; 3]>,
    normals: Vec<V>,
    neighbors: Vec<[u32; 3]>,
    incident: Vec<Vec<u32>>,
    pub(super) clusters: Vec<u32>,
    representatives: Vec<u32>,
    /// For each triangle, the features shared only with triangles of its own
    /// cluster: bit `j` its vertex `j`, bit `3 + j` its edge `j`. A body
    /// meets such a feature as it meets the faces around it.
    interior: Vec<u8>,
    /// Each cluster's least and greatest vertex projection on its normal.
    spans: Vec<[f32; 2]>,
    plane_eps: f32,
    nodes: Vec<Node>,
    pub(super) lo: V,
    pub(super) hi: V,
}
impl Data for TriMesh3D {
    fn shape() -> exact_game_data::Shape {
        super::shape_record::<Vec<[u32; 3]>>("exact.physics.tri_mesh_3d", "triangles")
    }
    fn encode(&self, w: &mut exact_game_data::Writer) {
        self.vertices.encode(w);
        self.triangles.encode(w);
    }
    fn decode(r: &mut exact_game_data::Reader) -> Result<Self, exact_game_data::DecodeError> {
        let at = r.position();
        Self::seal(Vec::decode(r)?, Vec::decode(r)?).map_err(|_| {
            exact_game_data::DecodeError::Invalid {
                at,
                what: "invalid sealed topology",
            }
        })
    }
}
/// TwoSum retains the rounding residuals of up to N terms, even after cancellation.
fn expanded_sum<const N: usize>(terms: impl Iterator<Item = f64>) -> f64 {
    let mut expansion = [0.; N];
    let mut used = 0;
    for mut sum in terms {
        let mut write = 0;
        for read in 0..used {
            let part = expansion[read];
            let next = part + sum;
            let v = next - part;
            let residual = (part - (next - v)) + (sum - v);
            if residual != 0. {
                expansion[write] = residual;
                write += 1;
            }
            sum = next;
        }
        expansion[write] = sum;
        used = write + 1;
    }
    expansion[..used].iter().sum()
}

/// The six products of stored vertex coordinates are exact in binary64.
fn oriented_area(vertices: [[f32; 3]; 3], j: usize, k: usize) -> f64 {
    let product = |a: usize, b: usize| f64::from(vertices[a][j]) * f64::from(vertices[b][k]);
    expanded_sum::<6>(
        [(0, 1), (1, 2), (2, 0)]
            .into_iter()
            .flat_map(|(a, b)| [product(a, b), -product(b, a)]),
    )
}

pub(super) fn unit_normal(points: [[f32; 3]; 3]) -> Result<V, StepError> {
    let area = [(1, 2), (2, 0), (0, 1)].map(|(i, j)| oriented_area(points, i, j));
    let length = area.iter().map(|x| x * x).sum::<f64>().sqrt();
    valid(length > 0. && length.is_finite(), "triangle area")?;
    Ok(vec3(area.map(|v| (v / length) as f32)))
}

impl TriMesh3D {
    /// Front faces use counterclockwise winding. Each edge has at most two incident faces.
    pub fn seal(vertices: Vec<V>, triangles: Vec<[u32; 3]>) -> Result<Self, StepError> {
        valid(!triangles.is_empty(), "empty triangle mesh")?;
        for &v in &vertices {
            check_vec3(v)?;
        }
        let mut normals = Vec::new();
        let mut edges = Vec::new();
        let mut incident = vec![Vec::new(); vertices.len()];
        for (i, &t) in triangles.iter().enumerate() {
            valid(
                t.iter().all(|&v| (v as usize) < vertices.len()),
                "triangle index",
            )?;
            let [a, b, c] = t.map(|j| vertices[j as usize]);
            let vv = [a, b, c].map(|q| [q.x, q.y, q.z]);
            let n = unit_normal(vv)?;
            normals.push(n);
            for j in 0..3 {
                incident[t[j] as usize].push(i as u32);
                let (v, w) = (t[j], t[(j + 1) % 3]);
                edges.push((v.min(w), v.max(w), v < w, i, j));
            }
        }
        sort(&mut edges);
        let mut neighbors = vec![[END; 3]; triangles.len()];
        for group in edges.chunk_by(|a, b| a.0 == b.0 && a.1 == b.1) {
            valid(group.len() < 3, "nonmanifold mesh edge")?;
            if let [a, b] = group {
                valid(a.2 != b.2, "mesh winding")?;
                neighbors[a.3][a.4] = b.3 as u32;
                neighbors[b.3][b.4] = a.3 as u32;
            }
        }
        let bb = bounds(&vertices, 0.);
        let eps = 1e-6 * (bb.max - bb.min).length().max(1.);
        let mut mesh = Self {
            vertices,
            triangles,
            normals,
            neighbors,
            incident,
            clusters: Vec::new(),
            representatives: Vec::new(),
            interior: Vec::new(),
            spans: Vec::new(),
            plane_eps: eps,
            nodes: Vec::new(),
            lo: bb.min,
            hi: bb.max,
        };
        let mut used = vec![false; mesh.triangles.len()];
        let mut cluster = vec![0; mesh.triangles.len()];
        let mut group = Vec::new();
        for i in 0..used.len() {
            if used[i] {
                continue;
            }
            let n = mesh.normals[i];
            let origin = mesh.vertices[mesh.triangles[i][0] as usize];
            group.clear();
            group.push(i as u32);
            used[i] = true;
            let mut j = 0;
            while j < group.len() {
                for k in mesh.neighbors[group[j] as usize] {
                    if k == END || used[k as usize] {
                        continue;
                    }
                    let k = k as usize;
                    if n.dot(mesh.normals[k]) >= 1. - 1e-6
                        && mesh.triangles[k]
                            .iter()
                            .all(|&id| (mesh.vertices[id as usize] - origin).dot(n).abs() <= eps)
                    {
                        used[k] = true;
                        group.push(k as u32);
                    }
                }
                j += 1;
            }
            let mut span = [f32::INFINITY, f32::NEG_INFINITY];
            for &k in &group {
                cluster[k as usize] = mesh.representatives.len() as u32;
                for &v in &mesh.triangles[k as usize] {
                    let d = mesh.vertices[v as usize].dot(n);
                    span = [span[0].min(d), span[1].max(d)];
                }
            }
            mesh.spans.push(span);
            mesh.clusters.push(mesh.nodes.len() as u32);
            mesh.representatives.push(i as u32);
            mesh.build(&mut group);
        }
        mesh.interior = mesh.interior_features(&cluster);
        Ok(mesh)
    }
    /// An edge is interior when its neighbour is in the same cluster; a vertex
    /// when every triangle around it is, and every edge at it has two faces.
    fn interior_features(&self, cluster: &[u32]) -> Vec<u8> {
        let open = |i: usize, v: u32| {
            let t = self.triangles[i];
            (0..3).any(|j| (t[j] == v || t[(j + 1) % 3] == v) && self.neighbors[i][j] == END)
        };
        (0..self.triangles.len())
            .map(|i| {
                let mut bits = 0;
                for j in 0..3 {
                    let k = self.neighbors[i][j];
                    if k != END && cluster[k as usize] == cluster[i] {
                        bits |= 8 << j;
                    }
                    let v = self.triangles[i][j];
                    let around = &self.incident[v as usize];
                    if around
                        .iter()
                        .all(|&k| cluster[k as usize] == cluster[i] && !open(k as usize, v))
                    {
                        bits |= 1 << j;
                    }
                }
                bits
            })
            .collect()
    }
    // The shared endpoints can be off the cluster plane. Test the opposite
    // vertex against the incident triangle's own plane.
    fn concave(&self, i: usize, edge: usize) -> bool {
        let j = self.neighbors[i][edge];
        let ids = self.triangles[i];
        let [a, b, c] = ids.map(|v| Point::from(self.vertices[v as usize]));
        let n = (b - a).cross(c - a).unit();
        j != END
            && self.triangles[j as usize].iter().any(|&v| {
                !ids.contains(&v) && n.dot(Point::from(self.vertices[v as usize]) - a) > 1e-5
            })
    }
    /// The sealed ordinal of triangle `i`'s local feature in `cluster`: its
    /// face, or an edge or vertex shared only within the cluster, is named
    /// by the cluster's face, so a body crossing the cluster keeps one
    /// feature as it does on one surface.
    fn ordinal(&self, cluster: usize, i: usize, feature: usize) -> u32 {
        if feature == 6 || self.interior[i] & (1 << feature) != 0 {
            self.representatives[cluster] * 7 + 6
        } else {
            i as u32 * 7 + feature as u32
        }
    }
    /// A saved feature ordinal of `cluster` as this build names it: one an
    /// earlier build gave a face or an interior edge or vertex is the
    /// cluster's face. A saved manifold of a cluster names only its
    /// triangles.
    pub(super) fn canonical(&self, cluster: usize, feature: u32) -> u32 {
        let (i, local) = ((feature / 7) as usize, (feature % 7) as usize);
        if i < self.triangles.len() {
            self.ordinal(cluster, i, local)
        } else {
            feature
        }
    }
    pub(super) fn plane(&self, cluster: usize) -> (V, V) {
        let i = self.representatives[cluster] as usize;
        (
            self.vertices[self.triangles[i][0] as usize],
            self.normals[i],
        )
    }
    /// A box enclosing every vertex of the cluster gives a lower support on
    /// any fixed axis. The stored face span gives a tighter bound on its normal.
    fn support_box(&self, cluster: usize, dir: wide::Point) -> f64 {
        let node = &self.nodes[self.clusters[cluster] as usize];
        let (lo, hi) = (array(node.lo), array(node.hi));
        (0..3)
            .map(|i| dir.0[i] * f64::from(if dir.0[i] < 0. { hi[i] } else { lo[i] }))
            .sum()
    }
    pub(super) fn support_plane(&self, cluster: usize, dir: wide::Point) -> f64 {
        let (_, normal) = self.plane(cluster);
        let normal = wide::Point::from(normal);
        let scale = dir.dot(normal) / normal.length_squared();
        let residual = dir - normal * scale;
        let [low, high] = self.spans[cluster];
        f64::from(if scale >= 0. { low } else { high }) * scale
            + self.support_box(cluster, residual)
    }

    fn bounds(&self, g: &Geometry, cluster: usize, slop: f32) -> Aabb {
        let node = &self.nodes[self.clusters[cluster] as usize];
        let half = (node.hi - node.lo) * 0.5;
        let centre = g.vertex((node.hi + node.lo) * 0.5);
        let [x, y, z] = g.axes.map(|v| maxv(v, -v));
        let d = x * half.x + y * half.y + z * half.z + V::splat(slop);
        Aabb {
            min: centre - d,
            max: centre + d,
        }
    }
    pub(super) fn intersects(&self, g: &Geometry, cluster: usize, other: Aabb, slop: f32) -> bool {
        self.bounds(g, cluster, slop).intersects(&other)
    }
    /// Whether the projected material still intersects any triangle of the
    /// cluster. Void regions between triangles do not retain a contact.
    pub(super) fn covers(&self, g: &Geometry, cluster: usize, other: &Geometry) -> bool {
        let (origin, n) = self.plane(cluster);
        let centre = g.inverse_rotate(other.centre - g.centre);
        let query = bounds(
            &[centre - n * (centre - origin).dot(n)],
            other.reach(other.centre),
        );
        let mut at = self.clusters[cluster] as usize;
        let end = self.nodes[at].end as usize;
        while at < end {
            let node = &self.nodes[at];
            if !query.intersects(&Aabb {
                min: node.lo,
                max: node.hi,
            }) {
                at = node.end as usize;
                continue;
            }
            at += 1;
            if node.triangle == END {
                continue;
            }
            let i = node.triangle as usize;
            let tri = self.triangles[i].map(|j| g.vertex(self.vertices[j as usize]));
            let mut apart = false;
            shadow_axes(other, tri, g.vector(self.normals[i]), |a| {
                let a = a.normalize_or_zero();
                apart |= other.lowest(a)
                    > tri
                        .iter()
                        .map(|p| p.dot(a))
                        .fold(f32::NEG_INFINITY, f32::max);
            });
            if !apart {
                return true;
            }
        }
        false
    }
    /// Calls `f(n, sigma, eps, witness)` for each front triangle of a cluster
    /// within `reach` of the other shape's centre: a separating axis `n`, from
    /// the mesh toward the other shape, the gap along it, the pair's length
    /// tolerance, and each corner that may meet the other shape, once a
    /// corner. Each region is certified on its own, so one triangle's plane
    /// never stands for another's. Of a region's axes the one `rank` gives the
    /// longest certified time is taken, then the widest gap. An edge or vertex
    /// shared only within the cluster gives no axis: the cluster's plane
    /// answers for it, so a body sliding on that plane is clear of the
    /// triangle ahead by the plane, not by the edge it nears.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn regions(
        &self,
        g: &Geometry,
        cluster: usize,
        other: &Geometry,
        (reach, last, slop, side): (f32, V, f32, V),
        mut witness: Option<((f32, f32), &mut GeoScratch)>,
        rank: impl Fn(V, [V; 3], f32, f32) -> (f32, f32),
        mut f: impl FnMut(V, f32, f32, f32, Option<Witness>),
    ) {
        let mut at = self.clusters[cluster] as usize;
        // The length tolerance: the scale of the coordinates a gap is taken
        // from, the other shape's reach and its distance from the mesh's
        // origin, as the sweep takes it; never the whole mesh's extent.
        let eps = (1e-6
            * ((other.centre - g.centre).length() + 2. * other.reach(other.centre)).max(1.))
        .min(slop * 0.001);
        let end = self.nodes[at].end as usize;
        let local = g.inverse_rotate(other.centre - g.centre);
        let query = bounds(&[local], reach);
        while at < end {
            let node = &self.nodes[at];
            if !query.intersects(&Aabb {
                min: node.lo,
                max: node.hi,
            }) {
                at = node.end as usize;
                continue;
            }
            at += 1;
            if node.triangle == END {
                continue;
            }
            let i = node.triangle as usize;
            let t = self.triangles[i];
            let local = [
                self.vertices[t[0] as usize],
                self.vertices[t[1] as usize],
                self.vertices[t[2] as usize],
            ];
            let tri = [g.vertex(local[0]), g.vertex(local[1]), g.vertex(local[2])];
            let n = g.vector(self.normals[i]);
            let height = (side - tri[0]).dot(n);
            if height < 0. && -other.lowest(-n) < tri[0].dot(n) && last.dot(n) <= 0. {
                continue;
            }
            let interior = self.interior[i];
            let mut best = (n, f32::NEG_INFINITY, f32::NEG_INFINITY, 1.);
            let mut axis = |dir: V, lateral: bool| {
                let dir = dir.normalize_or_zero();
                if dir == V::ZERO || !lateral && dir.dot(n) < 0. {
                    return;
                }
                let share = if lateral { 0. } else { dir.dot(n).max(0.) };
                let (gap, time) = rank(dir, local, eps, share);
                if time > best.2 || (time == best.2 && gap > best.1) {
                    best = (dir, gap, time, share);
                }
            };
            axis(n, false);
            for face in 0..other.face_count() {
                axis(-other.normal(face), false);
            }
            shadow_axes(other, tri, n, |a| axis(a, true));
            for j in 0..3 {
                let edge = [tri[j], tri[(j + 1) % 3]];
                if let Kind::Round { .. } = other.kind {
                    let (seg, _) = rounded::core(other);
                    let (p, q) = rounded::segments(seg, edge);
                    axis(p - q, false);
                    axis(wide::from_segment(seg[0], edge), false);
                    if seg[1] != seg[0] {
                        axis(wide::from_segment(seg[1], edge), false);
                    }
                } else {
                    for e in other.edges() {
                        let d = other.point(e[1]) - other.point(e[0]);
                        let cross = (edge[1] - edge[0]).cross(d);
                        axis(cross, false);
                        axis(-cross, false);
                    }
                }
            }
            if let Kind::Round { .. } = other.kind {
                let (seg, _) = rounded::core(other);
                for c in seg {
                    let (q, feature) = region(tri, n, c);
                    if feature == 6 {
                        axis(c - q, false);
                    }
                    // A vertex exposed only through other triangles.
                    for (j, &corner) in tri.iter().enumerate() {
                        let edges = (8 << j) | (8 << ((j + 2) % 3));
                        if interior & (1 << j) == 0 && interior & edges == edges {
                            axis(c - corner, false);
                        }
                    }
                }
            }
            let (dir, gap, _, share) = best;
            // Each admitted corner of the triangle clipped by the other
            // shape's faces is offered as a witness, so the sweep meets the
            // corner closing fastest, as it would on one surface.
            let mut offered = false;
            if let Some(((near, depth), s)) = witness.as_mut() {
                if gap.abs() <= *near && dir.dot(n) >= -1e-6 && other.face_count() > 0 {
                    s.clip.clear();
                    s.clip.extend(tri);
                    for face in 0..other.face_count() {
                        let outward = other.normal(face);
                        let tolerance = (*near * 2.) + *depth * (-outward.dot(dir)).max(0.);
                        let limit = other.point(other.face(face)[0]) + outward * tolerance;
                        clip::plane(&mut s.clip, &mut s.buffer, limit, -outward);
                    }
                    let along = dir.dot(n) >= 1. - 1e-4;
                    for &p in s.clip.iter() {
                        let local = g.inverse_rotate(p - g.centre);
                        let (_, feature) = region(
                            self.triangles[i].map(|v| self.vertices[v as usize]),
                            self.normals[i],
                            local,
                        );
                        // A point on an edge or vertex inside the cluster is
                        // made by the split; a face meets a body only along
                        // its normal.
                        if (feature < 6 && interior & (1 << feature) != 0)
                            || (feature == 6 && !along)
                            || !admits(self, i, feature, local, g.inverse_rotate(dir))
                        {
                            continue;
                        }
                        offered = true;
                        f(
                            dir,
                            gap,
                            eps,
                            share,
                            Some(Witness {
                                a: p,
                                b: p + dir * gap,
                                feature: [self.ordinal(cluster, i, feature), other.support(-dir)],
                            }),
                        );
                    }
                }
            }
            if !offered {
                f(dir, gap, eps, share, None);
            }
        }
    }
    fn build(&mut self, ids: &mut [u32]) {
        let tri = |i: u32| self.triangles[i as usize].map(|v| self.vertices[v as usize]);
        let bound = ids
            .iter()
            .map(|&i| bounds(&tri(i), 0.))
            .reduce(tree::union)
            .unwrap();
        let node = self.nodes.len();
        self.nodes.push(Node {
            lo: bound.min,
            hi: bound.max,
            end: 0,
            triangle: if ids.len() == 1 { ids[0] } else { END },
        });
        if ids.len() > 1 {
            let span = array(bound.max - bound.min);
            let axis = (0..3)
                .max_by(|&i, &j| norm_zero(span[i]).total_cmp(&norm_zero(span[j])))
                .unwrap();
            let coord = |k: u32| {
                let [a, b, c] = tri(k);
                array(a + b + c)[axis]
            };
            sort_by(ids, |&a, &b| {
                norm_zero(coord(a))
                    .total_cmp(&norm_zero(coord(b)))
                    .then(a.cmp(&b))
                    .is_lt()
            });
            let (a, b) = ids.split_at_mut(ids.len() / 2);
            self.build(a);
            self.build(b);
        }
        self.nodes[node].end = self.nodes.len() as u32;
    }
}
fn region(tri: [V; 3], n: V, p: V) -> (V, usize) {
    if n.cross(tri[1] - tri[0]).dot(p - tri[0]) >= 0.
        && n.cross(tri[2] - tri[1]).dot(p - tri[1]) >= 0.
        && n.cross(tri[0] - tri[2]).dot(p - tri[2]) >= 0.
    {
        return (p - n * (p - tri[0]).dot(n), 6);
    }
    let mut best = f32::INFINITY;
    let mut out = (p, 6);
    for i in 0..3 {
        let a = tri[i];
        let b = tri[(i + 1) % 3];
        let q = rounded::closest(p, [a, b]);
        let d = (q - p).length_squared();
        if d < best {
            best = d;
            out = (
                q,
                if q == a {
                    i
                } else if q == b {
                    (i + 1) % 3
                } else {
                    3 + i
                },
            );
        }
    }
    out
}
/// Whether `p`, in the plane of `tri`, lies in the triangle, edges included
/// to within rounding, so a point on an edge two triangles share is held by
/// both.
fn holds(tri: [V; 3], n: V, p: V) -> bool {
    (0..3).all(|i| {
        let (a, b) = (tri[i], tri[(i + 1) % 3]);
        n.cross(b - a).dot(p - a) >= -1e-5 * (b - a).length()
    })
}
pub(super) fn admits(m: &TriMesh3D, i: usize, feature: usize, q: V, n: V) -> bool {
    let support = |j: u32| {
        m.triangles[j as usize]
            .iter()
            .all(|&v| n.dot(m.vertices[v as usize] - q) <= 1e-5)
    };
    match feature {
        0..=2 => m.incident[m.triangles[i][feature] as usize]
            .iter()
            .all(|&j| support(j)),
        3..=5 => {
            let j = m.neighbors[i][feature - 3];
            j == END || support(j)
        }
        _ => true,
    }
}

/// Signed area at p + d. Each input is a stored binary32 vector. Near
/// cancellation, expand (a - p - d) × (b - p - d) before rounding any sums.
fn edge_area(a: Point, b: Point, n: Point, p: Point, d: Point) -> f64 {
    let q = p + d;
    let area = n.dot((a - q).cross(b - q));
    // For a unit normal, the six products and their rounding errors are
    // bounded by the squared input scale. This filter never snaps a hit to zero.
    let scale = a.length_squared() + b.length_squared() + p.length_squared() + d.length_squared();
    if area.abs() > 64. * f64::EPSILON * scale {
        return area;
    }
    // Each product of two coordinates has at most 48 significant bits.
    // Split it so multiplication by a 24-bit normal component is exact.
    let split = |product: f64, normal: f64| {
        let c = 134_217_729. * product;
        let hi = c - (c - product);
        [hi * normal, (product - hi) * normal]
    };
    let crosses = [(a, b), (b, p), (p, a), (b, d), (d, a)];
    expanded_sum::<60>(crosses.into_iter().flat_map(|(Point(u), Point(v))| {
        [(0, 1, 2), (1, 2, 0), (2, 0, 1)]
            .into_iter()
            .flat_map(move |(i, j, k)| {
                [split(u[j] * v[k], n.0[i]), split(-u[k] * v[j], n.0[i])]
                    .into_iter()
                    .flatten()
            })
    }))
}

/// The core end, its projection, and the part of its tick within one slop
/// of the plane. The mesh walk can visit the landing before the crease.
#[derive(Default)]
struct Crossing {
    start: Point,
    travel: Point,
    path: [Point; 2],
    band: [f64; 2],
    entry: f64,
    concave: bool,
    covered: bool,
    arrival: Option<f64>,
}

impl Crossing {
    fn new(p: V, delta: V, (origin, n): (V, V), r: f32, slop: f32) -> Option<Self> {
        let [p, delta, origin, n] = [p, delta, origin, n].map(Point::from);
        // Rounding the normal to binary32 changes its length. Measure the
        // contact band in the same units as the dot products.
        let norm2 = n.length_squared();
        let length = norm2.sqrt();
        let height = (p - origin).dot(n);
        let gap = height - f64::from(r) * length;
        let closing = -delta.dot(n);
        let slop = f64::from(slop) * length;
        if gap < -slop || closing <= 0. || gap - closing > slop {
            return None;
        }
        let band = [
            ((gap - slop) / closing).max(0.),
            ((gap + slop) / closing).min(1.),
        ];
        let start = p - n * (height / norm2);
        let tangent = delta + n * (closing / norm2);
        Some(Self {
            start: p,
            travel: delta,
            path: [start, start + tangent],
            band,
            ..Self::default()
        })
    }

    // A long diagonal crosses a strip of the mesh, even when its bounding
    // box spans the whole cluster.
    fn meets(&self, area: &Aabb, pad: f64) -> bool {
        let [Point(a), Point(b)] = self.path;
        let [Point(min), Point(max)] = [area.min, area.max].map(Point::from);
        let (mut enter, mut leave) = (0.0_f64, self.band[1]);
        (0..3).all(|j| {
            let (lo, hi) = (min[j] - pad, max[j] + pad);
            if a[j] == b[j] {
                return (lo..=hi).contains(&a[j]);
            }
            let [u, v] = [lo, hi].map(|x| (x - a[j]) / (b[j] - a[j]));
            enter = enter.max(u.min(v));
            leave = leave.min(u.max(v));
            enter <= leave
        })
    }

    // On a split crease the triangle entered through the vertex can be
    // entirely internal. Follow its fan in each direction to the two
    // boundary edges. A rim or motion along the boundary is not an entry.
    fn through_vertex(&self, m: &TriMesh3D, i: usize, vertex: u32, n: Point) -> bool {
        [0, 2].into_iter().all(|offset| {
            let mut face = i;
            for _ in &m.incident[vertex as usize] {
                let ids = m.triangles[face];
                let j = (ids.iter().position(|&v| v == vertex).unwrap() + offset) % 3;
                if m.interior[face] & (8 << j) == 0 {
                    let a = Point::from(m.vertices[ids[j] as usize]);
                    let b = Point::from(m.vertices[ids[(j + 1) % 3] as usize]);
                    return edge_area(a, b, n, a, self.travel) > 0. && m.concave(face, j);
                }
                face = m.neighbors[face][j] as usize;
            }
            false
        })
    }

    fn visit(&mut self, m: &TriMesh3D, i: usize, tri: [V; 3], normal: V) {
        // The triple product ignores displacement along the normal. Projecting
        // first can round a stop on the crease into an entry. Reversing a shared
        // edge negates both areas, so both triangles agree on the crossing time.
        let vertices = tri.map(Point::from);
        let n = Point::from(normal);
        let (mut enter, mut leave, mut edge) = (0.0f64, 1.0f64, 0);
        for j in 0..3 {
            let (a, b) = (vertices[j], vertices[(j + 1) % 3]);
            let [from, to] = [Point::ZERO, self.travel].map(|d| edge_area(a, b, n, self.start, d));
            if from < 0. && to < 0. {
                return;
            }
            if from < 0. {
                let t = from / (from - to);
                if t > enter {
                    enter = t;
                    edge = j;
                }
            } else if to < 0. {
                leave = leave.min(from / (from - to));
            }
            if enter >= leave {
                return;
            }
        }
        let [near, far] = self.band;
        // The two edge times at a vertex can round apart. Test whether
        // start, the vertex and start + travel are collinear in projection.
        let vertex = [edge, (edge + 1) % 3]
            .into_iter()
            .find(|&v| edge_area(self.start, vertices[v], n, self.start, self.travel) == 0.);
        let internal = m.interior[i] & (1 << vertex.unwrap_or(3 + edge)) != 0;
        self.covered |= (enter < near || (internal && enter == near)) && near < leave;
        if enter <= 0. || enter >= far || internal {
            return;
        }
        // The last entry before the band matters across a hole.
        let concave = match vertex {
            Some(v) => self.through_vertex(m, i, m.triangles[i][v], n),
            None => m.concave(i, edge),
        };
        if enter < near {
            if enter > self.entry {
                self.entry = enter;
                self.concave = concave;
            }
        } else if concave {
            let t = 0.5 * (enter + leave.min(far));
            self.arrival = Some(self.arrival.map_or(t, |old| old.min(t)));
        }
    }

    fn point(&self) -> Option<V> {
        let t = if self.covered && self.concave {
            self.band[0]
        } else {
            self.arrival?
        };
        let [a, b] = self.path;
        Some((a + (b - a) * t).to_vec())
    }
}

fn shadow_axes(other: &Geometry, tri: [V; 3], n: V, mut visit: impl FnMut(V)) {
    for j in 0..3 {
        let edge = [tri[j], tri[(j + 1) % 3]];
        visit((edge[1] - edge[0]).cross(n));
        if let Kind::Round { .. } = other.kind {
            let (core, _) = rounded::core(other);
            let endpoints = core.map(|p| p - n * (p - tri[0]).dot(n));
            let (p, q) = rounded::segments(endpoints, edge);
            visit(n.cross((p - q).cross(n)));
        }
    }
    if matches!(other.kind, Kind::Round { .. }) {
        return;
    }
    for e in other.edges() {
        let side = (other.point(e[1]) - other.point(e[0])).cross(n);
        visit(side);
        visit(-side);
    }
}
pub(super) fn contact<const SOURCE: bool>(
    g: &Geometry,
    m: &TriMesh3D,
    cluster: usize,
    other: &Geometry,
    (last, slop): (V, f32),
    s: &mut GeoScratch,
) -> Patch {
    let mut at = m.clusters[cluster] as usize;
    let end = m.nodes[at].end as usize;
    let (origin, normal) = m.plane(cluster);
    let n = g.vector(normal);
    let local = g.inverse_rotate(other.centre - g.centre);
    let height = (local - origin).dot(normal);
    // Sidedness is read at a point inside the shape, wherever its origin is.
    let side = s.side.unwrap_or_else(|| other.interior());
    let inside = (g.inverse_rotate(side - g.centre) - origin).dot(normal);
    if inside < 0.
        && last.dot(n) <= 0.
        && (s.side.is_none() || -other.lowest(-n) < g.vertex(origin).dot(n))
    {
        return Patch::default();
    }
    // Project the enclosing sphere onto the cluster plane before traversing its tree.
    let radius = other.reach(other.centre);
    let query = bounds(&[local - normal * height], radius + 1e-5);
    s.cluster.clear();
    let mut selected = n;
    let mut nearest = f32::INFINITY;
    let mut span: [Option<(f32, Witness)>; 2] = [None, None];
    let core = matches!(other.kind, Kind::Round { .. }).then(|| {
        let (seg, r) = rounded::core(other);
        (seg.map(|v| g.inverse_rotate(v - g.centre)), r)
    });
    // The solver holds its anchors through all substeps. Include the
    // projected ends that can enter the contact band during this tick.
    let mut crossings = [None, None];
    let mut pad = 0.;
    if let (Some((seg, r)), Some(travel)) = (core, s.capsule_travel) {
        if m.clusters.len() > 1 && rounded::spans_face(seg[1] - seg[0], normal) {
            // Bound the rounding of both binary32 dot products before
            // cancellation, using only the receiving cluster's coordinates.
            let root = &m.nodes[at];
            let magnitude = maxv(-root.lo, root.hi).dot(maxv(normal, -normal));
            let [lo, hi] = m.spans[cluster].map(f64::from);
            pad = hi - lo + f64::from((4. * f32::EPSILON * magnitude).max(1e-5));
            for end in 0..2 {
                let delta = g.inverse_rotate(travel[end]);
                crossings[end] = Crossing::new(seg[end], delta, (origin, normal), r, slop);
            }
        }
    }
    while at < end {
        let node = &m.nodes[at];
        #[cfg(test)]
        {
            s.node_visits += 1;
        }
        let area = Aabb {
            min: node.lo,
            max: node.hi,
        };
        let current = query.intersects(&area);
        if !current && !crossings.iter().flatten().any(|c| c.meets(&area, pad)) {
            at = node.end as usize;
            continue;
        }
        at += 1;
        if node.triangle == END {
            continue;
        }
        #[cfg(test)]
        {
            s.triangle_tests += 1;
        }
        let i = node.triangle as usize;
        let ids = m.triangles[i];
        let tri = ids.map(|v| m.vertices[v as usize]);
        if let Some((seg, r)) = core {
            for c in crossings.iter_mut().flatten() {
                if c.meets(&area, pad) {
                    c.visit(m, i, tri, normal);
                }
            }
            // An extended search only admits the crossing point.
            if !current {
                continue;
            }
            let mut test = |p: V, q: V, feature: usize| {
                // A feature shared only within the cluster is met as the
                // faces around it are: at the point under the core, by the
                // triangle that holds that point. Outside the cluster's
                // triangles an exposed feature answers with its true
                // separation.
                let (q, feature) = if feature < 6 && m.interior[i] & (1 << feature) != 0 {
                    let under = p - normal * (p - tri[0]).dot(normal);
                    if !holds(tri, normal, under) {
                        return;
                    }
                    (under, 6)
                } else {
                    (q, feature)
                };
                let delta = p - q;
                let dir = if feature == 6 || delta == V::ZERO {
                    normal
                } else {
                    delta.normalize_or_zero()
                };
                if dir.dot(normal) < 0. {
                    return;
                }
                let dir = if SOURCE && feature < 6 {
                    let Some(n) = m.source_normal(i, feature, dir) else {
                        return;
                    };
                    // A clamped direction is a response normal at this finite
                    // feature. It cannot certify approach from outside it.
                    if n != dir && delta.length() - r > slop {
                        return;
                    }
                    n
                } else {
                    if !admits(m, i, feature, q, dir) {
                        return;
                    }
                    dir
                };
                let gap = delta.dot(dir) - r;
                if gap < nearest {
                    nearest = gap;
                    selected = g.vector(dir);
                    s.cluster.clear();
                    s.cluster.push(Witness {
                        a: g.vertex(q),
                        b: g.vertex(p) - selected * r,
                        feature: [m.ordinal(cluster, i, feature), 0],
                    });
                }
            };
            for p in seg {
                let (q, f) = region(tri, normal, p);
                test(p, q, f)
            }
            let mut interval = [0., 1.];
            for j in 0..3 {
                let k = (j + 1) % 3;
                let edge = [tri[j], tri[k]];
                let inward = normal.cross(edge[1] - edge[0]);
                rounded::clip_interval(&mut interval, seg.map(|p| inward.dot(p - edge[0])));
                let (p, q) = rounded::segments(seg, edge);
                let feature = if q == edge[0] {
                    j
                } else if q == edge[1] {
                    k
                } else {
                    3 + j
                };
                test(p, q, feature);
            }
            let [lo, hi] = interval;
            if lo <= hi {
                let axis = seg[1] - seg[0];
                let p = seg[0] + axis * if axis.dot(normal) < 0. { hi } else { lo };
                test(p, p - normal * (p - tri[0]).dot(normal), 6);
                if rounded::spans_face(axis, normal) {
                    // Each end passes the admission any feature passes.
                    let ends = interval.map(|t| {
                        let p = seg[0] + axis * t;
                        let q = p - normal * (p - tri[0]).dot(normal);
                        let (_, feature) = region(tri, normal, q);
                        let witness = Witness {
                            a: g.vertex(q),
                            b: g.vertex(p) - n * r,
                            feature: [m.ordinal(cluster, i, feature), 0],
                        };
                        let admitted = admits(m, i, feature, q, normal);
                        #[cfg(test)]
                        let admitted = admitted || s.span_admission_seed;
                        (t, witness, admitted)
                    });
                    let [lo, hi] = ends;
                    if lo.2 && span[0].is_none_or(|(t, _)| lo.0 < t) {
                        span[0] = Some((lo.0, lo.1));
                    }
                    if hi.2 && span[1].is_none_or(|(t, _)| hi.0 > t) {
                        span[1] = Some((hi.0, hi.1));
                    }
                }
            }
        } else {
            let inc = other.incident(n);
            s.clip.clear();
            s.clip
                .extend(other.face(inc).iter().map(|&id| other.point(id)));
            let world = tri.map(|p| g.vertex(p));
            for j in 0..3 {
                clip::plane(
                    &mut s.clip,
                    &mut s.buffer,
                    world[j],
                    n.cross(world[(j + 1) % 3] - world[j]),
                );
            }
            for k in 0..s.clip.len() {
                let q = s.clip[k];
                let p = q - n * (q - world[0]).dot(n);
                let mut feature = 6;
                for j in 0..3 {
                    let edge = world[(j + 1) % 3] - world[j];
                    if (p - world[j]).length_squared() < 1e-10 {
                        feature = j;
                        break;
                    }
                    if edge.cross(p - world[j]).length_squared() < 1e-10 * edge.length_squared() {
                        feature = 3 + j
                    }
                }
                // An original clipped corner keeps its vertex ordinal at coarse world
                // translations, where subtracting the centre loses local precision.
                let own = if SOURCE {
                    other
                        .face(inc)
                        .iter()
                        .copied()
                        .find(|&v| other.point(v) == q)
                } else {
                    None
                }
                .unwrap_or_else(|| clip::feature(other, inc, q));
                // Clipping at an edge or vertex shared only within the cluster
                // makes a point that is no corner of the face clipped by the
                // cluster's triangles together: the patch is the one surface's.
                if feature < 6 && m.interior[i] & (1 << feature) != 0 && own >= 0x40000000 {
                    continue;
                }
                if SOURCE {
                    let dir = if feature < 6 && m.interior[i] & (1 << feature) == 0 {
                        let Some(dir) = m.source_normal(i, feature, normal) else {
                            continue;
                        };
                        g.vector(dir)
                    } else {
                        n
                    };
                    let depth = dir.dot(q - p);
                    if selected != dir {
                        if depth >= nearest {
                            continue;
                        }
                        selected = dir;
                        s.cluster.clear();
                    }
                    nearest = nearest.min(depth);
                }
                let witness = Witness {
                    a: p,
                    b: q,
                    feature: [m.ordinal(cluster, i, feature), own],
                };
                if !s.cluster.iter().any(|w| w.feature == witness.feature) {
                    s.cluster.push(witness);
                }
            }
        }
    }
    let mut extended = false;
    if let Some((seg, r)) = core {
        for (end, crossing) in crossings.into_iter().enumerate() {
            let Some(hit) = crossing.and_then(|c| c.point()) else {
                continue;
            };
            if span[end].is_some_and(|(t, _)| t == end as f32) {
                continue;
            }
            let point = Witness {
                a: g.vertex(hit),
                b: g.vertex(seg[end]) - n * r,
                feature: [m.representatives[cluster] * 7 + 6, 0],
            };
            let gap = (point.b - point.a).dot(n);
            // A projected end may extend existing support, but it cannot
            // turn an open pair into a tick-start overlap.
            if gap <= 0. && nearest > 0. {
                continue;
            }
            extended = true;
            span[end] = Some((end as f32, point));
            if gap < nearest {
                nearest = gap;
                selected = n;
                s.cluster.clear();
                s.cluster.push(point);
            }
        }
    }
    if let [Some((_, mut a)), Some((_, mut b))] = span {
        let depth = (a.b - a.a).dot(n).min((b.b - b.a).dot(n));
        // Projected mesh points can coincide at different times. The two
        // capsule arms are both measured at the start of the tick.
        let extent = if extended { b.b - a.b } else { b.a - a.a };
        if extent.length_squared() > 1e-10 && nearest >= depth - 1e-5 {
            a.feature[1] = rounded::SPAN_END;
            b.feature[1] = rounded::SPAN_END | 1;
            return Patch::two(n, [a, b]);
        }
    }
    clip::reduce(selected, &mut s.cluster)
}

impl TriMesh3D {
    /// Visits each triangle whose node meets the request, placed in binary64.
    /// A node's bound is taken in binary64 and widened by more than its
    /// rounding, so no node excludes a vertex it holds.
    pub(super) fn query_triangles(
        &self,
        geometry: &Geometry,
        at: Pose,
        request: Aabb,
        mut visit: impl FnMut([Point; 3]),
    ) {
        let frame = super::query_shapes::Frame::new(geometry, at);
        let (lo, hi) = (Point::from(request.min), Point::from(request.max));
        let mut at = 0;
        while at < self.nodes.len() {
            let node = &self.nodes[at];
            let (a, b) = (Point::from(node.lo), Point::from(node.hi));
            let centre = frame.place((a + b) * 0.5);
            let radius = frame.reach((b - a) * 0.5);
            let outside = (0..3).any(|i| {
                let slack = (centre.0[i].abs() + radius.0[i]) * 1e-12;
                centre.0[i] - radius.0[i] - slack > hi.0[i]
                    || centre.0[i] + radius.0[i] + slack < lo.0[i]
            });
            if outside {
                at = node.end as usize;
                continue;
            }
            at += 1;
            if node.triangle != END {
                let triangle = self.triangles[node.triangle as usize];
                visit(triangle.map(|i| frame.place(Point::from(self.vertices[i as usize]))));
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/mesh_seals.rs"]
mod compatibility;

impl TriMesh3D {
    /// The vertices and upward or outward oriented triangles in saved ordinal order.
    pub fn topology(&self) -> (&[V], &[[u32; 3]]) {
        (&self.vertices, &self.triangles)
    }

    /// Each triangle's sealed coplanar cluster, indexed by saved triangle ordinal.
    pub fn triangle_clusters(&self) -> Vec<u32> {
        let mut result = vec![0; self.triangles.len()];
        for (cluster, &root) in self.clusters.iter().enumerate() {
            let end = self.nodes[root as usize].end;
            for node in &self.nodes[root as usize..end as usize] {
                if node.triangle != END {
                    result[node.triangle as usize] = cluster as u32;
                }
            }
        }
        result
    }
}

#[path = "source_mesh.rs"]
mod source_mesh;
