//! A computed style as the solvers' box style.
use super::CoreLayoutDriver;
use exact_core::{
    layout_seam::LayoutKind,
    style_ir::{
        Align, ComputedStyle, Direction as CoreDir, Display as CoreDisplay,
        FlexDirection as CoreFlexDir, StylePropId, StyleValue,
    },
    CoreFault,
};
use exact_layout::*;

impl CoreLayoutDriver {
    #[inline(never)]
    fn box_length(&mut self, value: StyleValue) -> Result<LengthValue, CoreFault> {
        Ok(match value {
            StyleValue::Auto => LengthValue::Auto,
            StyleValue::Length(n) => LengthValue::Px(n as f32 / 64.),
            StyleValue::Points(bits) => LengthValue::Px(f32::from_bits(bits)),
            StyleValue::Percent(bp) => {
                LengthValue::AuthoredPercent(AuthoredPercentage::from_basis_points(bp))
            }
            StyleValue::Calc(c) => LengthValue::Calc(self.job.intern_calc(CalcExpression {
                px: f64::from(c.length) / 64.,
                fraction: 0.,
                percent: AuthoredPercentage::from_basis_points(c.basis_points),
            })),
            StyleValue::SafeArea { offset, .. } => LengthValue::Px(offset as f32 / 64.),
            _ => return Err(CoreFault::MalformedStyle),
        })
    }

    pub(crate) fn box_style(
        &mut self,
        kind: LayoutKind,
        style: &ComputedStyle,
    ) -> Result<BoxStyle, CoreFault> {
        let uniform_border = style.border.length(0)?.unwrap_or(0).max(0);
        let painted = style.painted_border();
        let border_side = |i: usize| -> Result<LayoutUnit, CoreFault> {
            let scaled = f64::from(painted[i]) * 64. + 0.5;
            if painted[i] < 0. || scaled >= f64::from(i32::MAX) + 1. {
                return Err(CoreFault::OutOfBounds);
            }
            let sum = uniform_border
                .checked_add(scaled as i32)
                .ok_or(CoreFault::IntegerOverflow)?;
            Ok(LayoutUnit::from_raw(sum))
        };
        let mut ov = style.overflow;
        if kind == LayoutKind::Scroll && !style.written(StylePropId::OVERFLOW_Y) {
            ov[1] = 3;
        }
        let overflow_axis = |code: u8| -> Result<Overflow, CoreFault> {
            match code {
                0 => Ok(Overflow::Visible),
                1 => Ok(Overflow::Hidden),
                2 => Ok(Overflow::Scroll),
                3 => Ok(Overflow::Auto),
                4 => Ok(Overflow::Clip),
                _ => Err(CoreFault::MalformedStyle),
            }
        };
        let display = match style.display {
            CoreDisplay::Block => Display::Block,
            CoreDisplay::Flex => Display::Flex,
            CoreDisplay::None => Display::None,
            CoreDisplay::Grid => Display::Grid,
        };
        let position = match style.position {
            0 => Position::Static,
            1 => Position::Relative,
            2 => Position::Absolute,
            _ => return Err(CoreFault::MalformedStyle),
        };
        let writing = Writing {
            direction: match style.direction {
                CoreDir::Ltr => Direction::Ltr,
                CoreDir::Rtl => Direction::Rtl,
            },
            mode: WritingMode::HorizontalTb,
        };
        let leaf_sizing = match kind {
            LayoutKind::Text | LayoutKind::AbsentText => LeafSizing::BlockText,
            _ => LeafSizing::Intrinsic,
        };
        let mut out = BoxStyle {
            display,
            position,
            inset: [
                self.box_length(style.insets[0])?,
                self.box_length(style.insets[1])?,
                self.box_length(style.insets[2])?,
                self.box_length(style.insets[3])?,
            ],
            size: [
                self.box_length(style.width)?,
                self.box_length(style.height)?,
            ],
            min_size: [
                self.box_length(style.limits[0][0])?,
                self.box_length(style.limits[0][1])?,
            ],
            max_size: [
                self.box_length(style.limits[1][0])?,
                self.box_length(style.limits[1][1])?,
            ],
            box_sizing: if style.border_box {
                BoxSizing::BorderBox
            } else {
                BoxSizing::ContentBox
            },
            padding: [
                self.box_length(style.padding[0])?,
                self.box_length(style.padding[1])?,
                self.box_length(style.padding[2])?,
                self.box_length(style.padding[3])?,
            ],
            margin: [
                self.box_length(style.margin[0])?,
                self.box_length(style.margin[1])?,
                self.box_length(style.margin[2])?,
                self.box_length(style.margin[3])?,
            ],
            border: LayoutSides {
                top: border_side(0)?,
                right: border_side(1)?,
                bottom: border_side(2)?,
                left: border_side(3)?,
            },
            overflow: [overflow_axis(ov[0])?, overflow_axis(ov[1])?],
            flex_direction: match style.flex_direction {
                CoreFlexDir::Row => FlexDirection::Row,
                CoreFlexDir::Column => FlexDirection::Column,
            },
            flex_wrap: match style.wrap {
                0 => FlexWrap::Nowrap,
                1 => FlexWrap::Wrap,
                2 => FlexWrap::WrapReverse,
                _ => return Err(CoreFault::MalformedStyle),
            },
            flex_grow: style.grow(),
            flex_shrink: style.shrink(),
            flex_basis: self.box_length(style.flex_basis)?,
            gap: [
                self.box_length(style.gap[1])?,
                self.box_length(style.gap[0])?,
            ],
            align_items: match style.align {
                Align::Start => AlignItems::Start,
                Align::Center => AlignItems::Center,
                Align::End => AlignItems::End,
                Align::Stretch => AlignItems::Stretch,
                Align::FlexStart => AlignItems::FlexStart,
                Align::FlexEnd => AlignItems::FlexEnd,
                Align::Baseline => AlignItems::Baseline,
            },
            align_self: pick(
                &[
                    AlignSelf::Auto,
                    AlignSelf::Normal,
                    AlignSelf::Start,
                    AlignSelf::End,
                    AlignSelf::Center,
                    AlignSelf::FlexStart,
                    AlignSelf::FlexEnd,
                    AlignSelf::Stretch,
                    AlignSelf::Baseline,
                ],
                style.align_self.into(),
            )?,
            justify_content: pick(&CONTENT, style.justify.into())?.0,
            align_content: pick(&CONTENT, style.align_content.into())?.1,
            writing,
            leaf_sizing,
            aspect_ratio: style.aspect_ratio().map(|[w, h]| AspectRatio::new(w, h)),
            ..Default::default()
        };
        if let Some(cols) = style.grid_columns() {
            apply_grid_columns(&mut out, cols);
        }
        // The block solver reads a positioned box's own alignment from the item's.
        out.grid_item.align_self = GridAlignment::Standard(out.align_self);
        if kind == LayoutKind::ButtonBox && self.buttons.is_some() {
            exact_layout_block::configure_button_content(&mut out)
                .map_err(|_| CoreFault::MalformedStyle)?;
        }
        Ok(out)
    }
}

