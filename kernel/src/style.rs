//! Taffy lowering over `exact-kernel-style`'s `StyleProps`, `Dimension`,
//! `GridTracks`, and `GridPlacement`.
//!
//! All pure CSS style types, parsers, themes, color roles, metrics, and wire
//! codecs live in `exact-kernel-style` and are re-exported here.

pub use exact_kernel_style::style::{
    calc, cells, css, effects, env, grid, inset_color, intern, link_backdrop_filter, link_corners,
    link_effects, link_gradients, link_grid, link_rotate, link_segments, link_shadows,
    link_symbol_palette, link_text_stroke, link_wide_colors, metrics, profiled, relative, roles,
    snap, space, stroke, symbols, takes_text, theme, uses_env, wide, BackdropFilter, BackdropOp,
    BoxShadow, BoxShadows, Color, ColorValue, Comparison, Dimension, Edge, Env, EnvRefusal,
    FontFeatures, FontVariations, GlyphShadow, GridFitContent, GridLine, GridPlacement, GridRepeat,
    GridRepeatCount, GridTrack, GridTrackComponent, GridTrackMax, GridTrackMin, GridTracks,
    LineHeight, Rect, Region, RowValue, SegmentVar, StyleValue, TextShadow, TitleBarVar,
    Transitions, Vec2, ViewportUnit, MAX_GRID_TRACKS,
};
pub use exact_motion::{link_animations, Animations};

pub mod scale {
    //! Base scale helpers re-exported from `exact-kernel-style`.
    pub use exact_kernel_style::style::scale::*;

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn every_measured_and_guideline_id_is_documented_with_its_number() {
            let doc = std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tables/scale-measured.md"
            ))
            .expect("kernel/tables/scale-measured.md");
            for r in SCALE {
                for (column_name, column) in COLUMNS {
                    let c = cell(r, column);
                    let (ScaleSource::Measured(id) | ScaleSource::Guideline(id)) = c.source else {
                        continue;
                    };
                    let entry = doc
                        .split("\n### ")
                        .find(|s| s.starts_with(&format!("`{id}`")))
                        .unwrap_or_else(|| {
                            panic!("{} {column_name}: no `### `{id}`` entry", r.name)
                        });
                    let val = match c.value {
                        ScaleValue::Px(n) | ScaleValue::Cells(n) => n,
                        ScaleValue::Full => RADIUS_FULL,
                    };
                    let binding = format!("`{} = {}`", r.name, exact_num::Shortest(val));
                    let binds = entry
                        .lines()
                        .find(|l| l.starts_with("Binds: "))
                        .unwrap_or_else(|| panic!("`{id}` has no `Binds:` line"));
                    assert!(
                        binds.contains(&binding),
                        "{} {column_name}: `{id}`'s `Binds:` line has no {binding}: {binds}",
                        r.name
                    );
                }
            }
        }
    }
}

pub mod sides {
    //! Physical/logical box-side helpers re-exported from `exact-kernel-style`
    //! plus Taffy inset lowering.
    use super::DimensionTaffy as _;
    use super::{Dimension, Direction, Env, StyleId, StyleProps};
    pub use exact_kernel_style::style::sides::*;

    pub(super) fn taffy_insets(
        style: &StyleProps,
        direction: Direction,
        env: &Env,
    ) -> taffy::geometry::Rect<taffy::style::LengthPercentageAuto> {
        let [top, right, bottom, left] = style.inset_rows(|| direction).map(|(_, v)| v.to_lpa(env));
        taffy::geometry::Rect {
            top,
            right,
            bottom,
            left,
        }
    }

    /// Right to left, a box's padding and margin sides that only the platform's
    /// sheet set mirror, as UIKit's own layouts do.
    pub(crate) fn mirror_unsaid(style: &StyleProps, s: &mut taffy::style::Style) {
        let mirrors = |left: StyleId, right: StyleId, sides: [&Dimension; 2]| {
            !style.written.has(left)
                && !style.written.has(right)
                && sides.iter().all(|d| d.directionless())
        };
        if mirrors(
            StyleId::PaddingLeft,
            StyleId::PaddingRight,
            [&style.padding_left, &style.padding_right],
        ) {
            std::mem::swap(&mut s.padding.left, &mut s.padding.right);
        }
        if mirrors(
            StyleId::MarginLeft,
            StyleId::MarginRight,
            [&style.margin_left, &style.margin_right],
        ) {
            std::mem::swap(&mut s.margin.left, &mut s.margin.right);
        }
    }
}

