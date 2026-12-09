use super::*;
/// A right-anchored counter drawn from the built-in 5x7 font.
/// Its anchor and size follow the crate's shared text metrics.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Number {
    pub value: i64,
    pub digits: u8,
    pub zero_pad: bool,
    pub decimals: u8,
    pub percent: bool,
    pub minutes_seconds: bool,
    pub blend: Blend,
    pub size: f32,
    pub colour: [u8; 4],
    pub layer: i16,
    pub order: Order,
}
impl Number {
    pub fn new(value: i64, size: f32, colour: [u8; 4]) -> Number {
        Number {
            value,
            digits: 0,
            zero_pad: false,
            decimals: 0,
            percent: false,
            minutes_seconds: false,
            blend: Blend::Alpha,
            size,
            colour,
            layer: 0,
            order: Order::Key(0),
        }
    }
}
setters!(Number, value: i64, size: f32, colour: [u8; 4], digits: u8, zero_pad: bool, decimals: u8, percent: bool, minutes_seconds: bool, blend: Blend, layer: i16, order: Order);
#[derive(Default)]
pub(crate) struct NumbersState {
    cache: GlyphCache,
}
impl NumbersState {
    fn remove_from(&mut self, out: &mut Records<'_>, owner: &Owner, mut idx: u32) {
        while let Some(old) = out.remove(owner, PART_NUMBER_BASE + idx) {
            if let Some(id) = old.payload {
                self.cache.remove(id);
                out.free_payload(id);
            }
            idx += 1;
        }
    }
}

impl Kind2d for NumbersState {
    fn register(
        &mut self,
        r: &mut Registrar<'_>,
        parts: &mut shader::Parts,
        faults: u32,
        shared: bool,
    ) -> bool {
        r.look::<Number>();
        if !shared {
            r.texture(3, FONT_ATLAS_SIZE, font::font_atlas_rgba());
        }
        r.shader_part(3, &[u32::from(shared)]);
        #[cfg(not(exact_baked_shaders))]
        shader::numbers(parts, shared, has_fault(faults, Fault2d::FixedDigitStrip));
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
        for (owner, number) in changes.of::<Number>() {
            let Some(number) = number else {
                self.remove_from(out, owner, 0);
                continue;
            };
            if !pos(number.size) {
                refusal::number(number.size);
            }
            opaque_alpha("Number colour", number.blend, number.colour[3]);
            let glyphs = font::format_number(number, state.fault(Fault2d::IgnoreFormats));
            let scale = number.size / font::LINE_HEIGHT;
            #[cfg(debug_assertions)]
            let scale = if state.debug.number_metrics {
                number.size / GLYPH_SIZE[1] as f32
            } else {
                scale
            };
            let glyph = font::builtin_glyph('0').unwrap();
            #[cfg(debug_assertions)]
            let glyph = font::seed_advance(
                glyph,
                if state.debug.separate_number_metrics {
                    None
                } else {
                    state.debug.builtin_advance
                },
            );
            let (gw, gh) = (glyph.cell[2] as f32 * scale, glyph.cell[3] as f32 * scale);
            let advance = glyph.advance;
            let (aw, cw) = (FONT_ATLAS_SIZE[0] as f32, GLYPH_SIZE[0] as f32);
            let style = state.glyph_style(
                number.blend,
                number.order,
                number.layer,
                pixel,
                changes.translation(owner).y,
            );
            for (i, &(glyph_idx, col)) in glyphs.iter().enumerate() {
                let part = PART_NUMBER_BASE
                    + if state.fault(Fault2d::GlyphsFromLeft) {
                        (glyphs.len() - 1 - i) as u32
                    } else {
                        col
                    };
                let (u0, u1) = (glyph_idx as f32 * cw / aw, (glyph_idx + 1) as f32 * cw / aw);
                let at = font::place_glyph(
                    scale,
                    font::BASELINE,
                    Vec2::new(-(col as f32 + 1.0) * advance, 0.0),
                    &glyph,
                );
                #[cfg(debug_assertions)]
                let at = if state.debug.number_metrics {
                    at - Vec2::new(0.0, gh * 0.5)
                } else {
                    at
                };
                state.put_glyph(
                    &mut self.cache,
                    out,
                    owner,
                    &style,
                    &GlyphRecord {
                        part,
                        kind: KIND_DIGIT,
                        aux: glyph_idx,
                        word0: number.colour,
                        size_pivot: [gw, gh, 0.0, 0.0],
                        uv: [u0, 0.0, u1, 1.0],
                        offset: [at.x, at.y],
                    },
                );
            }
            self.remove_from(out, owner, glyphs.len() as u32);
            state.note_y(number.order, owner);
        }
    }
}
