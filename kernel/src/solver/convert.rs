//! Convert `kernel::solver::Style` into `exact_layout::BoxStyle`.

use super::style_types::*;
use super::types::*;
use exact_layout::{
    AlignContent as LAlignContent, AlignItems as LAlignItems, AlignSelf as LAlignSelf, AspectRatio,
    AuthoredPercentage, BoxSizing as LBoxSizing, BoxStyle, CalcTable, ColumnStyle,
    Direction as LDirection, Display as LDisplay, FlexDirection as LFlexDirection,
    FlexItemKeywords, FlexWrap as LFlexWrap, GridAlignment, GridAutoFlow as LGridAutoFlow,
    GridAutoRepeat, GridContainerStyle, GridFlowAxis, GridItemStyle, GridLine as LGridLine,
    GridPacking, GridStyle, GridTrackSize, IntrinsicSizeKeyword, JustifyContent as LJustifyContent,
    LayoutSides, LayoutUnit, LeafSizing, LengthValue, Overflow as LOverflow, Position as LPosition,
    Rounding, SizeKeyword, Writing, WritingMode,
};
use std::collections::BTreeMap;
use std::num::NonZeroU16;

/// Named explicit grid lines per axis (1-based line numbers).
#[derive(Clone, Debug, Default)]
pub(crate) struct GridLines {
    by_name: BTreeMap<String, Vec<i32>>,
    explicit_tracks: i32,
}

impl GridLines {
    fn from_template(
        components: &[GridTemplateComponent<String>],
        line_names: &[Vec<String>],
    ) -> Self {
        let mut by_name: BTreeMap<String, Vec<i32>> = BTreeMap::new();
        let mut line: i32 = 1;
        let mut push_names = |names: &[String], at: i32| {
            for name in names {
                by_name.entry(name.clone()).or_default().push(at);
            }
        };
        if let Some(first) = line_names.first() {
            push_names(first, line);
        }
        for (idx, comp) in components.iter().enumerate() {
            match comp {
                GridTemplateComponent::Single(_) => {
                    line += 1;
                }
                GridTemplateComponent::Repeat(rep) => {
                    let count = match rep.count {
                        RepetitionCount::Count(n) => usize::from(n),
                        RepetitionCount::AutoFill | RepetitionCount::AutoFit => 1,
                    };
                    for _ in 0..count {
                        if let Some(first) = rep.line_names.first() {
                            push_names(first, line);
                        }
                        for (t_idx, _) in rep.tracks.iter().enumerate() {
                            line += 1;
                            if let Some(after) = rep.line_names.get(t_idx + 1) {
                                push_names(after, line);
                            }
                        }
                    }
                }
            }
            if let Some(after) = line_names.get(idx + 1) {
                push_names(after, line);
            }
        }
        Self {
            by_name,
            explicit_tracks: (line - 1).max(0),
        }
    }

    fn resolve_named_line(&self, name: &str, index: i16, is_end: bool) -> LGridLine {
        let Some(lines) = self.by_name.get(name) else {
            let suffix = if is_end { "-end" } else { "-start" };
            let implicit = format!("{name}{suffix}");
            if let Some(alt) = self.by_name.get(&implicit) {
                return pick_named(alt, index);
            }
            return if index != 0 {
                LGridLine::Line(i32::from(index))
            } else {
                LGridLine::Auto
            };
        };
        pick_named(lines, index)
    }

    fn resolve_named_span(&self, name: &str, count: u16) -> LGridLine {
        let n = u32::from(count.max(1));
        if let Some(lines) = self.by_name.get(name) {
            if let Some(&first) = lines.get((n as usize).saturating_sub(1)) {
                return LGridLine::Line(first);
            }
        }
        LGridLine::Span(n)
    }

    #[allow(dead_code)]
    fn explicit_end(&self) -> i32 {
        self.explicit_tracks + 1
    }
}

fn pick_named(lines: &[i32], index: i16) -> LGridLine {
    if lines.is_empty() {
        return LGridLine::Auto;
    }
    if index == 0 || index == 1 {
        LGridLine::Line(lines[0])
    } else if index > 1 {
        let pos = (index as usize) - 1;
        LGridLine::Line(lines.get(pos).copied().unwrap_or(*lines.last().unwrap()))
    } else {
        let back = index.unsigned_abs() as usize;
        if back <= lines.len() {
            LGridLine::Line(lines[lines.len() - back])
        } else {
            LGridLine::Line(lines[0])
        }
    }
}

