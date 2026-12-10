//! What HTML's UA sheet gives a table's and a description list's elements,
//! as layout, where the kernel lays them out (LLP 1153 D7.3): a native host.
//! The web's browser has the sheet itself, and the plan carries none of it.
//!
//! **The declared deviation (LLP 1153 D7.3).** A table here is a grid, not
//! CSS 2.1 §17.5's table. `layout/table.rs` places its cells where HTML's
//! table-forming algorithm puts them (HTML §4.9.12) and makes each column an
//! `auto` grid track; the table is as wide as its columns, as an auto-width
//! table is. What differs from §17.5.2.2's automatic table layout is how
//! width is shared among columns: a grid shares it equally among its `auto`
//! tracks, where the browser shares it in proportion to the columns' widths.
//! So a spanning cell wider than the columns it spans, over columns of
//! unequal widths, and a table narrower than its content, whose columns
//! fall between their least and their widest, have columns of other widths
//! than the browser's: on 2026-10-30, 55 and 35 px where Chrome's were 55.70
//! and 34.30, and 57 and 57 where Chrome's were 50 and 64 (conformance
//! fixture `table-widths`). Columns that fit their content, spans over
//! columns of equal widths, row spans, captions and rows are the browser's
//! to 0.5 px (fixture `table`).

use crate::arena::NodeArena;
use crate::generated::{Direction, Display, NodeType, PropId, StyleId, VerticalAlign};
use crate::style::{cells, Dimension, DimensionFloor as _, DimensionTaffy as _};
use crate::taffy::prelude::{auto, length, zero, Rect};

/// HTML's UA `border-spacing: 2px`: between neighbouring cells, and between
/// the outer cells and the table's padding edge (CSS 2.1 §17.6.1).
pub(crate) const SPACING: f32 = 2.0;

/// A table's `border-spacing`, its own else the UA sheet's, across and
/// down: under a terminal's space rule, whole columns and rows
/// ([`cells::gap`]), as every other gap is.
pub(crate) fn spacing(style: &crate::StyleProps, env: &crate::Env) -> (f32, f32) {
    let px = if style.mask.has(StyleId::BorderSpacing) {
        style.rare.border_spacing.max(0.0)
    } else {
        SPACING
    };
    (
        cells::gap(env, px, cells::COLUMN),
        cells::gap(env, px, cells::ROW),
    )
}

/// HTML's UA padding of a `th` and a `td`, on each side where none is said.
const CELL_PADDING: f32 = 1.0;

/// HTML's UA `margin-inline-start` of a `dd`.
const DD_INDENT: f32 = 40.0;

/// What a node is to its table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Table,
    Caption,
    /// `thead`, `tbody` or `tfoot`.
    Group,
    Row,
    /// `th` or `td`.
    Cell,
}

const PARTS: &[(&str, Part)] = &[
    ("table", Part::Table),
    ("caption", Part::Caption),
    ("thead", Part::Group),
    ("tbody", Part::Group),
    ("tfoot", Part::Group),
    ("tr", Part::Row),
    ("th", Part::Cell),
    ("td", Part::Cell),
];
const LIST: &str = "dl";
const DESCRIPTION: &str = "dd";

/// HTML tags for which the kernel supplies table or description-list styling.
pub fn table_style_tags() -> impl Iterator<Item = &'static str> {
    PARTS.iter().map(|(tag, _)| *tag).chain([LIST, DESCRIPTION])
}

impl Part {
    pub(crate) fn of(arena: &NodeArena, slot: u32) -> Option<Part> {
        if arena.node_type(slot) != NodeType::View {
            return None;
        }
        let tag = arena.props(slot).str(PropId::SemanticTag)?;
        PARTS
            .iter()
            .find_map(|&(word, part)| (word == tag).then_some(part))
    }
}

/// Whether [`apply`] gives `slot` anything: it is a table's part or a
/// description list or its description.
pub(crate) fn styled(arena: &NodeArena, slot: u32) -> bool {
    Part::of(arena, slot).is_some()
        || (arena.node_type(slot) == NodeType::View
            && matches!(
                arena.props(slot).str(PropId::SemanticTag),
                Some(LIST | DESCRIPTION)
            ))
}

/// Whether `table` lays out as a table: CSS's `display: table`, which a
/// node whose author said no `display` is. One that says `block`, `flex`
/// or `grid` is that box, as the browser makes it.
pub(crate) fn lays_out(arena: &NodeArena, table: u32) -> bool {
    !arena.style(table).mask.has(StyleId::Display)
}

