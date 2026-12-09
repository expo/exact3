use super::*;
/// An optional outer outline on a [`Shape`], extending outward from the fill edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outline {
    pub width: f32,
    pub colour: [u8; 4],
}
/// The geometry of a [`Shape`] look.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum ShapeKind {
    Circle {
        radius: f32,
    },
    Ring {
        radius: f32,
        width: f32,
    },
    /// Counter-clockwise arc in radians, wrapping across zero.
    Arc {
        radius: f32,
        width: f32,
        from: f32,
        to: f32,
    },
    Box {
        half: Vec2,
        corner: f32,
    },
    /// Butt-capped segment; a zero-length one is a circular dot.
    Line {
        to: Vec2,
        width: f32,
    },
    /// Round-capped segment.
    Capsule {
        to: Vec2,
        radius: f32,
    },
}
/// A signed-distance shape drawn without a texture, antialiased over one pixel.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Shape {
    pub kind: ShapeKind,
    pub fill: [u8; 4],
    pub outline: Option<Outline>,
    pub layer: i16,
    pub order: Order,
    pub blend: Blend,
}
impl Shape {
    pub fn new(kind: ShapeKind, fill: [u8; 4]) -> Shape {
        Shape {
            kind,
            fill,
            outline: None,
            layer: 0,
            order: Order::Key(0),
            blend: Blend::Opaque,
        }
    }
    pub fn circle(radius: f32, fill: [u8; 4]) -> Shape {
        Shape::new(ShapeKind::Circle { radius }, fill)
    }
    pub fn ring(radius: f32, width: f32, fill: [u8; 4]) -> Shape {
        Shape::new(ShapeKind::Ring { radius, width }, fill)
    }
    pub fn arc(radius: f32, width: f32, from: f32, to: f32, fill: [u8; 4]) -> Shape {
        Shape::new(
            ShapeKind::Arc {
                radius,
                width,
                from,
                to,
            },
            fill,
        )
    }
    pub fn rounded_box(half: Vec2, corner: f32, fill: [u8; 4]) -> Shape {
        Shape::new(ShapeKind::Box { half, corner }, fill)
    }
    pub fn line(to: Vec2, width: f32, fill: [u8; 4]) -> Shape {
        Shape::new(ShapeKind::Line { to, width }, fill)
    }
    pub fn capsule(to: Vec2, radius: f32, fill: [u8; 4]) -> Shape {
        Shape::new(ShapeKind::Capsule { to, radius }, fill)
    }
    pub fn outline(mut self, width: f32, colour: [u8; 4]) -> Shape {
        self.outline = Some(Outline { width, colour });
        self
    }
}
setters!(Shape, kind: ShapeKind, fill: [u8; 4], layer: i16, order: Order, blend: Blend);
pub(crate) struct ShapesState;

impl Kind2d for ShapesState {
    fn register(
        &mut self,
        r: &mut Registrar<'_>,
        parts: &mut shader::Parts,
        faults: u32,
        _: bool,
    ) -> bool {
        r.look::<Shape>();
        r.shader_part(2, &[]);
        #[cfg(not(exact_baked_shaders))]
        shader::shapes(
            parts,
            has_fault(faults, Fault2d::NarrowEdge),
            has_fault(faults, Fault2d::UnwrappedArc),
            has_fault(faults, Fault2d::RimWritesDepth),
            has_fault(faults, Fault2d::RadialCaps),
        );
        #[cfg(exact_baked_shaders)]
        let _ = (parts, faults);
        false
    }
    fn sync(
        &mut self,
        state: &mut SyncState<'_>,
        pixel: Option<&dyn Kind2d>,
        changes: &Changes<'_>,
        out: &mut Records<'_>,
    ) {
        for (owner, shape) in changes.of::<Shape>() {
            state.sync_shape(out, owner, shape, pixel, changes.translation(owner).y);
        }
    }
}