use crate::arena::NodeArena;
use crate::generated::{
    AlignContent, AlignItems, AlignSelf, BoxSizing, Direction, Display, FlexDirection, FlexWrap,
    JustifyContent, JustifyItems, NodeType, Overflow, PositionType, StyleId, StyleProps,
};
use taffy::prelude::{auto, length, percent};

mod engine;
mod floor;
mod handles;
pub(crate) mod table;
pub use table::table_style_tags;
pub(crate) mod top_layer;

pub(crate) use floor::DimensionFloor;
use handles::calc_handle;
pub(crate) use handles::{calc_handle_in, resolve_calc, tree_handle, LayoutEnv};

/// Taffy lowering helpers on [`Dimension`].
pub(crate) trait DimensionTaffy {
    fn to_lpa(&self, env: &Env) -> taffy::style::LengthPercentageAuto;
}

impl DimensionTaffy for Dimension {
    fn to_lpa(&self, env: &Env) -> taffy::style::LengthPercentageAuto {
        match self.resolve(env) {
            Dimension::Auto => auto(),
            Dimension::Points(v) => length(v),
            Dimension::Percent(v) => percent(v / 100.0),
            Dimension::Calc(p, v) => taffy::style::LengthPercentageAuto::calc(calc_handle(p, v)),
            Dimension::Compare(c) => {
                taffy::style::LengthPercentageAuto::calc(tree_handle(c, false, 0.0))
            }
            _ => unreachable!("resolved above"),
        }
    }
}

/// Lowering [`StyleProps`] into `taffy::style::Style`.
pub trait StyleTaffy {
    /// Lower to engine style. `node_type` supplies per-tag defaults.
    fn to_taffy(&self, node_type: NodeType, env: &Env) -> taffy::style::Style;
}

impl StyleTaffy for StyleProps {
    #[allow(clippy::field_reassign_with_default)]
    fn to_taffy(&self, node_type: NodeType, env: &Env) -> taffy::style::Style {
        let lowering = handles::Lowering::new();
        let mut style = lower_style(&self.env_resolved(env), node_type, env, self.direction);
        lowering.finish(&mut style);
        style
    }
}

fn flex_direction(v: FlexDirection) -> taffy::style::FlexDirection {
    match v {
        FlexDirection::Row => taffy::style::FlexDirection::Row,
        FlexDirection::Column => taffy::style::FlexDirection::Column,
        FlexDirection::RowReverse => taffy::style::FlexDirection::RowReverse,
        FlexDirection::ColumnReverse => taffy::style::FlexDirection::ColumnReverse,
    }
}

fn flex_wrap(v: FlexWrap) -> taffy::style::FlexWrap {
    match v {
        FlexWrap::Nowrap => taffy::style::FlexWrap::NoWrap,
        FlexWrap::Wrap => taffy::style::FlexWrap::Wrap,
        FlexWrap::WrapReverse => taffy::style::FlexWrap::WrapReverse,
    }
}

fn justify_content(v: JustifyContent) -> Option<taffy::style::JustifyContent> {
    Some(match v {
        JustifyContent::Normal => return None,
        JustifyContent::Start => taffy::style::JustifyContent::START,
        JustifyContent::End => taffy::style::JustifyContent::END,
        JustifyContent::FlexStart => taffy::style::JustifyContent::FLEX_START,
        JustifyContent::FlexEnd => taffy::style::JustifyContent::FLEX_END,
        JustifyContent::Center => taffy::style::JustifyContent::CENTER,
        JustifyContent::SpaceBetween => taffy::style::JustifyContent::SPACE_BETWEEN,
        JustifyContent::SpaceAround => taffy::style::JustifyContent::SPACE_AROUND,
        JustifyContent::SpaceEvenly => taffy::style::JustifyContent::SPACE_EVENLY,
    })
}