/// The formatting context of a table, or of a row group or row that is
/// not a table part: a table with an authored `display`, an item of a flex
/// or grid one (blockified before anonymous tables are generated, CSS
/// Flexbox §4, Grid §6), or a part with its own non-`none` `display` in a
/// block one. Inside a table laid out as one, a part's `display` is not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Context {
    Table,
    Block,
    Items,
}

pub(crate) fn context(arena: &NodeArena, slot: u32) -> Option<Context> {
    let own = || {
        if matches!(arena.style(slot).display, Display::Flex | Display::Grid) {
            Context::Items
        } else {
            Context::Block
        }
    };
    match Part::of(arena, slot)? {
        Part::Table if lays_out(arena, slot) => Some(Context::Table),
        Part::Table => Some(own()),
        Part::Group | Part::Row => match context(arena, arena.parent(slot)?)? {
            Context::Items => Some(own()),
            Context::Block
                if arena.style(slot).mask.has(StyleId::Display)
                    && arena.style(slot).display != Display::None =>
            {
                Some(own())
            }
            _ => None,
        },
        _ => None,
    }
}

/// Anonymous tables inherit the table's cell spacing, including inside a
/// blockified row group or row.
pub(crate) fn grid_spacing(arena: &NodeArena, slot: u32) -> (f32, f32) {
    let mut at = slot;
    while Part::of(arena, at) != Some(Part::Table)
        && !arena.style(at).mask.has(StyleId::BorderSpacing)
    {
        let Some(parent) = arena.parent(at) else {
            break;
        };
        at = parent;
    }
    spacing(arena.style(at), &arena.env_of(at))
}

/// The grid owner that lays `slot` out, when `slot` is a
/// part standing where HTML's content model puts it: a caption or row group
/// in the table, a row in it or in its row group, a cell in such a row. A
/// block table uses an anonymous table; a flex or grid table's blockified
/// row groups and rows each own their anonymous table (`layout/table.rs`).
pub(crate) fn table_of(arena: &NodeArena, slot: u32) -> Option<u32> {
    if context(arena, slot).is_some() {
        return None;
    }
    let parent = arena.parent(slot)?;
    let table = match (Part::of(arena, slot)?, Part::of(arena, parent)?) {
        (Part::Caption | Part::Group | Part::Row, Part::Table) => {
            (context(arena, parent) != Some(Context::Items)).then_some(parent)?
        }
        (Part::Row, Part::Group) if context(arena, parent) == Some(Context::Block) => parent,
        (Part::Row, Part::Group) if context(arena, parent) == Some(Context::Items) => return None,
        (Part::Row, Part::Group) => {
            let table = arena.parent(parent)?;
            (Part::of(arena, table) == Some(Part::Table)).then_some(table)?
        }
        (Part::Cell, Part::Row) if context(arena, parent) == Some(Context::Block) => parent,
        (Part::Cell, Part::Row) => return table_of(arena, parent),
        _ => return None,
    };
    Some(table)
}