fn pick<T: Copy>(table: &[T], index: u16) -> Result<T, CoreFault> {
    table
        .get(usize::from(index))
        .copied()
        .ok_or(CoreFault::MalformedStyle)
}

fn grid_bound_min(kind: u8, val: u16) -> GridTrackSize {
    match kind {
        1 => GridTrackSize::Length(LengthValue::Px(f32::from(val) / 4.0)),
        2 => GridTrackSize::MinContent,
        3 => GridTrackSize::MaxContent,
        4 => GridTrackSize::Length(LengthValue::AuthoredPercent(
            AuthoredPercentage::from_basis_points(i32::from(val) * 10),
        )),
        _ => GridTrackSize::Auto,
    }
}

fn grid_bound_max(kind: u8, val: u16) -> GridTrackSize {
    match kind {
        1 => GridTrackSize::Length(LengthValue::Px(f32::from(val) / 4.0)),
        2 => GridTrackSize::Fr(f32::from(val) / 64.0),
        3 => GridTrackSize::MinContent,
        4 => GridTrackSize::MaxContent,
        5 => GridTrackSize::Length(LengthValue::AuthoredPercent(
            AuthoredPercentage::from_basis_points(i32::from(val) * 10),
        )),
        _ => GridTrackSize::Auto,
    }
}

fn repeat_track(spec: exact_core::style_ir::grid::GridRepeatSpec) -> GridTrackSize {
    let min = grid_bound_min(spec.min_kind, spec.min_val);
    let max = grid_bound_max(spec.max_kind, spec.max_val);
    if spec.min_kind == 0 && spec.max_kind == 2 {
        return max;
    }
    if min == max {
        return min;
    }
    GridTrackSize::MinMax(alloc::boxed::Box::new((min, max)))
}

fn apply_grid_columns(out: &mut BoxStyle, cols: exact_core::style_ir::grid::GridColumns) {
    use exact_core::style_ir::grid::{
        GridColumns, TRACK_AUTO, TRACK_MAX_CONTENT, TRACK_MIN_CONTENT, TRACK_NONE,
    };
    match cols {
        GridColumns::Tracks(arr) => {
            for t in arr {
                if t == TRACK_NONE {
                    break;
                }
                let size = match t {
                    TRACK_AUTO => GridTrackSize::Auto,
                    TRACK_MIN_CONTENT => GridTrackSize::MinContent,
                    TRACK_MAX_CONTENT => GridTrackSize::MaxContent,
                    bits => {
                        let tag = bits >> 14;
                        let val = bits & 0x3fff;
                        match tag {
                            1 => GridTrackSize::Fr(f32::from(val) / 64.0),
                            2 => GridTrackSize::Length(LengthValue::Px(f32::from(val) / 4.0)),
                            3 => GridTrackSize::MinMax(alloc::boxed::Box::new((
                                GridTrackSize::Length(LengthValue::Px(0.0)),
                                GridTrackSize::Fr(f32::from(val) / 64.0),
                            ))),
                            _ => GridTrackSize::Auto,
                        }
                    }
                };
                out.grid.columns.push(size);
            }
        }
        GridColumns::Repeat(spec) => {
            let track = repeat_track(spec);
            match spec.mode {
                0 => {
                    for _ in 0..spec.count {
                        out.grid.columns.push(track.clone());
                    }
                }
                1 | 2 => {
                    out.grid_container.auto_repeat[0] = Some(GridAutoRepeat {
                        at: 0,
                        tracks: alloc::vec![track],
                        fit: spec.mode == 2,
                    });
                }
                _ => {}
            }
        }
    }
}

const CONTENT: [(JustifyContent, AlignContent); 10] = {
    use AlignContent as A;
    use JustifyContent as J;
    [
        (J::Normal, A::Normal),
        (J::Start, A::Start),
        (J::End, A::End),
        (J::Center, A::Center),
        (J::FlexStart, A::FlexStart),
        (J::FlexEnd, A::FlexEnd),
        (J::SpaceBetween, A::SpaceBetween),
        (J::SpaceAround, A::SpaceAround),
        (J::SpaceEvenly, A::SpaceEvenly),
        (J::Stretch, A::Stretch),
    ]
};
