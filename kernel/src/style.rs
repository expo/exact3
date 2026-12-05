//! Style grammars (re-exported from `exact-style-api::css`) and Taffy lowering.

use taffy::prelude::{auto, length, percent};

use crate::arena::NodeArena;
use crate::generated::{
    AlignContent, AlignItems, AlignSelf, BoxSizing, Direction, Display, FlexDirection, FlexWrap,
    GridAutoFlow, JustifyContent, JustifyItems, NodeType, Overflow, PositionType, StyleId,
    StyleMask, StyleProps,
};

pub mod backdrop;
pub use backdrop::{link as link_backdrop_filter, BackdropFilter, BackdropOp};
pub mod border;
pub use border::inset_color;
pub(crate) mod effects;
mod engine;
pub use crate::gradient::link as link_gradients;
pub use effects::link as link_effects;
pub mod grid;
pub use crate::corner::link as link_corners;
pub use grid::link as link_grid;
pub use grid::{
    GridFitContent, GridLine, GridPlacement, GridRepeat, GridRepeatCount, GridTrack,
    GridTrackComponent, GridTrackMax, GridTrackMin, GridTracks,
};
pub use shadow::link as link_shadows;
pub use space::link as link_rotate;
pub use stroke::link as link_text_stroke;
pub use symbols::link as link_symbol_palette;
pub mod calc;
mod floor;
pub(crate) use floor::DimensionFloorExt;
mod handles;
mod intern;
pub use calc::Comparison;
use handles::calc_handle;
pub(crate) use handles::{calc_handle_in, resolve_calc, tree_handle, LayoutEnv};
pub mod env;
pub use env::link as link_segments;
pub use env::{uses_env, Edge, Env, EnvRefusal, Rect, Region, SegmentVar, TitleBarVar};
pub use exact_motion::color::css::link_wide as link_wide_colors;
pub mod viewport;
pub use viewport::ViewportUnit;
pub mod cells;
mod features;
pub mod metrics;
pub mod profiled;
pub mod relative;
pub mod roles;
pub mod scale;
mod shadow;
pub mod sides;
pub mod space;
pub(crate) mod stroke;
pub mod symbols;
pub(crate) mod table;
pub use table::table_style_tags;
pub mod theme;
mod variations;
pub mod wide;
pub use features::FontFeatures;
pub use shadow::{BoxShadow, BoxShadows, GlyphShadow, TextShadow};
pub use variations::FontVariations;

pub use exact_motion::{link_animations, Animations, Transitions};
pub use exact_style_api::css::{
    decode_grid_rows, encode_grid_rows, parse_css_number, parse_pixel_length, set_grid_dynamic,
    takes_text, ColorValue, Dimension, RowValue, StyleValue, StyleValueExt, MAX_GRID_TRACKS,
};
pub use exact_style_api::{Color, LineHeight, Vec2};

pub(crate) trait DimensionTaffyExt {
    fn to_lpa(&self, env: &Env) -> taffy::style::LengthPercentageAuto;
    fn lp_is_zero(&self, env: &Env) -> bool;
}

impl DimensionTaffyExt for Dimension {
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

