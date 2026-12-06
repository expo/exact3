use super::{font_share, ComputedStyle, Direction, StylePropId, StyleValue};
use crate::CoreFault::{self, MalformedStyle};

impl ComputedStyle {
    /// Geometry declarations used by both the admission proof and the retained style.
    pub(crate) fn apply_box(&mut self, p: StylePropId, v: StyleValue) -> bool {
        use StylePropId as P;
        if let Some((group, axis)) = p.limit() {
            self.limits[group][axis] = v;
            return true;
        }
        if let Some(side) = p.padding_side() {
            self.padding[side] = v;
            return true;
        }
        if let Some(is_start) = p.logical_padding_side() {
            let side = if is_start == (self.direction == Direction::Ltr) {
                3
            } else {
                1
            };
            self.padding[side] = v;
            return true;
        }
        if let Some(side) = p.margin_side() {
            self.margin[side] = v;
            return true;
        }
        if let Some(is_start) = p.logical_margin_side() {
            let side = if is_start == (self.direction == Direction::Ltr) {
                3
            } else {
                1
            };
            self.margin[side] = v;
            return true;
        }
        if let (Some(side), StyleValue::Keyword(k)) = (p.border_style_side(), v) {
            self.border_style[side] = k as u8;
            return true;
        }
        if let (Some(side), StyleValue::Factor(bits)) = (p.border_width_side(), v) {
            self.border_width[side] = bits;
            return true;
        }
        match (p, v) {
            (P::BOX_SIZING, StyleValue::Keyword(k)) => self.border_box = k == 1,
            (P::POSITION, StyleValue::Keyword(k)) => {
                self.position = k as u8;
                self.relative = k != 0;
            }
            (P::SHRINK, StyleValue::Factor(bits)) => self.shrink_bits = bits,
            (P::FLEX_GROW, StyleValue::Factor(bits)) => self.grow_bits = bits,
            (P::FLEX_BASIS, v) => self.flex_basis = v,
            (P::WIDTH, v) => self.width = v,
            (P::HEIGHT, v) => self.height = v,
            (P::PADDING, v) => self.padding = [v; 4],
            (P::GAP, v) => self.gap = [v; 2],
            (P::ROW_GAP, v) => self.gap[0] = v,
            (P::COLUMN_GAP, v) => self.gap[1] = v,
            (P::JUSTIFY, StyleValue::Keyword(k)) => self.justify = k,
            (P::OVERFLOW_X | P::OVERFLOW_Y, StyleValue::Keyword(k)) => {
                self.overflow[usize::from(p == P::OVERFLOW_Y)] = k
            }
            (P::ALIGN_SELF, StyleValue::Keyword(k)) => self.align_self = k,
            (P::ALIGN_CONTENT, StyleValue::Keyword(k)) => self.align_content = k,
            (P::BORDER, v) => self.border = v,
            (P::DISPLAY, StyleValue::Display(d)) => self.display = d,
            (P::FLEX_DIRECTION, StyleValue::FlexDirection(d)) => self.flex_direction = d,
            (P::WRAP, StyleValue::Keyword(k)) => self.wrap = k,
            (P::ALIGN, StyleValue::Align(a)) => self.align = a,
            _ => return false,
        }
        true
    }