pub(super) fn geometry(kind: ShapeKind) -> (u32, [f32; 4], [f32; 4]) {
    match kind {
        ShapeKind::Circle { radius: r } => {
            if !pos(r) {
                refusal::circle(r);
            }
            (KIND_CIRCLE, [0.0, 0.0, r, r], [r, 0.0, 0.0, 0.0])
        }
        ShapeKind::Ring {
            radius: r,
            width: w,
        } => {
            if !(pos(r) && pos(w)) {
                refusal::ring(r, w);
            }
            let o = r + w * 0.5;
            (KIND_RING, [0.0, 0.0, o, o], [r, w * 0.5, 0.0, 0.0])
        }
        ShapeKind::Arc {
            radius: r,
            width: w,
            from,
            to,
        } => {
            if !(pos(r) && pos(w) && from.is_finite() && to.is_finite()) {
                refusal::arc(r, w, from, to);
            }
            let o = r + w * 0.5;
            (KIND_ARC, [0.0, 0.0, o, o], [r, w * 0.5, from, to])
        }
        ShapeKind::Box { half: h, corner: c } => {
            if !(pos(h.x) && pos(h.y) && c.is_finite() && c >= 0.0 && c <= h.x.min(h.y)) {
                refusal::box_corner(h.x, h.y, c);
            }
            (KIND_BOX, [0.0, 0.0, h.x, h.y], [h.x, h.y, c, 0.0])
        }
        ShapeKind::Line { to, width: w } => {
            let len_sq = to.x * to.x + to.y * to.y;
            if !(to.x.is_finite() && to.y.is_finite() && pos(w)) {
                refusal::line(to.x, to.y, w);
            }
            if len_sq == 0.0 {
                return (
                    KIND_LINE,
                    [0.0, 0.0, w * 0.5, w * 0.5],
                    [0.0, 0.0, w * 0.5, 0.0],
                );
            }
            let (len, hw, cx, cy) = (
                exact_game_core::math::sqrt(len_sq),
                w * 0.5,
                to.x * 0.5,
                to.y * 0.5,
            );
            let (px, py) = ((to.y / len).abs() * hw, (to.x / len).abs() * hw);
            (
                KIND_LINE,
                [cx, cy, cx.abs() + px, cy.abs() + py],
                [to.x, to.y, hw, 0.0],
            )
        }
        ShapeKind::Capsule { to, radius: r } => {
            if !(to.x.is_finite() && to.y.is_finite() && pos(r)) {
                refusal::capsule(to.x, to.y, r);
            }
            let (cx, cy) = (to.x * 0.5, to.y * 0.5);
            (
                KIND_CAPSULE,
                [cx, cy, cx.abs() + r, cy.abs() + r],
                [to.x, to.y, r, 0.0],
            )
        }
    }
}

impl SyncState<'_> {
    fn sync_shape(
        &mut self,
        out: &mut Records<'_>,
        owner: &Owner,
        shape: Option<&Shape>,
        pixel: Option<&dyn Kind2d>,
        y: f32,
    ) {
        let Some(s) = shape else {
            out.remove(owner, PART_RIM);
            return Self::remove_part(out, owner, PART_SHAPE);
        };
        if !self.fault(Fault2d::SkipRefusals) {
            opaque_alpha("Shape fill", s.blend, s.fill[3]);
            if let Some(o) = s.outline {
                opaque_alpha("Shape outline", s.blend, o.colour[3]);
            }
        }
        let mut kind = s.kind;
        if self.fault(Fault2d::SkipRefusals) {
            if let ShapeKind::Box { half, corner } = &mut kind {
                *corner = corner.min(half.x).min(half.y);
            }
        }
        let (mut kind_id, bbox, mut params) = geometry(kind);
        if self.fault(Fault2d::CircleAsBox) && kind_id == KIND_CIRCLE {
            kind_id = KIND_CIRCLE_AS_BOX;
        }
        if self.fault(Fault2d::CircleAsBox)
            && kind_id == KIND_LINE
            && params[0] == 0.0
            && params[1] == 0.0
        {
            kind_id = KIND_CIRCLE_AS_BOX;
            params[0] = params[2];
        }
        let (ow, ocol) = s.outline.map_or((0.0, [0; 4]), |o| {
            if !(o.width.is_finite() && o.width >= 0.0) {
                refusal::outline(o.width);
            }
            (o.width, o.colour)
        });
        if s.blend != Blend::Opaque || self.fault(Fault2d::RimWritesDepth) {
            out.remove(owner, PART_RIM);
        }
        let bytes = encode_payload(
            bbox,
            params,
            [ow, 0.0],
            u32::from_le_bytes(ocol),
            self.parallax_bits(pixel, s.layer),
        );
        let held = out.record(owner, PART_SHAPE).and_then(|r| r.payload);
        let payload = Self::upsert(out, held, &bytes);
        let sort = self.sort_key(s.blend, s.layer, s.order, y);
        let words = [
            u32::from_le_bytes(s.fill),
            pack_word1(kind_id, s.blend, s.order, 0, s.layer),
        ];
        self.set_part(out, owner, PART_SHAPE, sort, payload, words);
        if s.blend == Blend::Opaque && !self.fault(Fault2d::RimWritesDepth) {
            self.set_part(
                out,
                owner,
                PART_RIM,
                self.sort_key(Blend::Alpha, s.layer, s.order, y),
                payload,
                [words[0], words[1] | FLAG_RIM],
            );
        }
        self.note_y(s.order, owner);
    }
}
