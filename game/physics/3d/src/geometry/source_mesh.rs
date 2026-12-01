//! One exact source plane, including disconnected visible regions.
use super::*;
use exact_game_physics_sources::Triangle;
impl TriMesh3D {
    pub(crate) fn source_patch(faces: &[Triangle]) -> Result<Self, StepError> {
        let mut vertices: Vec<_> = faces.iter().flat_map(|f| f.points.map(vec3)).collect();
        let count =
            u32::try_from(vertices.len()).map_err(|_| StepError::Overflow("source vertices"))?;
        let mut triangles: Vec<_> = (0..count / 3)
            .map(|i| [i * 3, i * 3 + 1, i * 3 + 2])
            .collect();
        let n = unit_normal(faces[0].points)?;
        let bb = bounds(&vertices, 0.);
        let span = vertices
            .iter()
            .map(|p| p.dot(n))
            .fold([f32::INFINITY, f32::NEG_INFINITY], |[lo, hi], p| {
                [lo.min(p), hi.max(p)]
            });
        let mut incident = vec![Vec::new(); vertices.len()];
        let mut neighbors = Vec::new();
        let mut interior = Vec::new();
        for (i, f) in faces.iter().enumerate() {
            let tri = triangles[i];
            let mut across = [END; 3];
            for v in 0..3 {
                let j = tri[v] as usize;
                incident[j].push(i as u32);
                // The normal-region test reads only the three points of a
                // neighbor. Ghost triangles never enter the contact tree.
                let mut ghost = |p: [f32; 3]| -> Result<u32, StepError> {
                    let index = u32::try_from(vertices.len())
                        .map_err(|_| StepError::Overflow("source vertices"))?;
                    let k = u32::try_from(triangles.len())
                        .map_err(|_| StepError::Overflow("source triangles"))?;
                    vertices.push(vec3(p));
                    triangles.push([tri[v], tri[v], index]);
                    Ok(k)
                };
                if let Some(p) = f.neighbors[v] {
                    across[v] = ghost(p)?;
                }
                for &p in &f.fans[v] {
                    incident[j].push(ghost(p)?);
                }
            }
            interior.push((0..6).fold(0, |bits, j| bits | (u8::from(!f.features[j].exposed) << j)));
            neighbors.push(across);
        }
        let mut mesh = Self {
            vertices,
            triangles,
            normals: vec![n; faces.len()],
            neighbors,
            incident,
            clusters: vec![0],
            representatives: vec![0],
            interior,
            spans: vec![span],
            plane_eps: 1e-6,
            nodes: Vec::new(),
            lo: bb.min,
            hi: bb.max,
        };
        mesh.build(&mut (0..count / 3).collect::<Vec<_>>());
        Ok(mesh)
    }
}

/// Closest unit direction in the intersection of the outward hemispheres.
/// An optimum is the request, its projection on one boundary circle, or an
/// intersection of two boundary circles. Three independent active cuts
/// leave no direction on the unit sphere.
fn closest_normal(request: V, cuts: &[V]) -> Option<V> {
    let fits = |n: V| cuts.iter().all(|c| c.dot(n) <= 2e-6);
    if fits(request) {
        return Some(request);
    }
    let mut best = None;
    let mut score = 0.;
    let mut offer = |n: V| {
        let n = n.normalize_or_zero();
        let along = n.dot(request);
        if along > score && fits(n) {
            score = along;
            best = Some(n);
        }
    };
    for (i, &cut) in cuts.iter().enumerate() {
        offer(request - cut * request.dot(cut));
        for &earlier in &cuts[..i] {
            let axis = cut.cross(earlier);
            offer(axis);
            offer(-axis);
        }
    }
    best
}
impl TriMesh3D {
    pub(super) fn source_normal(&self, i: usize, feature: usize, request: V) -> Option<V> {
        if feature == 6 {
            return Some(self.normals[i]);
        }
        let face = self.triangles[i];
        let corner = if feature < 3 { feature } else { feature - 3 };
        let origin = self.vertices[face[corner] as usize];
        let mut cuts = [V::ZERO; 16];
        cuts[0] = -self.normals[i];
        let mut used = 1;
        let mut add = |v: V| {
            let d = v.normalize_or_zero();
            if d != V::ZERO && !cuts[..used].contains(&d) {
                cuts[used] = d;
                used += 1;
            }
        };
        if feature >= 3 {
            add(origin - self.vertices[face[(corner + 1) % 3] as usize]);
        }
        let mut cut = |v: V| add(v - origin);
        for v in face {
            cut(self.vertices[v as usize]);
        }
        // Each ghost triangle stores its opposite point last. The other
        // vertices are already in the incident face. A grid vertex has at
        // most six incident triangles, a tile corner has three edges.
        if feature < 3 {
            for &t in self.incident[face[feature] as usize].iter().skip(1) {
                cut(self.vertices[self.triangles[t as usize][2] as usize]);
            }
        } else {
            let t = self.neighbors[i][feature - 3];
            if t != END {
                cut(self.vertices[self.triangles[t as usize][2] as usize]);
            }
        }
        closest_normal(request, &cuts[..used])
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_ridge_and_a_vertex_project_onto_the_nearest_allowed_direction() {
        let cuts = [V::X, -V::X, -V::Y, V::new(0., -1., 1.).normalize_or_zero()];
        let v = V::new(1., 0.1, 0.9).normalize_or_zero();
        let n = closest_normal(v, &cuts).unwrap();
        assert!((n - V::new(0., 1., 1.).normalize_or_zero()).length() < 1e-5);
        let n = closest_normal(
            V::new(-1., 1., 1.).normalize_or_zero(),
            &[V::Z, -V::X, -V::Y],
        )
        .unwrap();
        assert_eq!(n, V::Y);
        assert!(closest_normal(-V::Y, &[V::X, -V::X, -V::Y, V::Z, -V::Z]).is_none());
    }
}
