use super::*;
pub(super) type Metas = ManifoldMetas3D;
use exact_game_spatial::Aabb;
pub(crate) trait Narrow {
    fn narrow(
        &self,
        k: ManifoldKey,
        a: &geometry::Part,
        b: &geometry::Part,
        control: (V, f32),
        s: &mut geometry::GeoScratch,
    ) -> Patch;
}
impl Narrow for () {
    fn narrow(
        &self,
        _k: ManifoldKey,
        a: &geometry::Part,
        b: &geometry::Part,
        (last, slop): (V, f32),
        s: &mut geometry::GeoScratch,
    ) -> Patch {
        geometry::contact(a, b, last, slop, s)
    }
}
impl<R: exact_game_physics_sources::SourceKind> Narrow for contact_world::Terrain<'_, R> {
    fn narrow(
        &self,
        k: ManifoldKey,
        a: &geometry::Part,
        b: &geometry::Part,
        control: (V, f32),
        s: &mut geometry::GeoScratch,
    ) -> Patch {
        geometry::source_contact(ground::Ground::surface_end(self, k), a, b, control, s)
    }
}
pub(super) fn query(_w: &World, d: &Derived, b: Aabb, visit: impl FnMut(u32)) {
    d.tree.query(b, visit);
}
pub(super) fn run(
    w: &mut World,
    ground: &mut impl ground::Ground,
) -> Result<StepReport, StepError> {
    check_subnormals()?;
    if !Physics3D::initialised(w) {
        return Err(StepError::Invalid("physics resources not set"));
    }
    step::with_ground(w, &mut (), ground)
}

use exact_game_physics_sources::{rigid::PartFeature, Faces};
pub(super) type Names = Vec<[PartFeature; 7]>;
pub(super) fn surface(data: Faces) -> Result<Vec<(Geometry, Names)>, StepError> {
    let geom = Geometry::source_patch(&data.triangles)?;
    Ok(vec![(
        geom,
        data.triangles.into_iter().map(|t| t.features).collect(),
    )])
}
pub(super) fn feature(names: &Names, raw: u32) -> u32 {
    names[(raw / 7) as usize][(raw % 7) as usize].ordinal
}
pub(super) fn empty(w: &World, id: Entity, body: Body) -> Result<Proxy, StepError> {
    let parts = Geometry::read(None, w, id, body.id.to_entity())?;
    Ok(Proxy {
        id: EntityKey::from_entity(id),
        body,
        collider: None,
        material: Default::default(),
        rolling: 0.,
        core_reach: 0.,
        bound: bounds(&[body.p], 0.),
        placed: parts.clone(),
        parts,
        inputs: inputs::Inputs::read(w, id, body.id.to_entity(), Pose::IDENTITY),
    })
}
pub(super) fn geometry(p: &mut Proxy, g: Geometry) {
    p.collider.as_mut().unwrap().offset = g.source_offset();
    p.core_reach = g.turn(vec3(p.body.mass.local_centre));
    p.body.radius = g.reach(vec3(p.body.mass.local_centre));
    p.placed = g.placed(&p.body);
    p.parts = g;
}
pub(super) fn intersects(p: &Proxy, i: usize, b: Aabb, slop: f32) -> bool {
    p.placed.cluster_intersects(i, b, slop)
}
pub(super) fn terrain(p: &Proxy) -> bool {
    p.parts.len() != 0 && p.parts.part(0).is_mesh()
}
pub(super) fn direction(v: Vec3) -> V {
    v
}
pub(super) fn acceleration(d: &Derived) -> V {
    vec3(d.settings.unwrap().1.acceleration)
}
pub(super) fn held(w: &World, k: ManifoldKey) -> bool {
    w.resource::<ManifoldMetas3D>().0.get(&k).is_some()
}

pub(super) fn embedded(b: Aabb, src: &Proxy, other: &Proxy, slop: f32) -> Result<bool, StepError> {
    let mut c = exact_game_collide::Collider::new(exact_game_collide::Shape::Box {
        half: (b.max - b.min) * 0.5,
    });
    c.offset = (b.max + b.min) * 0.5;
    let g = Geometry::from_shape(c, None, None, MotionKind::STATIC)?.placed(&src.body);
    let mut scratch = geometry::GeoScratch::default();
    Ok((0..other.placed.len()).any(|i| {
        geometry::contact(
            &g.part(0),
            &other.placed.part(i),
            V::ZERO,
            slop,
            &mut scratch,
        )
        .nearest()
        .is_some_and(|p| p.0 < -slop)
    }))
}

pub(super) fn merge<'a>(
    _: &mut Patch,
    _: impl Iterator<Item = (&'a Proxy, &'a Names)>,
    _: usize,
    _: &Proxy,
    _: usize,
    _: V,
    _: V,
) {
}