fn to_unit(px: f32) -> LayoutUnit {
    if !px.is_finite() {
        return LayoutUnit::ZERO;
    }
    LayoutUnit::from_f32(px, Rounding::NearestAway).unwrap_or(LayoutUnit::ZERO)
}

fn compact_length(raw: CompactLength, calc: &mut CalcTable) -> LengthValue {
    match raw.decode() {
        DecodedLength::Length(v) => LengthValue::Px(if v.is_finite() { v } else { 0.0 }),
        DecodedLength::Percent(p) => {
            if !p.is_finite() {
                return LengthValue::Percent(0.0);
            }
            let bp = (f64::from(p) * 10_000.0).round();
            if bp >= f64::from(i32::MIN)
                && bp <= f64::from(i32::MAX)
                && ((bp as f32) / 10_000.0 - p).abs() <= f32::EPSILON * p.abs().max(1.0)
            {
                LengthValue::AuthoredPercent(AuthoredPercentage::from_basis_points(bp as i32))
            } else {
                LengthValue::Percent(p)
            }
        }
        DecodedLength::Auto
        | DecodedLength::MinContent
        | DecodedLength::MaxContent
        | DecodedLength::FitContentPx(_)
        | DecodedLength::FitContentPercent(_)
        | DecodedLength::Fr(_) => LengthValue::Auto,
        DecodedLength::Calc(ptr) => {
            let val = crate::style::handles::layout_calc_value(ptr as *const ());
            LengthValue::Calc(calc.insert_value(val))
        }
    }
}

fn intrinsic_keyword(raw: CompactLength) -> Option<IntrinsicSizeKeyword> {
    match raw.decode() {
        DecodedLength::MinContent => Some(IntrinsicSizeKeyword::MinContent),
        DecodedLength::MaxContent => Some(IntrinsicSizeKeyword::MaxContent),
        DecodedLength::FitContentPx(_) | DecodedLength::FitContentPercent(_) => {
            Some(IntrinsicSizeKeyword::FitContent)
        }
        _ => None,
    }
}

fn map_overflow(o: Overflow) -> LOverflow {
    match o {
        Overflow::Visible => LOverflow::Visible,
        Overflow::Clip => LOverflow::Clip,
        Overflow::Hidden => LOverflow::Hidden,
        Overflow::Scroll => LOverflow::Scroll,
    }
}

fn map_align_items(a: Option<AlignItems>) -> LAlignItems {
    match a {
        None | Some(AlignItems::Stretch) => LAlignItems::Stretch,
        Some(
            AlignItems::Start
            | AlignItems::SelfStart
            | AlignItems::Left
            | AlignItems::SafeStart
            | AlignItems::SafeSelfStart
            | AlignItems::SafeLeft,
        ) => LAlignItems::Start,
        Some(
            AlignItems::End
            | AlignItems::SelfEnd
            | AlignItems::Right
            | AlignItems::SafeEnd
            | AlignItems::SafeSelfEnd
            | AlignItems::SafeRight,
        ) => LAlignItems::End,
        Some(AlignItems::FlexStart | AlignItems::SafeFlexStart) => LAlignItems::FlexStart,
        Some(AlignItems::FlexEnd | AlignItems::SafeFlexEnd) => LAlignItems::FlexEnd,
        Some(AlignItems::Center | AlignItems::SafeCenter) => LAlignItems::Center,
        Some(AlignItems::Baseline) => LAlignItems::Baseline,
    }
}

fn map_align_self(a: Option<AlignSelf>) -> LAlignSelf {
    match a {
        None => LAlignSelf::Auto,
        Some(
            AlignItems::Start
            | AlignItems::SelfStart
            | AlignItems::Left
            | AlignItems::SafeStart
            | AlignItems::SafeSelfStart
            | AlignItems::SafeLeft,
        ) => LAlignSelf::Start,
        Some(
            AlignItems::End
            | AlignItems::SelfEnd
            | AlignItems::Right
            | AlignItems::SafeEnd
            | AlignItems::SafeSelfEnd
            | AlignItems::SafeRight,
        ) => LAlignSelf::End,
        Some(AlignItems::FlexStart | AlignItems::SafeFlexStart) => LAlignSelf::FlexStart,
        Some(AlignItems::FlexEnd | AlignItems::SafeFlexEnd) => LAlignSelf::FlexEnd,
        Some(AlignItems::Center | AlignItems::SafeCenter) => LAlignSelf::Center,
        Some(AlignItems::Baseline) => LAlignSelf::Baseline,
        Some(AlignItems::Stretch) => LAlignSelf::Stretch,
    }
}

