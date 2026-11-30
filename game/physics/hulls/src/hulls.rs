//! Convex hulls sealed from a recipe: a prism standing in for a cylinder, and
//! the hull of a point cloud (LLP 1188, Added hulls). Each is an ordinary
//! sealed [`ConvexHull3D`], saved, stepped and queried as any hull is; a world
//! that seals neither links none of this file. The spatial tier's tests and
//! examples include it by path, so the source has one copy.
use exact_game_math::{sin_cos, Vec3 as V};
use exact_game_physics_3d::boundary::{sort, sort_by};
use exact_game_physics_3d::{capacity, check_vec3, ConvexHull3D, StepError};

fn valid(condition: bool, reason: &'static str) -> Result<(), StepError> {
    condition.then_some(()).ok_or(StepError::Invalid(reason))
}

/// The hulls this file seals, as constructors of [`ConvexHull3D`].
pub trait AddedHulls: Sized {
    /// Seals a right prism over a regular 24-gon about local +Y, standing in
    /// for a cylinder: its corners lie on the circle of `radius`, so the solid
    /// is short of that cylinder by at most `radius * (1 - cos(PI / 24))`, about
    /// `0.0086 * radius`, at the middle of each side. It is an ordinary sealed
    /// hull, with the hull's contacts, sweep and mass (its centroid and
    /// products of inertia are zero to within rounding). Its 24 sides are
    /// flat: laid on its side it rests on one, and laid unseated it rocks onto
    /// a side and stops, at the default friction on slopes up to 3 degrees; from
    /// 4 degrees it rolls away (the spatial tier's `tests/prism.rs`).
    fn prism(radius: f32, half_height: f32) -> Result<Self, StepError>;
    /// Seals at most 64 finite points as an outward-wound hull. Point order,
    /// duplicate samples and samples interior to the hull earn no ordinals.
    fn from_points(points: Vec<V>) -> Result<Self, StepError>;
}

/// Sides of the prism [`ConvexHull3D::prism`] seals.
pub const PRISM_SIDES: u32 = 24;
const STEP: f32 = std::f32::consts::TAU / PRISM_SIDES as f32;

impl AddedHulls for ConvexHull3D {
    fn prism(radius: f32, half_height: f32) -> Result<Self, StepError> {
        valid(
            radius.is_finite() && radius > 0. && half_height.is_finite() && half_height > 0.,
            "invalid prism dimensions. Supply a positive finite radius and half-height",
        )?;
        let mut vertices = Vec::with_capacity((PRISM_SIDES * 2) as usize);
        for y in [-half_height, half_height] {
            for i in 0..PRISM_SIDES {
                let (sine, cosine) = sin_cos(i as f32 * STEP);
                vertices.push(V::new(radius * cosine, y, radius * sine));
            }
        }
        let n = PRISM_SIDES;
        let mut faces = vec![(0..n).collect(), (n..2 * n).rev().collect()];
        for i in 0..n {
            let j = (i + 1) % n;
            faces.push(vec![i, i + n, j + n, j]);
        }
        Self::seal(vertices, faces).map_err(|_| StepError::Invalid(
            "prism faces collapse or overflow. Rescale the radius and half-height to resolved local lengths",
        ))
    }

    fn from_points(points: Vec<V>) -> Result<Self, StepError> {
        build(
            points,
            #[cfg(test)]
            &mut Work::default(),
        )
    }
}

const MAX_POINTS: u32 = 64;
const MAX_FACES: u32 = 64;
const EPS: f64 = 1e-12;
type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    std::array::from_fn(|i| a[i] - b[i])
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross([x, y, z]: P, [a, b, c]: P) -> P {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}

#[cfg(test)]
#[derive(Debug, Default)]
struct Work {
    triples: u64,
    sides: u64,
    masks: u64,
    turns: u64,
}

fn build(mut input: Vec<V>, #[cfg(test)] work: &mut Work) -> Result<ConvexHull3D, StepError> {
    capacity("point hull points", input.len() as u64, MAX_POINTS)?;
    for point in &mut input {
        *point = check_vec3(*point)
            .map_err(|_| StepError::Invalid("nonfinite hull point. Supply finite coordinates"))?;
    }
    sort_by(&mut input, |a, b| {
        a.x.total_cmp(&b.x)
            .then(a.y.total_cmp(&b.y))
            .then(a.z.total_cmp(&b.z))
            .is_lt()
    });
    input.dedup();
    valid(
        input.len() >= 4,
        "too few distinct hull points. Supply four distinct points spanning a volume",
    )?;
    let wide = |v: &V| [v.x, v.y, v.z].map(f64::from);
    let lo = input.iter().fold(wide(&input[0]), |m, v| {
        std::array::from_fn(|i| m[i].min(wide(v)[i]))
    });
    let hi = input.iter().fold(wide(&input[0]), |m, v| {
        std::array::from_fn(|i| m[i].max(wide(v)[i]))
    });
    let scale = sub(hi, lo).into_iter().fold(0., f64::max);
    let points: Vec<_> = input
        .iter()
        .map(|v| sub([v.x, v.y, v.z].map(f64::from), lo).map(|x| x / scale))
        .collect();

    let mut faces = Vec::new();
    let mut held = Vec::new();
    for i in 0..points.len() {
        for j in i + 1..points.len() {
            for k in j + 1..points.len() {
                #[cfg(test)]
                {
                    work.triples += 1;
                }
                let Some((mask, normal)) = plane(
                    &points,
                    [i, j, k],
                    #[cfg(test)]
                    work,
                ) else {
                    continue;
                };
                if held.iter().any(|&old| {
                    #[cfg(test)]
                    {
                        work.masks += 1;
                    }
                    old == mask
                }) {
                    continue;
                }
                capacity("point hull faces", held.len() as u64 + 1, MAX_FACES)?;
                let face = outline(
                    &points,
                    mask,
                    normal,
                    #[cfg(test)]
                    work,
                );
                valid(
                    face.len() >= 3,
                    "degenerate point hull. Supply a resolved three-dimensional volume",
                )?;
                held.push(mask);
                faces.push(face);
            }
        }
    }
    valid(
        faces.len() >= 4,
        "degenerate point hull. Supply a resolved three-dimensional volume",
    )?;
    sort(&mut faces);
    let used = faces
        .iter()
        .flatten()
        .fold(0u64, |mask, &i| mask | (1 << i));
    let vertices = input
        .into_iter()
        .enumerate()
        .filter_map(|(i, v)| (used & (1 << i) != 0).then_some(v))
        .collect();
    for i in faces.iter_mut().flatten() {
        *i = (used & ((1 << *i) - 1)).count_ones();
    }
    ConvexHull3D::seal(vertices, faces).map_err(|_| {
        StepError::Invalid("degenerate point hull. Supply a resolved three-dimensional volume")
    })
}