    pub(crate) fn apply(
        &mut self,
        p: StylePropId,
        v: StyleValue,
        parent_font: f32,
    ) -> Result<(), CoreFault> {
        use StylePropId as P;
        if self.apply_box(p, v) {
            return Ok(());
        }
        match (p, v) {
            (P::COLOR, _) => {
                self.text.presence |= 2;
                self.inherits &= !1;
            }
            (P::TEXT_ALIGN, _) => self.inherits &= !16,
            (P::WEIGHT, _) => self.inherits &= !32,
            (P::FONT_SIZE, StyleValue::Length(_)) => self.inherits &= !2,
            (P::DIRECTION, _) => self.inherits &= !4,
            _ => {}
        }
        match (p, v) {
            (P::TOP | P::RIGHT | P::BOTTOM | P::LEFT, value) => {
                if matches!(value, StyleValue::Length(i32::MIN)) {
                    return Err(MalformedStyle);
                }
                self.insets[usize::from(p.0 - P::TOP.0)] = value;
            }
            (
                P::INSET_INLINE_START
                | P::INSET_INLINE_END
                | P::INSET_BLOCK_START
                | P::INSET_BLOCK_END,
                value,
            ) => {
                if matches!(value, StyleValue::Length(i32::MIN)) {
                    return Err(MalformedStyle);
                }
                let side = match p.logical_inset_side().unwrap() {
                    0 => {
                        if self.direction == Direction::Rtl {
                            1
                        } else {
                            3
                        }
                    }
                    1 => {
                        if self.direction == Direction::Rtl {
                            3
                        } else {
                            1
                        }
                    }
                    2 => 0,
                    _ => 2,
                };
                self.insets[side] = value;
            }
            (P::COLOR, StyleValue::Color(c)) => {
                self.color = c;
                self.dark = 0;
                self.text.presence &= !(16 | 32);
            }
            (P::COLOR, StyleValue::ColorRole(role)) => {
                self.color = role.into();
                self.dark = 0;
                self.text.presence = (self.text.presence & !32) | 16;
            }
            (P::COLOR, StyleValue::ColorPair([light, dark])) => {
                self.color = light;
                self.dark = dark;
                self.text.presence = (self.text.presence & !16) | 32;
            }
            (P::TEXT_ALIGN, StyleValue::Keyword(k)) => self.text.alignment = k as u8,
            (P::FONT_STYLE, StyleValue::Keyword(k)) => {
                self.text.face.slant = k as u8;
                self.inherits &= !(1 << 7);
            }
            (P::FONT_VARIANT_NUMERIC, StyleValue::Keyword(k)) => {
                self.text.face.numeric = k as u8;
                self.inherits &= !(1 << 8);
            }
            (P::FONT_FAMILY, StyleValue::Keyword(k)) => {
                self.text.face.family = k;
                self.inherits &= !(1 << 9);
            }
            (P::LINE_HEIGHT, v) => {
                self.text.start.set_leading(v)?;
                self.inherits &= !64;
            }
            (P::WEIGHT, StyleValue::Keyword(k)) => {
                self.text.weight = k;
                self.text.start.weight_said = true;
                self.text.start.weight = k;
                self.text.presence |= 8;
            }
            (P::APPEARANCE, StyleValue::Keyword(k)) => self.appearance = k as u8,
            (P::LETTER_SPACING, StyleValue::Points(bits)) => {
                self.set_extension(p, StyleValue::Factor(bits))?;
            }
            (
                P::GRID_COLUMNS
                | P::LETTER_SPACING
                | P::LINE_CLAMP
                | P::WHITE_SPACE
                | P::TEXT_OVERFLOW
                | P::TEXT_DECORATION
                | P::POINTER_EVENTS
                | P::SCROLL_SNAP_TYPE
                | P::SCROLL_SNAP_ALIGN,
                v,
            ) => self.set_extension(p, v)?,
            // Resolve the share against the parent's binary32 size before rounding
            // the result to layout units.
            (P::FONT_SIZE, StyleValue::Length(n)) => self.set_font(f64::from(n) / 64.)?,
            (P::FONT_SIZE, StyleValue::Percent(basis_points)) => {
                self.set_font(font_share(parent_font, basis_points).max(0.))?
            }
            (P::FONT_SIZE, StyleValue::Calc(c)) => {
                let points = f64::from(c.length) / 64. + font_share(parent_font, c.basis_points);
                self.set_font(points.max(0.))?
            }
            (P::DIRECTION, StyleValue::Direction(d)) => {
                self.text.presence |= 4;
                self.direction = d;
            }
            (P::OPACITY, StyleValue::Factor(bits)) => {
                let v = f32::from_bits(bits).clamp(0.0, 1.0);
                self.opacity_u8 = (v * 255.0 + 0.5) as u8;
            }
            _ => return Err(MalformedStyle),
        }
        Ok(())
    }
}