fn map_grid_alignment(a: Option<AlignSelf>, default_normal: bool) -> GridAlignment {
    match a {
        None => GridAlignment::Standard(if default_normal {
            LAlignSelf::Normal
        } else {
            LAlignSelf::Auto
        }),
        Some(AlignItems::SelfStart) => GridAlignment::SelfStart { safe: false },
        Some(AlignItems::SafeSelfStart) => GridAlignment::SelfStart { safe: true },
        Some(AlignItems::SelfEnd) => GridAlignment::SelfEnd { safe: false },
        Some(AlignItems::SafeSelfEnd) => GridAlignment::SelfEnd { safe: true },
        other => GridAlignment::Standard(map_align_self(other)),
    }
}

fn map_justify_content(a: Option<JustifyContent>) -> LJustifyContent {
    match a {
        None => LJustifyContent::Normal,
        Some(AlignContent::Start) => LJustifyContent::Start,
        Some(AlignContent::End) => LJustifyContent::End,
        Some(AlignContent::FlexStart) => LJustifyContent::FlexStart,
        Some(AlignContent::FlexEnd) => LJustifyContent::FlexEnd,
        Some(AlignContent::Center | AlignContent::SafeCenter) => LJustifyContent::Center,
        Some(AlignContent::Stretch) => LJustifyContent::Stretch,
        Some(AlignContent::SpaceBetween) => LJustifyContent::SpaceBetween,
        Some(AlignContent::SpaceAround) => LJustifyContent::SpaceAround,
        Some(AlignContent::SpaceEvenly) => LJustifyContent::SpaceEvenly,
    }
}

fn map_align_content(a: Option<AlignContent>) -> LAlignContent {
    match a {
        None => LAlignContent::Normal,
        Some(AlignContent::Start) => LAlignContent::Start,
        Some(AlignContent::End) => LAlignContent::End,
        Some(AlignContent::FlexStart) => LAlignContent::FlexStart,
        Some(AlignContent::FlexEnd) => LAlignContent::FlexEnd,
        Some(AlignContent::Center | AlignContent::SafeCenter) => LAlignContent::Center,
        Some(AlignContent::Stretch) => LAlignContent::Stretch,
        Some(AlignContent::SpaceBetween) => LAlignContent::SpaceBetween,
        Some(AlignContent::SpaceAround) => LAlignContent::SpaceAround,
        Some(AlignContent::SpaceEvenly) => LAlignContent::SpaceEvenly,
    }
}

fn map_track(t: TrackSizingFunction, calc: &mut CalcTable) -> GridTrackSize {
    let min_raw = t.min.0;
    let max_raw = t.max.0;
    match max_raw.decode() {
        DecodedLength::FitContentPx(v) => {
            return GridTrackSize::FitContent(LengthValue::Px(v.max(0.0)));
        }
        DecodedLength::FitContentPercent(p) => {
            return GridTrackSize::FitContent(LengthValue::Percent(p.max(0.0)));
        }
        _ => {}
    }
    if min_raw == max_raw {
        return match min_raw.decode() {
            DecodedLength::Auto => GridTrackSize::Auto,
            DecodedLength::MinContent => GridTrackSize::MinContent,
            DecodedLength::MaxContent => GridTrackSize::MaxContent,
            DecodedLength::Length(_) | DecodedLength::Percent(_) | DecodedLength::Calc(_) => {
                GridTrackSize::Length(compact_length(min_raw, calc))
            }
            DecodedLength::Fr(v) => GridTrackSize::Fr(v.max(0.0)),
            _ => GridTrackSize::Auto,
        };
    }
    if min_raw == CompactLength::AUTO {
        if let DecodedLength::Fr(v) = max_raw.decode() {
            return GridTrackSize::Fr(v.max(0.0));
        }
    }
    let min_size = match min_raw.decode() {
        DecodedLength::Auto => GridTrackSize::Auto,
        DecodedLength::MinContent => GridTrackSize::MinContent,
        DecodedLength::MaxContent => GridTrackSize::MaxContent,
        DecodedLength::Length(_) | DecodedLength::Percent(_) | DecodedLength::Calc(_) => {
            GridTrackSize::Length(compact_length(min_raw, calc))
        }
        _ => GridTrackSize::Auto,
    };
    let max_size = match max_raw.decode() {
        DecodedLength::Auto => GridTrackSize::Auto,
        DecodedLength::MinContent => GridTrackSize::MinContent,
        DecodedLength::MaxContent => GridTrackSize::MaxContent,
        DecodedLength::Fr(v) => GridTrackSize::Fr(v.max(0.0)),
        DecodedLength::Length(_) | DecodedLength::Percent(_) | DecodedLength::Calc(_) => {
            GridTrackSize::Length(compact_length(max_raw, calc))
        }
        _ => GridTrackSize::Auto,
    };
    GridTrackSize::MinMax(Box::new((min_size, max_size)))
}

