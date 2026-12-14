use super::*;
use exact_game_render_core::{BoundId, Record};

struct Culling {
    cell: f32,
    sockets: bool,
    shapes: Vec<BoundId>,
}

impl ShapeOrder for Culling {
    fn install(&mut self, r: &mut Registrar<'_>, shapes: &[(Shape, Held)], sockets: bool) {
        self.sockets = sockets;
        r.spatial_cull(self.cell);
        for (_, held) in shapes {
            self.shapes.push(r.bound(held.bounds.0, held.bounds.1));
        }
    }
    fn models(&self, s: &mut models::State, r: &mut Registrar<'_>) {
        models::register_bounds(s, r);
    }
    fn put(
        &self,
        out: &mut Records<'_>,
        (owner, part): (&Owner, u32),
        shape: u32,
        pose: Pose,
        draw: Draw,
        old: Option<Record>,
    ) {
        let bound = (part != STAND_PART || !self.sockets).then(|| self.shapes[shape as usize]);
        put(out, (owner, part), bound, pose, draw, old);
    }
}

pub(super) fn put(
    out: &mut Records<'_>,
    (owner, part): (&Owner, u32),
    bound: Option<BoundId>,
    pose: Pose,
    mut draw: Draw,
    old: Option<Record>,
) {
    if let Some(id) = bound {
        draw.sort = out.spatial_key(id, pose, draw.sort);
    }
    if old.is_none_or(|r| (r.sort, r.words, r.payload) != (draw.sort, draw.words, draw.payload)) {
        out.set(owner, part, draw);
        out.bound_part(owner, part, bound);
    }
}

impl<M: models::Mode> Solids<M> {
    /// Enables chunk frustum culling with 16-metre spatial cells before registration.
    pub fn cull(&mut self) {
        self.cull_cell(16.0);
    }

    /// Enables chunk frustum culling. Refuses a nonpositive or nonfinite cell width.
    pub fn cull_cell(&mut self, metres: f32) {
        assert!(self.drawn.is_none(), "enable culling before registration");
        assert!(
            metres.is_finite() && metres > 0.0,
            "give a positive finite cell width"
        );
        self.shape_order = Box::new(Culling {
            cell: metres,
            sockets: false,
            shapes: Vec::new(),
        });
    }
}