fn align_items(v: AlignItems) -> Option<taffy::style::AlignItems> {
    Some(match v {
        AlignItems::Normal => return None,
        AlignItems::Start => taffy::style::AlignItems::START,
        AlignItems::End => taffy::style::AlignItems::END,
        AlignItems::SelfStart => taffy::style::AlignItems::SELF_START,
        AlignItems::SelfEnd => taffy::style::AlignItems::SELF_END,
        AlignItems::FlexStart => taffy::style::AlignItems::FLEX_START,
        AlignItems::FlexEnd => taffy::style::AlignItems::FLEX_END,
        AlignItems::Center => taffy::style::AlignItems::CENTER,
        AlignItems::Baseline => taffy::style::AlignItems::BASELINE,
        AlignItems::Stretch => taffy::style::AlignItems::STRETCH,
    })
}

fn justify_items(v: JustifyItems) -> Option<taffy::style::AlignItems> {
    use taffy::style::AlignItems as T;
    Some(match v {
        JustifyItems::Normal => return None,
        JustifyItems::Stretch => T::STRETCH,
        JustifyItems::Baseline => T::BASELINE,
        JustifyItems::Center | JustifyItems::UnsafeCenter => T::CENTER,
        JustifyItems::Start | JustifyItems::UnsafeStart => T::START,
        JustifyItems::End | JustifyItems::UnsafeEnd => T::END,
        JustifyItems::SelfStart | JustifyItems::UnsafeSelfStart => T::SELF_START,
        JustifyItems::SelfEnd | JustifyItems::UnsafeSelfEnd => T::SELF_END,
        JustifyItems::FlexStart | JustifyItems::UnsafeFlexStart => T::FLEX_START,
        JustifyItems::FlexEnd | JustifyItems::UnsafeFlexEnd => T::FLEX_END,
        JustifyItems::Left | JustifyItems::UnsafeLeft => T::LEFT,
        JustifyItems::Right | JustifyItems::UnsafeRight => T::RIGHT,
        JustifyItems::SafeCenter => T::SAFE_CENTER,
        JustifyItems::SafeStart => T::SAFE_START,
        JustifyItems::SafeEnd => T::SAFE_END,
        JustifyItems::SafeSelfStart => T::SAFE_SELF_START,
        JustifyItems::SafeSelfEnd => T::SAFE_SELF_END,
        JustifyItems::SafeFlexStart => T::SAFE_FLEX_START,
        JustifyItems::SafeFlexEnd => T::SAFE_FLEX_END,
        JustifyItems::SafeLeft => T::SAFE_LEFT,
        JustifyItems::SafeRight => T::SAFE_RIGHT,
    })
}

fn align_self(v: AlignSelf) -> Option<taffy::style::AlignSelf> {
    match v {
        AlignSelf::Auto => None,
        AlignSelf::Start => Some(taffy::style::AlignSelf::START),
        AlignSelf::End => Some(taffy::style::AlignSelf::END),
        AlignSelf::SelfStart => Some(taffy::style::AlignSelf::SELF_START),
        AlignSelf::SelfEnd => Some(taffy::style::AlignSelf::SELF_END),
        AlignSelf::FlexStart => Some(taffy::style::AlignSelf::FLEX_START),
        AlignSelf::FlexEnd => Some(taffy::style::AlignSelf::FLEX_END),
        AlignSelf::Center => Some(taffy::style::AlignSelf::CENTER),
        AlignSelf::Baseline => Some(taffy::style::AlignSelf::BASELINE),
        AlignSelf::Stretch => Some(taffy::style::AlignSelf::STRETCH),
    }
}

fn align_content(v: AlignContent) -> Option<taffy::style::AlignContent> {
    Some(match v {
        AlignContent::Normal => return None,
        AlignContent::Start => taffy::style::AlignContent::START,
        AlignContent::End => taffy::style::AlignContent::END,
        AlignContent::FlexStart => taffy::style::AlignContent::FLEX_START,
        AlignContent::FlexEnd => taffy::style::AlignContent::FLEX_END,
        AlignContent::Center => taffy::style::AlignContent::CENTER,
        AlignContent::Stretch => taffy::style::AlignContent::STRETCH,
        AlignContent::SpaceBetween => taffy::style::AlignContent::SPACE_BETWEEN,
        AlignContent::SpaceAround => taffy::style::AlignContent::SPACE_AROUND,
        AlignContent::SpaceEvenly => taffy::style::AlignContent::SPACE_EVENLY,
    })
}

