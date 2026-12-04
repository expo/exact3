use super::*;

pub(super) fn plane(poly: &mut Vec<V>, buffer: &mut Vec<V>, origin: V, inward: V) {
    if let &[a, b, c, d] = poly.as_slice() {
        let points = [a, b, c, d];
        let distances = points.map(|p| inward.dot(p - origin));
        if distances.iter().all(|&d| d >= 0.) {
            return;
        }
        buffer.clear();
        let mut last = 3;
        for i in 0..4 {
            let (before, now) = (distances[last], distances[i]);
            if (now < 0.) != (before < 0.) {
                buffer.push(points[last] + (points[i] - points[last]) * (before / (before - now)));
            }
            if now >= 0. {
                buffer.push(points[i]);
            }
            last = i;
        }
        std::mem::swap(poly, buffer);
        return;
    }
    buffer.clear();
    let Some(&mut_last) = poly.last() else { return };
    let mut last = mut_last;
    let mut d = inward.dot(last - origin);
    for &p in poly.iter() {
        let now = inward.dot(p - origin);
        if (now < 0.) != (d < 0.) {
            buffer.push(last + (p - last) * (d / (d - now)));
        }
        if now >= 0. {
            buffer.push(p)
        }
        last = p;
        d = now;
    }
    std::mem::swap(poly, buffer);
}
/// The two free coordinates decide a clipped box witness's feature. All
/// witnesses on the face share its projection axes and fixed vertex bit.
struct BoxFace {
    centre: V,
    axes: [V; 2],
    half: [f32; 2],
    bits: [u32; 2],
    face: u32,
}

impl BoxFace {
    #[inline(always)]
    fn new(g: &Geometry, h: V, face: usize) -> Self {
        let face = face.min(5);
        let [i, j] = match face / 2 {
            0 => [1, 2],
            1 => [0, 2],
            _ => [0, 1],
        };
        let half = array(h);
        Self {
            centre: g.centre,
            axes: [g.axes[i], g.axes[j]],
            half: [half[i], half[j]],
            bits: [1 << i, 1 << j],
            face: face as u32,
        }
    }

    #[inline(always)]
    fn feature(&self, p: V) -> u32 {
        let d = p - self.centre;
        let normal_bit = 1 << (self.face / 2);
        let mut fixed = normal_bit;
        let mut vertex = (self.face % 2) * normal_bit;
        for i in 0..2 {
            let coord = self.axes[i].dot(d);
            if (coord.abs() - self.half[i]).abs() <= 1e-5 {
                fixed |= self.bits[i];
                if coord > 0. {
                    vertex |= self.bits[i];
                }
            }
        }
        match fixed {
            7 => vertex,
            6 => 0x40000000 | (vertex >> 1),
            5 => 0x40000004 | ((vertex & 1) | ((vertex & 4) >> 1)),
            3 => 0x40000008 | (vertex & 3),
            _ => 0x80000000 | self.face,
        }
    }
}

pub(super) fn feature(g: &Geometry, face: usize, p: V) -> u32 {
    if let Kind::Box(h) = g.kind {
        return BoxFace::new(g, h, face).feature(p);
    }
    let ids = g.face(face);
    let eps = 1e-10;
    for &i in ids {
        if (g.point(i) - p).length_squared() <= eps {
            return i;
        }
    }
    for (j, &i) in ids.iter().enumerate() {
        let k = ids[(j + 1) % ids.len()];
        let (a, b) = (g.point(i), g.point(k));
        if (b - a).cross(p - a).length_squared() <= eps * (b - a).length_squared() {
            let id = g
                .edges()
                .iter()
                .position(|e| (e[0] == i && e[1] == k) || (e[0] == k && e[1] == i))
                .unwrap();
            return 0x40000000 | id as u32;
        }
    }
    0x80000000 | face as u32
}
#[cfg_attr(target_arch = "wasm32", inline)]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn box_face_pts(g: &Geometry, h: V, face: usize) -> [V; 4] {
    let (ex, ey, ez) = (g.axes[0] * h.x, g.axes[1] * h.y, g.axes[2] * h.z);
    let ids = g.face(face.min(5));
    let mut out = [V::ZERO; 4];
    for i in 0..4 {
        let id = ids[i];
        let vx = if id & 1 == 0 { -ex } else { ex };
        let vy = if id & 2 == 0 { -ey } else { ey };
        let vz = if id & 4 == 0 { -ez } else { ez };
        out[i] = g.centre + (vx + vy + vz);
    }
    out
}

#[cold]
#[inline(never)]
fn plane_stack_many(pts: &mut [V; 12], count: usize, origin: V, inward: V) -> Option<usize> {
    let mut buf = [V::ZERO; 12];
    let mut out = 0usize;
    let mut last = pts[count - 1];
    let mut d = inward.dot(last - origin);
    for &p in &pts[..count] {
        let now = inward.dot(p - origin);
        if (now < 0.) != (d < 0.) {
            if out >= buf.len() {
                return None;
            }
            buf[out] = last + (p - last) * (d / (d - now));
            out += 1;
        }
        if now >= 0. {
            if out >= buf.len() {
                return None;
            }
            buf[out] = p;
            out += 1;
        }
        last = p;
        d = now;
    }
    pts[..out].copy_from_slice(&buf[..out]);
    Some(out)
}