fn plane(points: &[P], [i, j, k]: [usize; 3], #[cfg(test)] work: &mut Work) -> Option<(u64, P)> {
    let a = points[i];
    let n = cross(sub(points[j], a), sub(points[k], a));
    let length = dot(n, n).sqrt();
    if length <= EPS {
        return None;
    }
    let n = n.map(|x| x / length);
    let (mut mask, mut positive, mut negative) = (0, false, false);
    for (i, &p) in points.iter().enumerate() {
        #[cfg(test)]
        {
            work.sides += 1;
        }
        let offset = dot(n, sub(p, a));
        positive |= offset > EPS;
        negative |= offset < -EPS;
        if positive && negative {
            return None;
        }
        if offset.abs() <= EPS {
            mask |= 1 << i;
        }
    }
    if negative {
        Some((mask, n))
    } else if positive {
        Some((mask, n.map(|x| -x)))
    } else {
        None
    }
}

fn outline(points: &[P], mask: u64, normal: P, #[cfg(test)] work: &mut Work) -> Vec<u32> {
    let normal_axis = (0..3)
        .max_by(|&a, &b| normal[a].abs().total_cmp(&normal[b].abs()))
        .unwrap();
    let x = (normal_axis + 1) % 3;
    let y = (normal_axis + 2) % 3;
    let mut ids: Vec<_> = (0..points.len())
        .filter(|&i| mask & (1 << i) != 0)
        .collect();
    sort_by(&mut ids, |&a, &b| {
        points[a][x]
            .total_cmp(&points[b][x])
            .then(points[a][y].total_cmp(&points[b][y]))
            .then(a.cmp(&b))
            .is_lt()
    });

    let half = |ids: &[usize], #[cfg(test)] work: &mut Work| {
        let mut out = Vec::new();
        for &c in ids {
            while let [.., a, b] = out.as_slice() {
                #[cfg(test)]
                {
                    work.turns += 1;
                }
                let ab = sub(points[*b], points[*a]);
                let ac = sub(points[c], points[*a]);
                if ab[x] * ac[y] - ab[y] * ac[x] > EPS {
                    break;
                }
                out.pop();
            }
            out.push(c);
        }
        // The other half starts at the last vertex.
        out.pop();
        out
    };
    let mut face = half(
        &ids,
        #[cfg(test)]
        work,
    );
    ids.reverse();
    face.extend(half(
        &ids,
        #[cfg(test)]
        work,
    ));
    if normal[normal_axis] < 0. {
        face.reverse();
    }
    if let Some((at, _)) = face.iter().enumerate().min_by_key(|(_, i)| **i) {
        face.rotate_left(at);
    }
    face.into_iter().map(|i| i as u32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counted(n: usize, repeat: bool) -> Work {
        let mut input: Vec<_> = (0..8)
            .map(|i| {
                V::new(
                    if i & 1 == 0 { -1. } else { 1. },
                    if i & 2 == 0 { -1. } else { 1. },
                    if i & 4 == 0 { -1. } else { 1. },
                )
            })
            .collect();
        input.extend((8..n).map(|i| V::new(i as f32 / 128., 0.2, 0.3)));
        let before = std::time::Instant::now();
        let mut work = Work::default();
        let got = build(input.clone(), &mut work).unwrap();
        if repeat {
            // A redundant second hull for the same input must exceed one call's work.
            assert_eq!(build(input, &mut work).unwrap(), got);
        }
        println!("{n} point inputs: {work:?}, {:?}", before.elapsed());
        work
    }

    fn in_law(n: u64, work: Work) -> bool {
        let triples = n * (n - 1) * (n - 2) / 6;
        work.triples == triples
            && work.sides <= n * triples
            && work.masks <= u64::from(MAX_FACES) * triples
            && work.turns <= 4 * n * u64::from(MAX_FACES)
    }

    #[test]
    #[ignore = "the hull point-classification law runs hourly"]
    fn one_hull_stays_inside_the_point_classification_law() {
        for n in [8, 64] {
            assert!(in_law(n as u64, counted(n, false)));
            assert!(!in_law(n as u64, counted(n, true)));
        }
    }
}