#[allow(clippy::field_reassign_with_default)]
fn lower_style(
    props: &StyleProps,
    node_type: NodeType,
    env: &Env,
    direction: Direction,
) -> taffy::style::Style {
    let mut s = taffy::style::Style::default();
    s.display = match props.display {
        _ if node_type.is_metadata() => taffy::style::Display::None,
        Display::Block => taffy::style::Display::Block,
        Display::Flex => taffy::style::Display::Flex,
        Display::None => taffy::style::Display::None,
        Display::Grid => taffy::style::Display::Grid,
    };
    s.direction = match direction {
        Direction::Ltr => taffy::style::Direction::Ltr,
        Direction::Rtl => taffy::style::Direction::Rtl,
    };
    s.item_is_replaced = node_type.is_replaced();
    s.item_is_table = matches!(node_type, NodeType::TextInput | NodeType::Control);
    s.box_sizing = match props.box_sizing {
        BoxSizing::ContentBox => taffy::style::BoxSizing::ContentBox,
        BoxSizing::BorderBox => taffy::style::BoxSizing::BorderBox,
    };
    s.position = match props.position_type {
        PositionType::Static => taffy::style::Position::Static,
        PositionType::Relative => taffy::style::Position::Relative,
        PositionType::Absolute => taffy::style::Position::Absolute,
        PositionType::Sticky => taffy::style::Position::Relative,
    };
    let y = if !props.mask.has(StyleId::OverflowY) && node_type.scrolls_by_default() {
        Overflow::Auto
    } else {
        props.overflow_y
    };
    let x = props.overflow_x;
    s.overflow = taffy::geometry::Point {
        x: engine::overflow(x.computed(y)),
        y: engine::overflow(y.computed(x)),
    };
    s.scrollbar_width = 0.0;

    s.size = taffy::geometry::Size {
        width: props.width.floor_taffy(env),
        height: props.height.floor_taffy(env),
    };
    s.min_size = taffy::geometry::Size {
        width: props.min_width.floor_lpa(env),
        height: props.min_height.floor_lpa(env),
    };
    s.max_size = taffy::geometry::Size {
        width: props.max_width.floor_lpa(env),
        height: props.max_height.floor_lpa(env),
    };
    s.aspect_ratio = props.rare.aspect_ratio.preferred();
    s.aspect_ratio_content_box = props.rare.aspect_ratio.content_box();

    s.inset = if props.position_type == PositionType::Sticky {
        let auto = taffy::style::LengthPercentageAuto::auto();
        taffy::geometry::Rect {
            top: auto,
            right: auto,
            bottom: auto,
            left: auto,
        }
    } else {
        sides::taffy_insets(props, direction, env)
    };
    let (down, across) = (cells::ROW, cells::COLUMN);
    s.margin = taffy::geometry::Rect {
        top: props.margin_top.spaced(env, down).to_lpa(env),
        right: props.margin_right.spaced(env, across).to_lpa(env),
        bottom: props.margin_bottom.spaced(env, down).to_lpa(env),
        left: props.margin_left.spaced(env, across).to_lpa(env),
    };
    s.padding = taffy::geometry::Rect {
        top: props.padding_top.spaced(env, down).floor_lp(env, 0.0),
        right: props.padding_right.spaced(env, across).floor_lp(env, 0.0),
        bottom: props.padding_bottom.spaced(env, down).floor_lp(env, 0.0),
        left: props.padding_left.spaced(env, across).floor_lp(env, 0.0),
    };
    let [top, right, bottom, left] = props.border_widths_in(env);
    s.border = taffy::geometry::Rect {
        top: length(top),
        right: length(right),
        bottom: length(bottom),
        left: length(left),
    };

    s.flex_direction = flex_direction(props.flex_direction);
    s.flex_wrap = flex_wrap(props.flex_wrap);
    s.flex_basis = props.flex_basis.floor_taffy(env);
    s.flex_grow = props.flex_grow;
    s.flex_shrink = props.flex_shrink;
    s.justify_content = justify_content(props.justify_content);
    s.align_items = align_items(props.align_items);
    s.align_self = align_self(props.align_self);
    s.align_content = align_content(props.align_content);
    s.justify_items = justify_items(props.justify_items);
    s.gap = taffy::geometry::Size {
        width: length(cells::gap(env, props.column_gap, across)),
        height: length(cells::gap(env, props.row_gap, down)),
    };

    s.grid_auto_flow = engine::grid_auto_flow(props.grid_auto_flow);
    s.rare = engine::rare(props, env);
    s
}