fn map_template(
    components: &[GridTemplateComponent<String>],
    calc: &mut CalcTable,
) -> (Vec<GridTrackSize>, Option<GridAutoRepeat>) {
    let mut tracks = Vec::new();
    let mut auto_repeat = None;
    for comp in components {
        match comp {
            GridTemplateComponent::Single(t) => {
                tracks.push(map_track(*t, calc));
            }
            GridTemplateComponent::Repeat(rep) => match rep.count {
                RepetitionCount::Count(n) => {
                    for _ in 0..n {
                        for t in &rep.tracks {
                            tracks.push(map_track(*t, calc));
                        }
                    }
                }
                RepetitionCount::AutoFill | RepetitionCount::AutoFit => {
                    let mapped: Vec<_> = rep.tracks.iter().map(|t| map_track(*t, calc)).collect();
                    if !mapped.is_empty() && auto_repeat.is_none() {
                        auto_repeat = Some(GridAutoRepeat {
                            at: tracks.len(),
                            tracks: mapped,
                            fit: rep.count == RepetitionCount::AutoFit,
                        });
                    }
                }
            },
        }
    }
    (tracks, auto_repeat)
}

fn map_placement(line: &Line<GridPlacement<String>>, names: Option<&GridLines>) -> [LGridLine; 2] {
    let convert = |p: &GridPlacement<String>, is_end: bool| match p {
        GridPlacement::Auto => LGridLine::Auto,
        GridPlacement::Line(n) => LGridLine::Line(i32::from(*n)),
        GridPlacement::Span(n) => LGridLine::Span(u32::from((*n).max(1))),
        GridPlacement::NamedLine(name, idx) => match names {
            Some(map) => map.resolve_named_line(name, *idx, is_end),
            None if *idx != 0 => LGridLine::Line(i32::from(*idx)),
            None => LGridLine::Auto,
        },
        GridPlacement::NamedSpan(name, count) => match names {
            Some(map) => map.resolve_named_span(name, *count),
            None => LGridLine::Span(u32::from((*count).max(1))),
        },
    };
    [convert(&line.start, false), convert(&line.end, true)]
}

pub(crate) fn has_named_grid_lines(style: &Style) -> bool {
    if style.display != Display::Grid {
        return false;
    }
    let has_names = |names: &[Vec<String>]| names.iter().any(|v| !v.is_empty());
    let has_rep_names = |comps: &[GridTemplateComponent<String>]| {
        comps.iter().any(|c| match c {
            GridTemplateComponent::Single(_) => false,
            GridTemplateComponent::Repeat(r) => r.line_names.iter().any(|v| !v.is_empty()),
        })
    };
    has_names(&style.rare.grid_template_column_names)
        || has_names(&style.rare.grid_template_row_names)
        || has_rep_names(&style.rare.grid_template_columns)
        || has_rep_names(&style.rare.grid_template_rows)
}