    fn lp_is_zero(&self, env: &Env) -> bool {
        match self.resolve(env) {
            Dimension::Auto => true,
            Dimension::Points(v) => v.to_bits() == 0,
            Dimension::Percent(v) => (v / 100.0).to_bits() == 0,
            Dimension::Calc(..) | Dimension::Compare(_) => false,
            _ => unreachable!("resolved above"),
        }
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

// CSS `normal` (the initial value of all four rows below) lowers to `None`,
// which is Taffy's `normal`: each algorithm resolves it for its display type
// as CSS Box Alignment §5.1/§6.1 does. Flex: `justify-content` is
// `flex-start`, `align-content` and `align-items` are `stretch`. Grid: auto
// tracks stretch into the free space on both axes, and an item stretches
// unless it has a definite size or an aspect ratio on that axis (then it
// starts). Block: `align-content` is `start` without establishing an
// independent formatting context, which every other value does.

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

/// Taffy lowering helpers on `StyleProps` (kernel-local).
pub trait StylePropsTaffyExt {
    #[doc(hidden)]
    fn unpadded(&self, env: &Env) -> bool;
    /// Lower this authored style into a Taffy style under `env`.
    fn to_taffy(&self, node_type: NodeType, env: &Env) -> taffy::style::Style;
    #[doc(hidden)]
    fn lower(&self, node_type: NodeType, env: &Env, direction: Direction) -> taffy::style::Style;
}

impl StylePropsTaffyExt for StyleProps {
    fn unpadded(&self, env: &Env) -> bool {
        let (down, across) = (cells::ROW, cells::COLUMN);
        [
            self.padding_top.spaced(env, down),
            self.padding_right.spaced(env, across),
            self.padding_bottom.spaced(env, down),
            self.padding_left.spaced(env, across),
        ]
        .into_iter()
        .all(|p| match p.resolve(env) {
            Dimension::Points(v) => v <= 0.0,
            Dimension::Percent(v) => v / 100.0 <= 0.0,
            _ => p.lp_is_zero(env),
        }) && self.border_widths().into_iter().all(|w| w.to_bits() == 0)
    }

    /// Lower to engine style. `node_type` supplies the per-tag defaults the
    /// table does not carry: scroll containers scroll on their block axis
    /// unless the producer set `overflow_y`.
    /// `env` resolves the `env()` lengths (LLP 1001 §2: the kernel's
    /// environment, set by the host with the viewport).
    #[allow(clippy::field_reassign_with_default)]
    fn to_taffy(&self, node_type: NodeType, env: &Env) -> taffy::style::Style {
        // A segment length the environment does not define is invalid at
        // computed-value time (CSS-ENV-1 §2.3): the row takes its initial
        // value, which is the table's default (LLP 1078 D3).
        let lowering = handles::Lowering::new();
        let mut style = self.env_resolved(env).lower(node_type, env, self.direction);
        lowering.finish(&mut style);
        style
    }

    /// This style with every segment length `env` does not define replaced
    /// by its row's initial value (CSS-ENV-1 §2.3: invalid at computed-value
    /// time; LLP 1078 D3) — borrowed when there is none to replace, a copy
    /// otherwise. Every reader of a style's dimensions goes through this
    /// before resolving them, so no reader sees the `Auto` stand-in on a row
    /// that does not admit it.
    fn lower(&self, node_type: NodeType, env: &Env, direction: Direction) -> taffy::style::Style {
        let mut s = taffy::style::Style::default();
        s.display = match self.display {
            // A document's metadata takes no space (LLP 1048.003 D1).
            _ if node_type.is_metadata() => taffy::style::Display::None,
            Display::Block => taffy::style::Display::Block,
            Display::Flex => taffy::style::Display::Flex,
            Display::None => taffy::style::Display::None,
            Display::Grid => taffy::style::Display::Grid,
        };
        // Replaced pixels have ink overflow, never scrollable overflow (CSS
        // Overflow §2.1). This also identifies images for grid intrinsic sizing.
        s.direction = match direction {
            Direction::Ltr => taffy::style::Direction::Ltr,
            Direction::Rtl => taffy::style::Direction::Rtl,
        };
        s.item_is_replaced = node_type.is_replaced();
        // A form control in a block container keeps its preferred width,
        // where a `<div>` stretches: an `<input>`, `<textarea>` or `<select>`
        // at `display: block`. Flex columns and grids still stretch it, and
        // absolute insets still size it, as Chrome does. Taffy's block layout
        // skips stretch for tables and replaced elements; a replaced element
        // would also stop the insets, so these measured leaves take the
        // table's exemption (nothing else follows from that marker).
        s.item_is_table = matches!(node_type, NodeType::TextInput | NodeType::Control);
        s.box_sizing = match self.box_sizing {
            BoxSizing::ContentBox => taffy::style::BoxSizing::ContentBox,
            BoxSizing::BorderBox => taffy::style::BoxSizing::BorderBox,
        };
        s.position = match self.position_type {
            PositionType::Static => taffy::style::Position::Static,
            PositionType::Relative => taffy::style::Position::Relative,
            PositionType::Absolute => taffy::style::Position::Absolute,
            // @ref LLP 1083 D1 — a sticky box lays out as a relative one
            // whose insets are not offsets: the host moves it as its
            // scroller scrolls (`sticky.rs`).
            PositionType::Sticky => taffy::style::Position::Relative,
        };
        let y = if !self.mask.has(StyleId::OverflowY) && node_type.scrolls_by_default() {
            Overflow::Auto
        } else {
            self.overflow_y
        };
        let x = self.overflow_x;
        s.overflow = taffy::geometry::Point {
            x: engine::overflow(x.computed(y)),
            y: engine::overflow(y.computed(x)),
        };
        s.scrollbar_width = 0.0;

        s.size = taffy::geometry::Size {
            width: self.width.floor_taffy(env),
            height: self.height.floor_taffy(env),
        };
        s.min_size = taffy::geometry::Size {
            width: self.min_width.floor_lpa(env),
            height: self.min_height.floor_lpa(env),
        };
        s.max_size = taffy::geometry::Size {
            width: self.max_width.floor_lpa(env),
            height: self.max_height.floor_lpa(env),
        };
        s.aspect_ratio = self.rare.aspect_ratio.preferred();
        s.aspect_ratio_content_box = self.rare.aspect_ratio.content_box();

        s.inset = if self.position_type == PositionType::Sticky {
            let auto = taffy::style::LengthPercentageAuto::auto();
            taffy::geometry::Rect {
                top: auto,
                right: auto,
                bottom: auto,
                left: auto,
            }
        } else {
            sides::taffy_insets(self, direction, env)
        };
        // Under a terminal's space rule, each in whole cells on its axis.
        let (down, across) = (cells::ROW, cells::COLUMN);
        s.margin = taffy::geometry::Rect {
            top: self.margin_top.spaced(env, down).to_lpa(env),
            right: self.margin_right.spaced(env, across).to_lpa(env),
            bottom: self.margin_bottom.spaced(env, down).to_lpa(env),
            left: self.margin_left.spaced(env, across).to_lpa(env),
        };
        s.padding = taffy::geometry::Rect {
            top: self.padding_top.spaced(env, down).floor_lp(env, 0.0),
            right: self.padding_right.spaced(env, across).floor_lp(env, 0.0),
            bottom: self.padding_bottom.spaced(env, down).floor_lp(env, 0.0),
            left: self.padding_left.spaced(env, across).floor_lp(env, 0.0),
        };
        let [top, right, bottom, left] = self.border_widths_in(env);
        s.border = taffy::geometry::Rect {
            top: length(top),
            right: length(right),
            bottom: length(bottom),
            left: length(left),
        };

        s.flex_direction = flex_direction(self.flex_direction);
        s.flex_wrap = flex_wrap(self.flex_wrap);
        s.flex_basis = self.flex_basis.floor_taffy(env);
        s.flex_grow = self.flex_grow;
        s.flex_shrink = self.flex_shrink;
        s.justify_content = justify_content(self.justify_content);
        s.align_items = align_items(self.align_items);
        s.align_self = align_self(self.align_self);
        s.align_content = align_content(self.align_content);
        s.justify_items = justify_items(self.justify_items);
        s.gap = taffy::geometry::Size {
            width: length(cells::gap(env, self.column_gap, across)),
            height: length(cells::gap(env, self.row_gap, down)),
        };

        s.grid_auto_flow = engine::grid_auto_flow(self.grid_auto_flow);
        s.rare = engine::rare(self, env);
        s
    }
}

pub fn taffy_style(arena: &NodeArena, slot: u32) -> taffy::style::Style {
    let lowering = handles::Lowering::new();
    let style = arena.effective_style(slot);
    let env = crate::kernel::owner::env_for(arena, slot, &style);
    let direction = arena.computed_source(slot, StyleId::Direction).direction;
    let mut s = style
        .env_resolved(&env)
        .lower(arena.node_type(slot), &env, direction);
    arena.alert_layout(slot, &mut s);
    arena.bar_symbol_layout(slot, &mut s);
    // HTML's button layout, which Exact's reset of a `<button>` keeps: its
    // automatic inline size is shrink-to-fit, and a block button's content
    // sits in an anonymous flow-root box centred safely in the block axis,
    // whatever `align-content` says (Chrome 154; LLP 1001 §1). A flex or
    // grid button lays out as any flex or grid container.
    if arena.is_button(slot) {
        s.item_is_table = true;
        if s.display == taffy::Display::Block {
            s.align_content = Some(taffy::style::AlignContent::SAFE_CENTER);
        }
    }
    if let Some(height) = arena.neutral_tab_min_height(slot) {
        s.min_size.height = length(height);
    }
    // The page reset makes a checkbox border-box for both `appearance:auto`
    // and `none`. With native appearance Chrome additionally ignores its
    // padding; with `none` the authored padding remains in that border box.
    // A select's native UA default is border-box unless the author overrides
    // it, and the web page's field look makes a date, time or local date-time
    // control one too (LLP 1116.001 D1). Other controls keep the reset's
    // content-box semantics.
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
        // A determinate `progress` is a block of intrinsic size `10em` by
        // `1em` (LLP 1116 D8; LLP 1115.000 D10.2).
        Some(crate::ControlKind::ProgressBar) => crate::control::progress_box(arena, slot, &mut s),
        // A percentage-wide range is compressible (LLP 1115.000 D10.2).
        Some(crate::ControlKind::Range) => crate::control::range_box(arena, slot, &mut s),
        _ => {}
    }
    if let Some(multicol) = crate::fragment::taffy_multicol(arena, slot) {
        s.rare.multicol = Some(multicol);
        // The flow thread starts at the content top: `align-content` moves
        // the columns, once they are cut (`fragment::cut`).
        s.align_content = None;
    }
    // A root with `width: auto` fills what it is offered, as a `<div>` fills
    // the body: CSS's block rule, which Taffy does not apply to a root.
    // Height stays auto — as tall as its content, the page a viewport scrolls.
    // A replaced element keeps its natural ratio under `aspect-ratio: auto`
    // (with or without a fallback ratio, or a degenerate one): CSS sizes an
    // `<img>` with one dimension given from the other by that ratio. Only a
    // plain `<ratio>` overrides it; natural ratios are of the content box.
    if arena.node_type(slot).is_replaced()
        && arena.style(slot).rare.aspect_ratio.defers_to_natural()
    {
        if let Some((w, h)) = arena.intrinsic(slot) {
            if w > 0.0 && h > 0.0 {
                s.aspect_ratio = Some(w / h);
                s.aspect_ratio_content_box = true;
            }
        } else if let Some(ratio) = crate::svg::natural_ratio(arena, slot) {
            // @ref LLP 1055.000 D4 — an `svg`'s view box is its natural ratio.
            s.aspect_ratio = Some(ratio);
            s.aspect_ratio_content_box = true;
        } else if let Some(((w, h), true)) = arena.node_type(slot).default_object_size() {
            // A canvas's natural size gives it a natural ratio.
            s.aspect_ratio = Some(w / h);
            s.aspect_ratio_content_box = true;
        }
    }
    crate::kernel::apply_projection(arena, slot, &mut s);
    // @ref LLP 1075.003 §3.5 — what a native container covers of the box.
    crate::kernel::apply_cover(arena, slot, &mut s);
    // A grouped list's cell margins, as the platform's list has them.
    crate::grouped::apply_margins(arena, slot, &mut s);
    crate::rows::apply_margins(arena, slot, &mut s);
    crate::segmented::apply(arena, slot, &mut s);
    crate::replaced::apply_zoom(arena, slot, &mut s);
    if direction == Direction::Rtl {
        sides::mirror_unsaid(arena.style(slot), &mut s);
    }
    crate::grouped::apply_card_margins(arena, slot, &mut s);
    // After the mirror: a table's sides are what they cancel, physically.
    table::apply(arena, slot, &mut s);
    // @ref LLP 1115.002 D8.2 — the containing block a host gave the subtree.
    crate::kernel::apply_block(arena, slot, &mut s);
    // @ref LLP 1074 T1 — a root is the containing block of every absolutely
    // positioned box no positioned ancestor holds, on every host: a static
    // root is `relative` (its insets apply, as on the web's root element).
    if arena.is_root(slot) && s.position == taffy::style::Position::Static {
        s.position = taffy::style::Position::Relative;
    }
    lowering.finish(&mut s);
    s
}

mod decoration;
// Whether a row's numbers are finite.
mod finite;
#[cfg(test)]
mod finite_tests;
pub mod snap;
#[cfg(test)]
mod tests;
pub(crate) mod top_layer;
// A `touch-action` value's pinch and pan parts.
mod touch_action;
#[cfg(test)]
mod touch_action_tests;