/// The UA sheet's layout for `slot`, over its authored rows in `s`; the
/// grid placement is `layout/table.rs`'s, which only the table's tree knows.
pub(crate) fn apply(arena: &NodeArena, slot: u32, s: &mut crate::taffy::style::Style) {
    let style = arena.style(slot);
    match arena.props(slot).str(PropId::SemanticTag) {
        // `margin-block: 1em`.
        Some(LIST) if arena.node_type(slot) == NodeType::View => {
            let em = arena.computed_source(slot, StyleId::FontSize).font_size;
            if !style.mask.has(StyleId::MarginTop) {
                s.margin.top = length(em);
            }
            if !style.mask.has(StyleId::MarginBottom) {
                s.margin.bottom = length(em);
            }
            return;
        }
        // `margin-inline-start`, where its author said none: the right
        // right to left. This runs after `sides::mirror_unsaid`, so the side
        // written is the side the box has.
        Some(DESCRIPTION) if arena.node_type(slot) == NodeType::View => {
            let rtl = arena.computed_source(slot, StyleId::Direction).direction == Direction::Rtl;
            if rtl && !style.mask.has(StyleId::MarginRight) {
                s.margin.right = length(DD_INDENT);
            } else if !rtl && !style.mask.has(StyleId::MarginLeft) {
                s.margin.left = length(DD_INDENT);
            }
            return;
        }
        _ => {}
    }
    let Some(part) = Part::of(arena, slot) else {
        return;
    };
    let table = match part {
        Part::Table => lays_out(arena, slot).then_some(slot),
        _ => table_of(arena, slot),
    };
    let env = &*arena.env_of(slot);
    let Some(table) = table else {
        // The UA sheet's `td, th` padding has no context: a cell that is a
        // block or an item keeps it (Chrome).
        if part == Part::Cell {
            cell_padding(style, env, s);
        }
        return;
    };
    match part {
        Part::Table => {
            s.display = crate::taffy::style::Display::Grid;
            // Shrink-to-fit in block flow, as an auto-width table is.
            s.item_is_table = true;
            // HTML's UA sheet: `box-sizing: border-box`, so a width holds
            // the spacing at the table's edges.
            if !style.mask.has(StyleId::BoxSizing) {
                s.box_sizing = crate::taffy::style::BoxSizing::BorderBox;
            }
            // Under a terminal's space rule each in whole cells on its
            // axis, as `StyleProps::lower` takes every padding and gap.
            let (across, down) = spacing(style, env);
            let padding =
                |side: &Dimension, cell, added| side.spaced(env, cell).floor_lp(env, added);
            s.padding = Rect {
                left: padding(&style.padding_left, cells::COLUMN, across),
                right: padding(&style.padding_right, cells::COLUMN, across),
                top: padding(&style.padding_top, cells::ROW, down),
                bottom: padding(&style.padding_bottom, cells::ROW, down),
            };
            s.gap = crate::taffy::geometry::Size {
                width: length(across),
                height: length(down),
            };
            // A height is the table's least: its rows grow to fill it, and
            // content taller than it makes it taller (CSS 2.2 §17.5.3).
            if let Some(floor) = floor(style, env, StyleId::Height, StyleId::MinHeight) {
                s.min_size.height = floor;
                s.size.height = auto();
            }
        }
        Part::Caption => {
            // Above the rows, from the table's padding box: outside its
            // spacing and padding, as CSS's caption is outside the table box,
            // but inside a border the table has, where CSS's is outside it
            // too. An authored margin is from that box's edge, as CSS's is
            // from the table's.
            let t = arena.style(table);
            let padded = lays_out(arena, table);
            // The table's lengths in the table's environment, the caption's
            // margins in its own (LLP 1123 D9)
            let table_env = &*arena.env_of(table);
            let (spacing, _) = spacing(t, table_env);
            let inset = |d: Dimension| match d.spaced(table_env, cells::COLUMN).resolve(table_env) {
                Dimension::Points(v) if padded => v.max(0.0) + spacing,
                _ => spacing,
            };
            let (left, right) = (
                inset(t.padding_left.clone()),
                inset(t.padding_right.clone()),
            );
            // A margin as a percentage and points. CSS takes the percentage
            // of the table's width, the engine of the grid area, `left +
            // right` narrower, so `from` adds the difference and takes off
            // the inset. Unsaid, it is 0; one no such pair holds (a
            // comparison, `env()`) stays as written.
            let said = |side: StyleId, d: Dimension| match d.resolve(env) {
                _ if !style.mask.has(side) => Some((0.0, 0.0)),
                Dimension::Points(v) => Some((0.0, v)),
                Dimension::Percent(p) => Some((p, 0.0)),
                Dimension::Calc(p, v) => Some((p, v)),
                _ => None,
            };
            let from = |(p, v): (f32, f32), at: f32| {
                Dimension::Calc(p, v + p / 100.0 * (left + right) - at).to_lpa(env)
            };
            let start = said(
                StyleId::MarginLeft,
                style.margin_left.spaced(env, cells::COLUMN),
            );
            let end = said(
                StyleId::MarginRight,
                style.margin_right.spaced(env, cells::COLUMN),
            );
            let above = said(StyleId::MarginTop, style.margin_top.spaced(env, cells::ROW));
            let below = said(
                StyleId::MarginBottom,
                style.margin_bottom.spaced(env, cells::ROW),
            );
            if let Some(m) = start {
                s.margin.left = from(m, left);
            }
            if let Some(m) = end {
                s.margin.right = from(m, right);
            }
            if let Some(m) = above {
                s.margin.top = from(m, inset(t.padding_top.clone()));
            }
            if let Some(m) = below {
                s.margin.bottom = from(m, 0.0);
            }
            // Unsized, it is as wide as that box less its margins and asks the
            // columns for none of its width, so a long caption wraps where
            // CSS's does.
            let sized = [StyleId::Width, StyleId::MinWidth, StyleId::MaxWidth];
            if !sized.iter().any(|id| style.mask.has(*id)) {
                let (sp, sv) = start.unwrap_or_default();
                let (ep, ev) = end.unwrap_or_default();
                let share = 100.0 - sp - ep;
                let wider = (left + right) * share / 100.0 - sv - ev;
                s.size.width = length(0.0);
                s.min_size.width = Dimension::Calc(share, wider).floor_lpa(env);
            }
        }
        Part::Group | Part::Row => {
            // No padding, margin or border (CSS 2.1 §17.5.3, §17.6.1), no
            // overflow of its own; a height is the row's least.
            s.padding = zero();
            s.margin = zero();
            s.border = zero();
            s.overflow.x = crate::taffy::style::Overflow::Visible;
            s.overflow.y = crate::taffy::style::Overflow::Visible;
            least(style, env, s);
        }
        Part::Cell => {
            s.margin = zero();
            cell_padding(style, env, s);
            least(style, env, s);
            // `vertical-align: middle`, the UA's for a cell; any other
            // keyword aligns a cell at its baseline (CSS 2.1 §17.5.4), its
            // first line's at the top of the cell's content.
            if s.display == crate::taffy::style::Display::Block {
                use crate::taffy::style::AlignContent;
                let said = style.mask.has(StyleId::VerticalAlign);
                s.align_content = Some(match style.rare.vertical_align {
                    VerticalAlign::Middle => AlignContent::SAFE_CENTER,
                    _ if said => AlignContent::START,
                    _ => AlignContent::SAFE_CENTER,
                });
            }
        }
    }
}

