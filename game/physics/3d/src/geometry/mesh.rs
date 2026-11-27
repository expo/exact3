use super::*;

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
    triangles: Vec<[u32; 3]>,
    normals: Vec<V>,
    neighbors: Vec<[u32; 3]>,
    incident: Vec<Vec<u32>>,
    pub(super) clusters: Vec<u32>,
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
            let n = (b - a).cross(c - a).normalize_or_zero();
            valid(n != V::ZERO, "triangle area")?;
            normals.push(n);
            for j in 0..3 {
                incident[t[j] as usize].push(i as u32);
                let (v, w) = (t[j], t[(j + 1) % 3]);
                edges.push((v.min(w), v.max(w), v < w, i, j));
            }
        }
        edges.sort_unstable();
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
            nodes: Vec::new(),
            lo: bb.min,
            hi: bb.max,
        };
        let mut used = vec![false; mesh.triangles.len()];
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
            mesh.clusters.push(mesh.nodes.len() as u32);
            mesh.build(&mut group);
        }
        Ok(mesh)
    }
    pub(super) fn intersects(&self, g: &Geometry, cluster: usize, other: Aabb, slop: f32) -> bool {
        let node = &self.nodes[self.clusters[cluster] as usize];
        let half = (node.hi - node.lo) * 0.5;
        let centre = g.vertex((node.hi + node.lo) * 0.5);
        let [x, y, z] = g.axes.map(|v| maxv(v, -v));
        let d = x * half.x + y * half.y + z * half.z + V::splat(slop);
        Aabb {
            min: centre - d,
            max: centre + d,
        }
        .intersects(&other)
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
            ids.sort_unstable_by(|&a, &b| {
                norm_zero(coord(a))
                    .total_cmp(&norm_zero(coord(b)))
                    .then(a.cmp(&b))
            });
            let (a, b) = ids.split_at_mut(ids.len() / 2);
            self.build(a);
            self.build(b);
        }
        self.nodes[node].end = self.nodes.len() as u32;
    }
}
fn region(tri: [V; 3], n: V, p: V) -> (V, usize) {
    let mut best = f32::INFINITY;
    let mut out = (p, 6);
    let mut inside = true;
    for i in 0..3 {
        let a = tri[i];
        let b = tri[(i + 1) % 3];
        inside &= n.cross(b - a).dot(p - a) >= 0.;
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
    if inside {
        (p - n * (p - tri[0]).dot(n), 6)
    } else {
        out
    }
}
fn admits(m: &TriMesh3D, i: usize, feature: usize, q: V, n: V) -> bool {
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
pub(super) fn contact(
    g: &Geometry,
    m: &TriMesh3D,
    cluster: usize,
    other: &Geometry,
    s: &mut GeoScratch,
) -> Patch {
    let mut at = m.clusters[cluster] as usize;
    let end = m.nodes[at].end as usize;
    let mut leaf = at;
    while m.nodes[leaf].triangle == END {
        leaf += 1
    }
    let first = m.nodes[leaf].triangle as usize;
    let normal = m.normals[first];
    let n = g.vector(normal);
    let origin = m.vertices[m.triangles[first][0] as usize];
    let local = g.inverse_rotate(other.centre - g.centre);
    let height = (local - origin).dot(normal);
    if height < 0. {
        return Patch::default();
    }
    // Project the enclosing sphere onto the cluster plane before traversing its tree.
    let radius = other.reach(other.centre);
    let query = bounds(&[local - normal * height], radius + 1e-5);
    s.cluster.clear();
    let mut selected = n;
    let mut nearest = f32::INFINITY;
    while at < end {
        let node = &m.nodes[at];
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
        let ids = m.triangles[i];
        let tri = ids.map(|v| m.vertices[v as usize]);
        if matches!(other.kind, Kind::Round { .. }) {
            let (seg, r) = rounded::core(other);
            let seg = seg.map(|v| g.inverse_rotate(v - g.centre));
            let mut test = |p: V, q: V, feature: usize| {
                let delta = p - q;
                let dir = if feature == 6 || delta == V::ZERO {
                    normal
                } else {
                    delta.normalize_or_zero()
                };
                if dir.dot(normal) < 0. || !admits(m, i, feature, q, dir) {
                    return;
                }
                let gap = delta.dot(dir) - r;
                if gap < nearest {
                    nearest = gap;
                    selected = g.vector(dir);
                    s.cluster.clear();
                    s.cluster.push(Witness {
                        a: g.vertex(q),
                        b: g.vertex(p) - selected * r,
                        feature: [i as u32 * 7 + feature as u32, 0],
                    });
                }
            };
            for p in seg {
                let (q, f) = region(tri, normal, p);
                test(p, q, f)
            }
            let (mut lo, mut hi) = (0.0f32, 1.0f32);
            for j in 0..3 {
                let k = (j + 1) % 3;
                let edge = [tri[j], tri[k]];
                let inward = normal.cross(edge[1] - edge[0]);
                let [a, b] = seg.map(|p| inward.dot(p - edge[0]));
                if a < 0. && b < 0. {
                    lo = 1.;
                    hi = 0.;
                } else if a < 0. {
                    lo = lo.max(a / (a - b));
                } else if b < 0. {
                    hi = hi.min(a / (a - b));
                }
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
            if lo <= hi {
                let axis = seg[1] - seg[0];
                let p = seg[0] + axis * if axis.dot(normal) < 0. { hi } else { lo };
                test(p, p - normal * (p - tri[0]).dot(normal), 6);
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
            for &q in &s.clip {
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
                s.cluster.push(Witness {
                    a: p,
                    b: q,
                    feature: [i as u32 * 7 + feature as u32, clip::feature(other, inc, q)],
                });
            }
        }
    }
    clip::reduce(selected, &mut s.cluster)
}