/// The engine style for a live slot, its `env()` lengths resolved against
/// the arena's environment.
pub fn taffy_style(arena: &NodeArena, slot: u32) -> taffy::style::Style {
    let lowering = handles::Lowering::new();
    let style = arena.effective_style(slot);
    let env = crate::kernel::owner::env_for(arena, slot, &style);
    let direction = arena.computed_source(slot, StyleId::Direction).direction;
    let mut s = lower_style(
        &style.env_resolved(&env),
        arena.node_type(slot),
        &env,
        direction,
    );
    arena.alert_layout(slot, &mut s);
    arena.bar_symbol_layout(slot, &mut s);
    if arena.is_button(slot) {
        s.item_is_table = true;
        if s.display == taffy::Display::Block {
            s.align_content = Some(taffy::style::AlignContent::SAFE_CENTER);
        }
    }
    if let Some(height) = arena.neutral_tab_min_height(slot) {
        s.min_size.height = length(height);
    }
    match crate::ControlKind::of(arena.node_type(slot), arena.props(slot)) {
        Some(crate::ControlKind::Checkbox | crate::ControlKind::Switch) => {
            s.box_sizing = taffy::style::BoxSizing::BorderBox;
            if arena.style(slot).appearance == crate::Appearance::Auto {
                s.padding = taffy::geometry::Rect {
                    top: length(0.0),
                    right: length(0.0),
                    bottom: length(0.0),
                    left: length(0.0),
                };
            }
        }
        Some(
            crate::ControlKind::Select
            | crate::ControlKind::Date
            | crate::ControlKind::Time
            | crate::ControlKind::DateTimeLocal,
        ) if arena.style(slot).appearance == crate::Appearance::Auto
            && !arena.style(slot).mask.has(StyleId::BoxSizing) =>
        {
            s.box_sizing = taffy::style::BoxSizing::BorderBox;
        }
        Some(crate::ControlKind::ProgressBar) => crate::control::progress_box(arena, slot, &mut s),
        Some(crate::ControlKind::Range) => crate::control::range_box(arena, slot, &mut s),
        _ => {}
    }
    if let Some(multicol) = crate::fragment::taffy_multicol(arena, slot) {
        s.rare.multicol = Some(multicol);
        s.align_content = None;
    }
    if arena.node_type(slot).is_replaced()
        && arena.style(slot).rare.aspect_ratio.defers_to_natural()
    {
        if let Some((w, h)) = arena.intrinsic(slot) {
            if w > 0.0 && h > 0.0 {
                s.aspect_ratio = Some(w / h);
                s.aspect_ratio_content_box = true;
            }
        } else if let Some(ratio) = crate::svg::natural_ratio(arena, slot) {
            s.aspect_ratio = Some(ratio);
            s.aspect_ratio_content_box = true;
        } else if let Some(((w, h), true)) = arena.node_type(slot).default_object_size() {
            s.aspect_ratio = Some(w / h);
            s.aspect_ratio_content_box = true;
        }
    }
    crate::kernel::apply_projection(arena, slot, &mut s);
    crate::kernel::apply_cover(arena, slot, &mut s);
    crate::grouped::apply_margins(arena, slot, &mut s);
    crate::rows::apply_margins(arena, slot, &mut s);
    crate::segmented::apply(arena, slot, &mut s);
    crate::replaced::apply_zoom(arena, slot, &mut s);
    if direction == Direction::Rtl {
        sides::mirror_unsaid(arena.style(slot), &mut s);
    }
    crate::grouped::apply_card_margins(arena, slot, &mut s);
    table::apply(arena, slot, &mut s);
    crate::kernel::apply_block(arena, slot, &mut s);
    if arena.is_root(slot) && s.position == taffy::style::Position::Static {
        s.position = taffy::style::Position::Relative;
    }
    lowering.finish(&mut s);
    s
}

#[cfg(test)]
mod tests;