/// HTML's UA padding of a `th` or `td`, on each side its author left unsaid.
fn cell_padding(
    style: &crate::StyleProps,
    env: &crate::style::Env,
    s: &mut crate::taffy::style::Style,
) {
    for (id, side, cell) in [
        (StyleId::PaddingLeft, &mut s.padding.left, cells::COLUMN),
        (StyleId::PaddingRight, &mut s.padding.right, cells::COLUMN),
        (StyleId::PaddingTop, &mut s.padding.top, cells::ROW),
        (StyleId::PaddingBottom, &mut s.padding.bottom, cells::ROW),
    ] {
        if !style.mask.has(id) {
            *side = length(cells::gap(env, CELL_PADDING, cell));
        }
    }
}

/// A row's or a cell's width and height are its least (CSS 2.1 §17.5.2.2,
/// §17.5.3): the box fills its grid area, as a cell fills its slot.
fn least(style: &crate::StyleProps, env: &crate::style::Env, s: &mut crate::taffy::style::Style) {
    if let Some(floor) = floor(style, env, StyleId::Width, StyleId::MinWidth) {
        s.min_size.width = floor;
        s.size.width = auto();
    }
    if let Some(floor) = floor(style, env, StyleId::Height, StyleId::MinHeight) {
        s.min_size.height = floor;
        s.size.height = auto();
    }
    s.align_self = None;
    s.justify_self = None;
}

/// The greater of a size and its minimum, as the minimum the box takes;
/// `None` where the size is unsaid and the minimum stands as it is.
fn floor(
    style: &crate::StyleProps,
    env: &crate::style::Env,
    size: StyleId,
    least: StyleId,
) -> Option<crate::taffy::style::LengthPercentageAuto> {
    let dimension = |id| match id {
        StyleId::Width => style.width.clone(),
        StyleId::Height => style.height.clone(),
        StyleId::MinWidth => style.min_width.clone(),
        _ => style.min_height.clone(),
    };
    let (said, least_said) = (dimension(size), dimension(least));
    let greater = match (said.resolve(env), least_said.resolve(env)) {
        (Dimension::Auto, _) => return None,
        (_, Dimension::Auto) => said,
        (Dimension::Points(a), Dimension::Points(b)) => Dimension::Points(a.max(b)),
        // CSS's `max()` of the two as written, which the engine resolves
        // against the box's grid area.
        (a, b) => match (css(a), css(b)) {
            (Some(a), Some(b)) => Dimension::parse_calc(&format!("max({a}, {b})")).unwrap_or(said),
            _ => said,
        },
    };
    Some(greater.floor_lpa(env))
}

/// A length's CSS, where it is one `max()` takes.
fn css(d: Dimension) -> Option<String> {
    Some(match d {
        Dimension::Points(v) => format!("{v}px"),
        Dimension::Percent(p) => format!("{p}%"),
        Dimension::Calc(p, v) => format!("calc({p}% + {v}px)"),
        Dimension::Compare(c) => {
            let mut text = String::new();
            c.css(&mut text);
            text
        }
        _ => return None,
    })
}
