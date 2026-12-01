use super::*;
pub(super) type Metas = ManifoldMetas2D;
use exact_game_spatial::Aabb;
pub(crate) trait Narrow {
    fn narrow<const SWEEP: bool>(
        &self,
        k: ManifoldKey,
        a: &geometry::Hull,
        b: &geometry::Hull,
        approach: V,
    ) -> Patch;
}
impl Narrow for () {
    fn narrow<const SWEEP: bool>(
        &self,
        _k: ManifoldKey,
        a: &geometry::Hull,
        b: &geometry::Hull,
        approach: V,
    ) -> Patch {
        if SWEEP {
            geometry::sweep_patch(a, b, approach)
        } else {
            geometry::patch(a, b, approach)
        }
    }
}
impl<R: exact_game_physics_sources::SourceKind> Narrow for contact_world::Terrain<'_, R> {
    fn narrow<const SWEEP: bool>(
        &self,
        k: ManifoldKey,
        a: &geometry::Hull,
        b: &geometry::Hull,
        approach: V,
    ) -> Patch {
        match ground::Ground::surface_end(self, k) {
            Some(end) => geometry::obstacle(a, b, approach, end, SWEEP),
            None => ().narrow::<SWEEP>(k, a, b, approach),
        }
    }
}
pub(super) fn query(w: &World, d: &Derived, b: Aabb, visit: impl FnMut(u32)) {
    let mut visit = visit;
    d.grid.query(w, b, |e| visit(e.index));
}
pub(super) fn run(
    w: &mut World,
    ground: &mut impl ground::Ground,
) -> Result<StepReport, StepError> {
    step::with_ground(w, ground)
}

use exact_game_physics_sources::{
    rigid::{PartFeature, Segment},
    Faces,
};
pub(super) type Names = [PartFeature; 2];
pub(super) fn surface(mut data: Faces) -> Result<Vec<(Geometry, Names)>, StepError> {
    let s = data.segments[0];
    let d = vec2(s.ends[1]) - vec2(s.ends[0]);
    data.segments
        .sort_unstable_by(|a, b| vec2(a.ends[0]).dot(d).total_cmp(&vec2(b.ends[0]).dot(d)));
    let mut spans = Vec::new();
    let mut united = data.segments[0];
    for s in &data.segments[1..] {
        if united.ends[1] != s.ends[0] {
            spans.push((Geometry::source_segment(united), united.corners));
            united = *s;
            continue;
        }
        united = Segment {
            ends: [united.ends[0], s.ends[1]],
            ghosts: [united.ghosts[0], s.ghosts[1]],
            corners: [united.corners[0], s.corners[1]],
            ..united
        };
    }
    spans.push((Geometry::source_segment(united), united.corners));
    Ok(spans)
}
pub(super) fn feature(names: &Names, raw: u32) -> u32 {
    names
        .get(raw as usize)
        .map_or(PartFeature::FACE, |v| v.ordinal)
}
pub(super) fn empty(w: &World, id: Entity, body: Body) -> Result<Proxy, StepError> {
    let parts = Geometry::default();
    Ok(Proxy {
        id: EntityKey::from_entity(id),
        body,
        collider: None,
        material: Default::default(),
        rolling: 0.,
        source: None,
        bound: bounds(&[body.p], 0.),
        placed: parts.clone(),
        parts,
        inputs: inputs::Inputs::read(w, id, body.id.to_entity(), Pose::IDENTITY),
    })
}
pub(super) fn geometry(p: &mut Proxy, g: Geometry) {
    p.body.radius = g.reach(vec2(p.body.mass.local_centre));
    p.placed = g.placed(&p.body);
    p.parts = g;
}
pub(super) fn intersects(p: &Proxy, i: usize, b: Aabb, slop: f32) -> bool {
    p.placed.part(i).bounds(slop).intersects(&b)
}
pub(super) fn terrain(p: &Proxy) -> bool {
    p.parts.len() != 0 && p.parts.part(0).is_segment()
}
pub(super) fn direction(v: Vec3) -> V {
    xy(v)
}
pub(super) fn acceleration(d: &Derived) -> V {
    vec2(d.settings.unwrap().1.acceleration)
}
pub(super) fn held(w: &World, k: ManifoldKey) -> bool {
    w.resource::<ManifoldMetas2D>().0.get(&k).is_some()
}

pub(super) fn embedded(b: Aabb, src: &Proxy, other: &Proxy, slop: f32) -> Result<bool, StepError> {
    let mut c = exact_game_collide::Collider::new(exact_game_collide::Shape::Box {
        half: (b.max - b.min) * 0.5,
    });
    c.offset = (b.max + b.min) * 0.5;
    let g = Geometry::from_shape(c, None, None)?.placed(&src.body);

    Ok((0..other.placed.len()).any(|i| {
        patch(&g.part(0), &other.placed.part(i), V::ZERO)
            .nearest()
            .is_some_and(|p| p.0 < -slop)
    }))
}

/// Fold the witnesses of disjoint collinear runs onto the one patch row.
/// A corner can have its own normal. Keep the deepest such contact, and
/// the two tangent extremes of equal-normal face contacts.
pub(super) fn merge<'a>(
    p: &mut Patch,
    peers: impl Iterator<Item = (&'a Proxy, &'a Names)>,
    end: usize,
    other: &Proxy,
    j: usize,
    last: V,
    shift: V,
) {
    for (src, names) in peers {
        let (a, b, i, j) = if end == 0 {
            (src, other, 0, j)
        } else {
            (other, src, j, 0)
        };
        let sample =
            |a: &geometry::Hull, b: &geometry::Hull| geometry::obstacle(a, b, last, end, false);
        let mut next = if shift == V::ZERO {
            sample(&a.placed.part(i), &b.placed.part(j))
        } else {
            let (ga, ia) = a.parts.placed_about(&a.body, i, shift);
            let (gb, ib) = b.parts.placed_about(&b.body, j, shift);
            sample(&ga.part(ia), &gb.part(ib))
        };
        let Some((dist, _)) = next.nearest() else {
            continue;
        };
        for w in &mut next.points[..next.count] {
            w.feature[end] = feature(names, w.feature[end]);
        }
        let Some((old, _)) = p.nearest() else {
            *p = next;
            continue;
        };
        if p.n != next.n || (dist - old).abs() > 1e-5 {
            if dist < old {
                *p = next;
            }
            continue;
        }
        let t = tangent_2d(p.n);
        let mut points = p.points[..p.count].iter().chain(&next.points[..next.count]);
        let first = *points.next().unwrap();
        let (mut lo, mut hi) = (first, first);
        for &w in points {
            if w.a.dot(t) < lo.a.dot(t) {
                lo = w;
            }
            if w.a.dot(t) > hi.a.dot(t) {
                hi = w;
            }
        }
        p.points = [lo, hi];
        p.count = 1 + usize::from(lo.a.dot(t) < hi.a.dot(t));
    }
}