pub(crate) fn to_box_style(
    style: &Style,
    parent_grid: Option<&[GridLines; 2]>,
    calc: &mut CalcTable,
    is_measured_leaf: bool,
) -> (BoxStyle, Option<[GridLines; 2]>) {
    let display = match style.display {
        Display::Block => LDisplay::Block,
        Display::Flex => LDisplay::Flex,
        Display::Grid => LDisplay::Grid,
        Display::None => LDisplay::None,
    };
    let position = match style.position {
        Position::Static => LPosition::Static,
        Position::Relative => LPosition::Relative,
        Position::Absolute => LPosition::Absolute,
    };
    let writing = Writing {
        direction: match style.direction {
            Direction::Ltr => LDirection::Ltr,
            Direction::Rtl => LDirection::Rtl,
        },
        mode: WritingMode::HorizontalTb,
    };
    let box_sizing = match style.box_sizing {
        BoxSizing::BorderBox => LBoxSizing::BorderBox,
        BoxSizing::ContentBox => LBoxSizing::ContentBox,
    };
    let border = LayoutSides {
        top: to_unit(style.border.top.0.value().max(0.0)),
        right: to_unit(style.border.right.0.value().max(0.0)),
        bottom: to_unit(style.border.bottom.0.value().max(0.0)),
        left: to_unit(style.border.left.0.value().max(0.0)),
    };
    let (grid_cols, col_repeat) = map_template(&style.rare.grid_template_columns, calc);
    let (grid_rows, row_repeat) = map_template(&style.rare.grid_template_rows, calc);
    let own_grid_lines = if has_named_grid_lines(style) {
        Some([
            GridLines::from_template(
                &style.rare.grid_template_columns,
                &style.rare.grid_template_column_names,
            ),
            GridLines::from_template(
                &style.rare.grid_template_rows,
                &style.rare.grid_template_row_names,
            ),
        ])
    } else {
        None
    };

    let auto_flow = match style.grid_auto_flow {
        GridAutoFlow::Row => LGridAutoFlow {
            axis: GridFlowAxis::Row,
            packing: GridPacking::Sparse,
        },
        GridAutoFlow::Column => LGridAutoFlow {
            axis: GridFlowAxis::Column,
            packing: GridPacking::Sparse,
        },
        GridAutoFlow::RowDense => LGridAutoFlow {
            axis: GridFlowAxis::Row,
            packing: GridPacking::Dense,
        },
        GridAutoFlow::ColumnDense => LGridAutoFlow {
            axis: GridFlowAxis::Column,
            packing: GridPacking::Dense,
        },
    };
    let auto_cols: Vec<_> = style
        .rare
        .grid_auto_columns
        .iter()
        .map(|t| map_track(*t, calc))
        .collect();
    let auto_rows: Vec<_> = style
        .rare
        .grid_auto_rows
        .iter()
        .map(|t| map_track(*t, calc))
        .collect();

    // `exact-kernel` performs its own multicolumn flow-thread cutting in `fragment/cut.rs`
    // and writes back `mc.used_height` / `mc.overflow` on settle passes.
    let columns = None;

    let aspect_ratio = style
        .aspect_ratio
        .filter(|r| r.is_finite() && *r > 0.0)
        .map(|r| AspectRatio::new(r, 1.0));

    let gutter_x = if style.overflow.y == Overflow::Scroll {
        to_unit(style.scrollbar_width.max(0.0))
    } else {
        LayoutUnit::ZERO
    };
    let gutter_y = if style.overflow.x == Overflow::Scroll {
        to_unit(style.scrollbar_width.max(0.0))
    } else {
        LayoutUnit::ZERO
    };
    let scrollbar_gutter = if style.direction == Direction::Rtl {
        LayoutSides {
            top: LayoutUnit::ZERO,
            right: LayoutUnit::ZERO,
            bottom: gutter_y,
            left: gutter_x,
        }
    } else {
        LayoutSides {
            top: LayoutUnit::ZERO,
            right: gutter_x,
            bottom: gutter_y,
            left: LayoutUnit::ZERO,
        }
    };

    let leaf_sizing = if is_measured_leaf {
        if style.item_is_replaced {
            LeafSizing::Replaced {
                ratio_from_host: false,
            }
        } else if style.item_is_table {
            LeafSizing::Intrinsic
        } else {
            LeafSizing::BlockText
        }
    } else {
        LeafSizing::Intrinsic
    };

    let width_val = compact_length(style.size.width.0, calc);
    let height_val = if let Some(h) = style
        .rare
        .multicol
        .and_then(|mc| mc.used_height)
        .filter(|_| style.size.height.is_auto())
    {
        if style.box_sizing == BoxSizing::BorderBox {
            let pad_v = match (
                style.padding.top.0.decode(),
                style.padding.bottom.0.decode(),
            ) {
                (DecodedLength::Length(t), DecodedLength::Length(b)) => t + b,
                _ => 0.0,
            };
            let bor_v = match (style.border.top.0.decode(), style.border.bottom.0.decode()) {
                (DecodedLength::Length(t), DecodedLength::Length(b)) => t + b,
                _ => 0.0,
            };
            LengthValue::Px((h + pad_v + bor_v).max(0.0))
        } else {
            LengthValue::Px(h.max(0.0))
        }
    } else {
        compact_length(style.size.height.0, calc)
    };

    let mut flex_item_keywords = FlexItemKeywords::default();
    flex_item_keywords.set_preferred(0, intrinsic_keyword(style.size.width.0));
    flex_item_keywords.set_preferred(1, intrinsic_keyword(style.size.height.0));
    flex_item_keywords.set_basis(intrinsic_keyword(style.flex_basis.0));

    let box_style = BoxStyle {
        display,
        writing,
        box_sizing,
        leaf_sizing,
        position,
        size: [width_val, height_val],
        flex_item_keywords,
        min_size: [
            compact_length(style.min_size.width.0, calc),
            compact_length(style.min_size.height.0, calc),
        ],
        max_size: [
            compact_length(style.max_size.width.0, calc),
            compact_length(style.max_size.height.0, calc),
        ],
        margin: [
            compact_length(style.margin.top.0, calc),
            compact_length(style.margin.right.0, calc),
            compact_length(style.margin.bottom.0, calc),
            compact_length(style.margin.left.0, calc),
        ],
        padding: [
            compact_length(style.padding.top.0, calc),
            compact_length(style.padding.right.0, calc),
            compact_length(style.padding.bottom.0, calc),
            compact_length(style.padding.left.0, calc),
        ],
        border,
        scrollbar_gutter,
        inset: [
            compact_length(style.inset.top.0, calc),
            compact_length(style.inset.right.0, calc),
            compact_length(style.inset.bottom.0, calc),
            compact_length(style.inset.left.0, calc),
        ],
        overflow: [
            map_overflow(style.overflow.x),
            map_overflow(style.overflow.y),
        ],
        flex_direction: match style.flex_direction {
            FlexDirection::Row => LFlexDirection::Row,
            FlexDirection::Column => LFlexDirection::Column,
            FlexDirection::RowReverse => LFlexDirection::RowReverse,
            FlexDirection::ColumnReverse => LFlexDirection::ColumnReverse,
        },
        flex_wrap: match style.flex_wrap {
            FlexWrap::NoWrap => LFlexWrap::Nowrap,
            FlexWrap::Wrap => LFlexWrap::Wrap,
            FlexWrap::WrapReverse => LFlexWrap::WrapReverse,
        },
        flex_grow: style.flex_grow,
        flex_shrink: style.flex_shrink,
        flex_basis: compact_length(style.flex_basis.0, calc),
        justify_content: map_justify_content(style.justify_content),
        align_items: map_align_items(style.align_items),
        align_self: map_align_self(style.align_self),
        align_content: map_align_content(style.align_content),
        gap: [
            compact_length(style.gap.width.0, calc),
            compact_length(style.gap.height.0, calc),
        ],
        columns,
        aspect_ratio,
        aspect_ratio_content_box: style.aspect_ratio_content_box,
        grid: GridStyle {
            columns: grid_cols,
            rows: grid_rows,
        },
        grid_container: GridContainerStyle {
            auto_flow,
            auto_tracks: [auto_cols, auto_rows],
            auto_repeat: [col_repeat, row_repeat],
            justify_items: map_grid_alignment(style.justify_items, true),
            align_items: map_grid_alignment(style.align_items, true),
        },
        grid_item: GridItemStyle {
            placement: [
                map_placement(&style.rare.grid_column, parent_grid.map(|g| &g[0])),
                map_placement(&style.rare.grid_row, parent_grid.map(|g| &g[1])),
            ],
            justify_self: if style.item_is_table
                && style.size.width.is_auto()
                && style.justify_self.is_none()
            {
                GridAlignment::Standard(LAlignSelf::Start)
            } else {
                map_grid_alignment(style.justify_self, false)
            },
            align_self: map_grid_alignment(style.align_self, false),
        },
        ..BoxStyle::default()
    };

    (box_style, own_grid_lines)
}