#[cfg_attr(target_arch = "wasm32", inline)]
#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
fn plane_stack(pts: &mut [V; 12], count: &mut usize, origin: V, inward: V) -> bool {
    let n = *count;
    if n == 0 {
        return true;
    }
    if n == 4 {
        let points = [pts[0], pts[1], pts[2], pts[3]];
        let distances = points.map(|p| inward.dot(p - origin));
        if distances.iter().all(|&d| d >= 0.) {
            return true;
        }
        let mut out = 0usize;
        let mut last = 3;
        for i in 0..4 {
            let (before, now) = (distances[last], distances[i]);
            if (now < 0.) != (before < 0.) {
                pts[out & 7] =
                    points[last] + (points[i] - points[last]) * (before / (before - now));
                out += 1;
            }
            if now >= 0. {
                pts[out & 7] = points[i];
                out += 1;
            }
            last = i;
        }
        *count = out;
        return true;
    }
    let Some(out) = plane_stack_many(pts, n, origin, inward) else {
        return false;
    };
    *count = out;
    true
}

pub(super) fn box_faces(
    a: &Geometry,
    ha: V,
    face: usize,
    b: &Geometry,
    hb: V,
    n: V,
    s: &mut GeoScratch,
) -> Patch {
    let face = face.min(5);
    let inc = b.box_incident(n).min(5);
    let mut pts = [V::ZERO; 12];
    let fb = box_face_pts(b, hb, inc);
    pts[0] = fb[0];
    pts[1] = fb[1];
    pts[2] = fb[2];
    pts[3] = fb[3];
    let mut count = 4usize;
    let face_a = box_face_pts(a, ha, face);
    for j in 0..4 {
        let p = face_a[j];
        if !plane_stack(&mut pts, &mut count, p, n.cross(face_a[(j + 1) & 3] - p)) {
            return faces_slow(a, face, b, n, s, inc);
        }
    }
    if count == 0 || count > 8 {
        return box_faces_edge(a, ha, face, b, hb, n, inc, &pts[..count], face_a[0]);
    }
    let origin = face_a[0];
    let first = BoxFace::new(a, ha, face);
    let second = BoxFace::new(b, hb, inc);
    let mut witnesses = [Witness::default(); 8];
    for i in 0..count {
        let q = pts[i & 7];
        let p = q - n * n.dot(q - origin);
        witnesses[i & 7] = Witness {
            a: p,
            b: q,
            feature: [first.feature(p), second.feature(q)],
        };
    }
    reduce(n, &mut witnesses[..count])
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn box_faces_edge(
    a: &Geometry,
    ha: V,
    face: usize,
    b: &Geometry,
    hb: V,
    n: V,
    inc: usize,
    pts: &[V],
    origin: V,
) -> Patch {
    if pts.is_empty() {
        let i = a.support(n);
        let j = b.support(-n);
        return Patch::single(n, a.point(i), b.point(j), [i, j]);
    }
    let first = BoxFace::new(a, ha, face);
    let second = BoxFace::new(b, hb, inc);
    let mut out = [Witness::default(); 12];
    let len = pts.len().min(out.len());
    for (i, &q) in pts[..len].iter().enumerate() {
        let p = q - n * n.dot(q - origin);
        out[i] = Witness {
            a: p,
            b: q,
            feature: [first.feature(p), second.feature(q)],
        };
    }
    reduce(n, &mut out[..len])
}

#[cold]
#[inline(never)]
fn faces_slow(
    a: &Geometry,
    face: usize,
    b: &Geometry,
    n: V,
    s: &mut GeoScratch,
    inc: usize,
) -> Patch {
    s.clip.clear();
    if let Kind::Box(hb) = &b.kind {
        s.clip.extend_from_slice(&box_face_pts(b, *hb, inc));
    } else {
        s.clip.extend(b.face(inc).iter().map(|&id| b.point(id)));
    }
    let a_box = if let Kind::Box(ha) = &a.kind {
        Some(box_face_pts(a, *ha, face))
    } else {
        None
    };
    let ids = a.face(face);
    let len = ids.len();
    let corner = |k: usize| match &a_box {
        Some(pts) => pts[k],
        None => a.point(ids[k]),
    };
    for j in 0..len {
        let p = corner(j);
        plane(
            &mut s.clip,
            &mut s.buffer,
            p,
            n.cross(corner((j + 1) % len) - p),
        );
    }
    if s.clip.is_empty() {
        let i = a.support(n);
        let j = b.support(-n);
        return Patch::single(n, a.point(i), b.point(j), [i, j]);
    }
    let origin = corner(0);
    s.points.clear();
    if let (Kind::Box(ha), Kind::Box(hb)) = (&a.kind, &b.kind) {
        let first = BoxFace::new(a, *ha, face);
        let second = BoxFace::new(b, *hb, inc);
        for &q in &s.clip {
            let p = q - n * n.dot(q - origin);
            s.points.push(Witness {
                a: p,
                b: q,
                feature: [first.feature(p), second.feature(q)],
            });
        }
    } else {
        for &q in &s.clip {
            let p = q - n * n.dot(q - origin);
            s.points.push(Witness {
                a: p,
                b: q,
                feature: [feature(a, face, p), feature(b, inc, q)],
            });
        }
    }
    reduce(n, &mut s.points)
}

pub(super) fn faces(a: &Geometry, face: usize, b: &Geometry, n: V, s: &mut GeoScratch) -> Patch {
    if let (Kind::Box(ha), Kind::Box(hb)) = (&a.kind, &b.kind) {
        return box_faces(a, *ha, face, b, *hb, n, s);
    }
    let inc = b.incident(n);
    faces_slow(a, face, b, n, s, inc)
}
pub(super) fn reduce(n: V, v: &mut [Witness]) -> Patch {
    let convex_quad = v.len() == 4 && {
        let t0 = (v[1].a - v[0].a).cross(v[2].a - v[1].a).dot(n);
        let t1 = (v[2].a - v[1].a).cross(v[3].a - v[2].a).dot(n);
        let t2 = (v[3].a - v[2].a).cross(v[0].a - v[3].a).dot(n);
        let t3 = (v[0].a - v[3].a).cross(v[1].a - v[0].a).dot(n);
        (t0 > 1e-12 && t1 > 1e-12 && t2 > 1e-12 && t3 > 1e-12)
            || (t0 < -1e-12 && t1 < -1e-12 && t2 < -1e-12 && t3 < -1e-12)
    };
    if convex_quad {
        let key = |w: Witness| (u64::from(w.feature[0]) << 32) | u64::from(w.feature[1]);
        let mut keys = [key(v[0]), key(v[1]), key(v[2]), key(v[3])];
        if keys[0] != keys[1]
            && keys[0] != keys[2]
            && keys[0] != keys[3]
            && keys[1] != keys[2]
            && keys[1] != keys[3]
            && keys[2] != keys[3]
        {
            let mut pts = [v[0], v[1], v[2], v[3]];
            macro_rules! swap_net {
                ($i:expr, $j:expr) => {
                    if keys[$j] < keys[$i] {
                        keys.swap($i, $j);
                        pts.swap($i, $j);
                    }
                };
            }
            swap_net!(0, 1);
            swap_net!(2, 3);
            swap_net!(0, 2);
            swap_net!(1, 3);
            swap_net!(1, 2);
            return Patch {
                n,
                count: 4,
                points: pts,
                ..Default::default()
            };
        }
    }
    reduce_slow(n, v, convex_quad)
}

#[cold]
#[inline(never)]
fn reduce_slow(n: V, v: &mut [Witness], convex_quad: bool) -> Patch {
    let depth = |p: &Witness| (p.b - p.a).dot(n);
    insertion_sort(v, |a, b| {
        a.feature
            .cmp(&b.feature)
            .then_with(|| norm_zero(depth(a)).total_cmp(&norm_zero(depth(b))))
            .then_with(|| norm_zero(a.a.x).total_cmp(&norm_zero(b.a.x)))
            .then_with(|| norm_zero(a.a.y).total_cmp(&norm_zero(b.a.y)))
            .then_with(|| norm_zero(a.a.z).total_cmp(&norm_zero(b.a.z)))
            .is_lt()
    });
    let mut count = 0;
    for i in 0..v.len() {
        if count == 0 || v[count - 1].feature != v[i].feature {
            v[count] = v[i];
            count += 1
        }
    }
    let v = &v[..count];
    let mut p = Patch {
        n,
        ..Default::default()
    };
    if convex_quad && count == 4 {
        p.points.copy_from_slice(v);
        p.count = 4;
        return p;
    }
    if v.is_empty() {
        return p;
    }
    let choose = |score: &dyn Fn(&Witness) -> f32| {
        v.iter()
            .rev()
            .max_by(|a, b| norm_zero(score(a)).total_cmp(&norm_zero(score(b))))
            .copied()
            .unwrap()
    };
    let a = choose(&|p| -depth(p));
    p.points[0] = a;
    p.count = 1;
    let d = |q: &Witness| (q.a - a.a).cross(n).length_squared();
    let b = choose(&d);
    if d(&b) <= 1e-14 {
        return p;
    }
    p.points[1] = b;
    p.count = 2;
    let area = |a: V, b: V, c: V| (b - a).cross(c - a).dot(n);
    let c = choose(&|p| area(a.a, b.a, p.a).abs());
    let sign = area(a.a, b.a, c.a);
    if sign.abs() > 1e-12 {
        p.points[2] = c;
        p.count = 3;
        let gain = |q: &Witness| {
            [(a, b), (b, c), (c, a)]
                .iter()
                .map(|(i, j)| (-sign.signum() * area(i.a, j.a, q.a)).max(0.))
                .sum::<f32>()
        };
        let d = choose(&gain);
        if gain(&d) > 1e-12 && !p.points[..3].iter().any(|p| p.feature == d.feature) {
            p.points[3] = d;
            p.count = 4;
        }
    }
    by_feature(&mut p.points[..p.count]);
    p
}
