//! The draw record and optional placement selected for a solids producer.
use super::*;
use exact_game_render_core::Record;

pub(super) trait ShapeOrder {
    fn install(&mut self, _r: &mut Registrar<'_>, _shapes: &[(Shape, Held)], _sockets: bool) {}
    fn models(&self, _s: &mut models::State, _r: &mut Registrar<'_>) {}
    fn put(
        &self,
        out: &mut Records<'_>,
        at: (&Owner, u32),
        shape: u32,
        pose: Pose,
        draw: Draw,
        old: Option<Record>,
    );
}

impl ShapeOrder for () {
    fn put(
        &self,
        out: &mut Records<'_>,
        (owner, part): (&Owner, u32),
        _: u32,
        _: Pose,
        draw: Draw,
        old: Option<Record>,
    ) {
        if old.is_none_or(|r| (r.payload, r.words, r.sort) != (draw.payload, draw.words, draw.sort))
        {
            out.set(owner, part, draw);
        }
    }
}
