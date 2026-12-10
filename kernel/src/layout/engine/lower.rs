//! Lowering kernel `Style` values into `exact_layout::BoxStyle`.
use super::geometry::ResolveOrZero;
use super::style::{
    AlignContent, AlignContentKeyword, AlignItems, AlignItemsKeyword, AlignmentSafety,
    AvailableSpace, BoxSizing, Dimension, Direction, Display, ExpandedDimension,
    ExpandedLengthPercentage, ExpandedLengthPercentageAuto, ExpandedMaxTrackSizingFunction,
    ExpandedMinTrackSizingFunction, FlexDirection, FlexWrap, GridAutoFlow, GridPlacement,
    GridTemplateComponent, LengthPercentage, LengthPercentageAuto, MaxTrackSizingFunction,
    MinTrackSizingFunction, Overflow, Position, RepetitionCount, Style, TrackSizingFunction,
};
use exact_layout as el;

pub(super) fn unit(v: f32) -> el::LayoutUnit {
    el::LayoutUnit::saturating_from_f64(f64::from(v), el::Rounding::Trunc)
        .unwrap_or(el::LayoutUnit::ZERO)
}

pub(super) fn from_unit(u: el::LayoutUnit) -> f32 {
    u.to_f64() as f32
}

pub(super) fn avail_to_el(a: AvailableSpace) -> el::Available {
    match a {
        AvailableSpace::Definite(v) => el::Available::Definite(unit(v)),
        AvailableSpace::MinContent => el::Available::MinContent,
        AvailableSpace::MaxContent => el::Available::MaxContent,
    }
}

pub(super) fn el_to_avail(a: el::Available) -> AvailableSpace {
    match a {
        el::Available::Definite(u) => AvailableSpace::Definite(from_unit(u)),
        el::Available::MinContent => AvailableSpace::MinContent,
        el::Available::MaxContent => AvailableSpace::MaxContent,
    }
}

fn lower_calc_ptr(ptr: *const (), calc: &mut el::CalcTable) -> el::LengthValue {
    if let Some(val) = crate::style::to_layout_calc(ptr) {
        return el::LengthValue::Calc(calc.insert_value(val));
    }
    el::LengthValue::Px(0.0)
}

fn lower_percent(p: f32) -> el::LengthValue {
    if p.is_finite() {
        let bp = (f64::from(p) * 10_000.0).round();
        if bp.abs() <= f64::from(i32::MAX) && (f64::from(p) - bp / 10_000.0).abs() <= 1e-6 {
            return el::LengthValue::AuthoredPercent(el::AuthoredPercentage::from_basis_points(
                bp as i32,
            ));
        }
    }
    el::LengthValue::Percent(p)
}

fn lower_lp(v: LengthPercentage, calc: &mut el::CalcTable) -> el::LengthValue {
    match v.expand() {
        ExpandedLengthPercentage::Length(px) => el::LengthValue::Px(px),
        ExpandedLengthPercentage::Percent(p) => lower_percent(p),
        ExpandedLengthPercentage::Calc(ptr) => lower_calc_ptr(ptr, calc),
    }
}

fn lower_lpa(v: LengthPercentageAuto, calc: &mut el::CalcTable) -> el::LengthValue {
    match v.expand() {
        ExpandedLengthPercentageAuto::Auto => el::LengthValue::Auto,
        ExpandedLengthPercentageAuto::Length(px) => el::LengthValue::Px(px),
        ExpandedLengthPercentageAuto::Percent(p) => lower_percent(p),
        ExpandedLengthPercentageAuto::Calc(ptr) => lower_calc_ptr(ptr, calc),
    }
}

fn lower_dim(v: Dimension, calc: &mut el::CalcTable) -> el::LengthValue {
    match v.expand() {
        ExpandedDimension::Auto => el::LengthValue::Auto,
        ExpandedDimension::Length(px) => el::LengthValue::Px(px),
        ExpandedDimension::Percent(p) => lower_percent(p),
        ExpandedDimension::MinContent => el::LengthValue::Keyword(el::SizeKeyword::MinContent),
        ExpandedDimension::MaxContent => el::LengthValue::Keyword(el::SizeKeyword::MaxContent),
        ExpandedDimension::Calc(ptr) => lower_calc_ptr(ptr, calc),
    }
}

fn lower_overflow(o: Overflow) -> el::Overflow {
    match o {
        Overflow::Visible => el::Overflow::Visible,
        Overflow::Clip => el::Overflow::Clip,
        Overflow::Hidden => el::Overflow::Hidden,
        Overflow::Scroll => el::Overflow::Scroll,
    }
}

fn lower_align_items(a: Option<AlignItems>) -> el::AlignItems {
    let Some(a) = a else {
        return el::AlignItems::Normal;
    };
    match a.keyword {
        AlignItemsKeyword::Start | AlignItemsKeyword::SelfStart | AlignItemsKeyword::Left => {
            el::AlignItems::Start
        }
        AlignItemsKeyword::End | AlignItemsKeyword::SelfEnd | AlignItemsKeyword::Right => {
            el::AlignItems::End
        }
        AlignItemsKeyword::FlexStart => el::AlignItems::FlexStart,
        AlignItemsKeyword::FlexEnd => el::AlignItems::FlexEnd,
        AlignItemsKeyword::Center => el::AlignItems::Center,
        AlignItemsKeyword::Baseline => el::AlignItems::Baseline,
        AlignItemsKeyword::Stretch => el::AlignItems::Stretch,
    }
}

fn lower_align_self(a: Option<AlignItems>) -> el::AlignSelf {
    let Some(a) = a else {
        return el::AlignSelf::Auto;
    };
    match a.keyword {
        AlignItemsKeyword::Start | AlignItemsKeyword::SelfStart | AlignItemsKeyword::Left => {
            el::AlignSelf::Start
        }
        AlignItemsKeyword::End | AlignItemsKeyword::SelfEnd | AlignItemsKeyword::Right => {
            el::AlignSelf::End
        }
        AlignItemsKeyword::FlexStart => el::AlignSelf::FlexStart,
        AlignItemsKeyword::FlexEnd => el::AlignSelf::FlexEnd,
        AlignItemsKeyword::Center => el::AlignSelf::Center,
        AlignItemsKeyword::Baseline => el::AlignSelf::Baseline,
        AlignItemsKeyword::Stretch => el::AlignSelf::Stretch,
    }
}

fn lower_grid_alignment(a: Option<AlignItems>) -> el::GridAlignment {
    let Some(a) = a else {
        return el::GridAlignment::Standard(el::AlignSelf::Auto);
    };
    let safe = a.safety == AlignmentSafety::Safe;
    match a.keyword {
        AlignItemsKeyword::SelfStart => el::GridAlignment::SelfStart { safe },
        AlignItemsKeyword::SelfEnd => el::GridAlignment::SelfEnd { safe },
        AlignItemsKeyword::Left => el::GridAlignment::Left { safe },
        AlignItemsKeyword::Right => el::GridAlignment::Right { safe },
        _ => {
            let s = lower_align_self(Some(a));
            if safe {
                el::GridAlignment::Safe(s)
            } else {
                el::GridAlignment::Standard(s)
            }
        }
    }
}

fn lower_justify_content(a: Option<AlignContent>) -> el::JustifyContent {
    let Some(a) = a else {
        return el::JustifyContent::Normal;
    };
    match a.keyword {
        AlignContentKeyword::Start => el::JustifyContent::Start,
        AlignContentKeyword::End => el::JustifyContent::End,
        AlignContentKeyword::FlexStart => el::JustifyContent::FlexStart,
        AlignContentKeyword::FlexEnd => el::JustifyContent::FlexEnd,
        AlignContentKeyword::Center => el::JustifyContent::Center,
        AlignContentKeyword::Stretch => el::JustifyContent::Stretch,
        AlignContentKeyword::SpaceBetween => el::JustifyContent::SpaceBetween,
        AlignContentKeyword::SpaceAround => el::JustifyContent::SpaceAround,
        AlignContentKeyword::SpaceEvenly => el::JustifyContent::SpaceEvenly,
    }
}

fn lower_align_content(a: Option<AlignContent>) -> el::AlignContent {
    let Some(a) = a else {
        return el::AlignContent::Normal;
    };
    match a.keyword {
        AlignContentKeyword::Start => el::AlignContent::Start,
        AlignContentKeyword::End => el::AlignContent::End,
        AlignContentKeyword::FlexStart => el::AlignContent::FlexStart,
        AlignContentKeyword::FlexEnd => el::AlignContent::FlexEnd,
        AlignContentKeyword::Center => el::AlignContent::Center,
        AlignContentKeyword::Stretch => el::AlignContent::Stretch,
        AlignContentKeyword::SpaceBetween => el::AlignContent::SpaceBetween,
        AlignContentKeyword::SpaceAround => el::AlignContent::SpaceAround,
        AlignContentKeyword::SpaceEvenly => el::AlignContent::SpaceEvenly,
    }
}

fn lower_min_track(v: MinTrackSizingFunction, calc: &mut el::CalcTable) -> el::GridTrackSize {
    match v.expand() {
        ExpandedMinTrackSizingFunction::Auto => el::GridTrackSize::Auto,
        ExpandedMinTrackSizingFunction::MinContent => el::GridTrackSize::MinContent,
        ExpandedMinTrackSizingFunction::MaxContent => el::GridTrackSize::MaxContent,
        ExpandedMinTrackSizingFunction::Length(px) => {
            el::GridTrackSize::Length(el::LengthValue::Px(px))
        }
        ExpandedMinTrackSizingFunction::Percent(p) => {
            el::GridTrackSize::Length(el::LengthValue::Percent(p))
        }
        ExpandedMinTrackSizingFunction::Calc(ptr) => {
            el::GridTrackSize::Length(lower_calc_ptr(ptr, calc))
        }
    }
}

fn lower_max_track(v: MaxTrackSizingFunction, calc: &mut el::CalcTable) -> el::GridTrackSize {
    match v.expand() {
        ExpandedMaxTrackSizingFunction::Auto => el::GridTrackSize::Auto,
        ExpandedMaxTrackSizingFunction::MinContent => el::GridTrackSize::MinContent,
        ExpandedMaxTrackSizingFunction::MaxContent => el::GridTrackSize::MaxContent,
        ExpandedMaxTrackSizingFunction::Length(px) => {
            el::GridTrackSize::Length(el::LengthValue::Px(px))
        }
        ExpandedMaxTrackSizingFunction::Percent(p) => {
            el::GridTrackSize::Length(el::LengthValue::Percent(p))
        }
        ExpandedMaxTrackSizingFunction::Fr(f) => el::GridTrackSize::Fr(f),
        ExpandedMaxTrackSizingFunction::FitContentPx(px) => {
            el::GridTrackSize::FitContent(el::LengthValue::Px(px))
        }
        ExpandedMaxTrackSizingFunction::FitContentPercent(p) => {
            el::GridTrackSize::FitContent(el::LengthValue::Percent(p))
        }
        ExpandedMaxTrackSizingFunction::Calc(ptr) => {
            el::GridTrackSize::Length(lower_calc_ptr(ptr, calc))
        }
    }
}

fn lower_track(t: TrackSizingFunction, calc: &mut el::CalcTable) -> el::GridTrackSize {
    let min = lower_min_track(t.min, calc);
    let max = lower_max_track(t.max, calc);
    if min == max {
        return min;
    }
    if matches!(min, el::GridTrackSize::Auto) {
        if matches!(
            max,
            el::GridTrackSize::Fr(_) | el::GridTrackSize::FitContent(_)
        ) {
            return max;
        }
    }
    el::GridTrackSize::MinMax(Box::new((min, max)))
}

fn lower_tracks(
    components: &[GridTemplateComponent<String>],
    calc: &mut el::CalcTable,
) -> (Vec<el::GridTrackSize>, Option<el::GridAutoRepeat>) {
    let mut out = Vec::new();
    let mut auto_repeat = None;
    for comp in components {
        match comp {
            GridTemplateComponent::Single(t) => out.push(lower_track(*t, calc)),
            GridTemplateComponent::Repeat(rep) => {
                let tracks: Vec<_> = rep.tracks.iter().map(|t| lower_track(*t, calc)).collect();
                match rep.count {
                    RepetitionCount::Count(n) => {
                        for _ in 0..n {
                            out.extend(tracks.iter().cloned());
                        }
                    }
                    RepetitionCount::AutoFill | RepetitionCount::AutoFit => {
                        if auto_repeat.is_none() && !tracks.is_empty() {
                            auto_repeat = Some(el::GridAutoRepeat {
                                at: out.len(),
                                tracks,
                                fit: rep.count == RepetitionCount::AutoFit,
                            });
                        }
                    }
                }
            }
        }
    }
    (out, auto_repeat)
}

fn resolve_named_line(names: &[Vec<String>], target: &str, nth: i16, is_end: bool) -> el::GridLine {
    let mut matches = Vec::new();
    let suffix = if is_end { "-end" } else { "-start" };
    for (idx, line_names) in names.iter().enumerate() {
        let line_no = (idx + 1) as i32;
        if line_names
            .iter()
            .any(|n| n == target || n == &format!("{target}{suffix}"))
        {
            matches.push(line_no);
        }
    }
    if matches.is_empty() {
        return el::GridLine::Auto;
    }
    if nth > 0 {
        let i = (nth as usize).saturating_sub(1);
        matches
            .get(i)
            .copied()
            .map_or(el::GridLine::Auto, el::GridLine::Line)
    } else if nth < 0 {
        let from_end = (-nth) as usize;
        if from_end <= matches.len() {
            el::GridLine::Line(matches[matches.len() - from_end])
        } else {
            el::GridLine::Auto
        }
    } else {
        el::GridLine::Line(matches[0])
    }
}

fn lower_grid_placement(
    p: &GridPlacement<String>,
    parent_names: Option<&[Vec<String>]>,
    is_end: bool,
) -> el::GridLine {
    match p {
        GridPlacement::Auto => el::GridLine::Auto,
        GridPlacement::Line(i) => {
            let n = i.as_i16() as i32;
            if n == 0 {
                el::GridLine::Auto
            } else {
                el::GridLine::Line(n)
            }
        }
        GridPlacement::Span(n) => {
            if *n == 0 {
                el::GridLine::Auto
            } else {
                el::GridLine::Span(u32::from(*n))
            }
        }
        GridPlacement::NamedLine(name, idx) => parent_names
            .map(|names| resolve_named_line(names, name, *idx, is_end))
            .unwrap_or(el::GridLine::Auto),
        GridPlacement::NamedSpan(_, n) => {
            if *n == 0 {
                el::GridLine::Auto
            } else {
                el::GridLine::Span(u32::from(*n))
            }
        }
    }
}

fn lower_grid_placement_capped(
    start: &GridPlacement<String>,
    end: &GridPlacement<String>,
    parent_names: Option<&[Vec<String>]>,
    parent_limit: Option<u16>,
) -> el::GridLine {
    let lowered = lower_grid_placement(end, parent_names, true);
    if let (Some(limit), GridPlacement::Line(s), el::GridLine::Span(span)) =
        (parent_limit.filter(|&l| l > 10_000), start, lowered)
    {
        let start_line = i32::from(s.as_i16());
        if start_line > 0 {
            let max_span = (i32::from(limit) - (start_line - 1)).max(1) as u32;
            return el::GridLine::Span(span.min(max_span));
        }
    }
    lowered
}

pub(super) fn lower_box_style(
    style: &Style,
    parent_style: Option<&Style>,
    calc: &mut el::CalcTable,
    calc_resolver: fn(*const (), f32) -> f32,
) -> el::BoxStyle {
    let display = match style.display {
        Display::Block => el::Display::Block,
        Display::Flex => el::Display::Flex,
        Display::Grid => el::Display::Grid,
        Display::None => el::Display::None,
    };
    let direction = match style.direction {
        Direction::Ltr => el::Direction::Ltr,
        Direction::Rtl => el::Direction::Rtl,
    };
    let box_sizing = match style.box_sizing {
        BoxSizing::BorderBox => el::BoxSizing::BorderBox,
        BoxSizing::ContentBox => el::BoxSizing::ContentBox,
    };
    let position = match style.position {
        Position::Static => el::Position::Static,
        Position::Relative => el::Position::Relative,
        Position::Absolute => el::Position::Absolute,
    };
    let border_f32 = style.border.resolve_or_zero(None, calc_resolver);
    let border = el::LayoutSides {
        top: unit(border_f32.top.max(0.0)),
        right: unit(border_f32.right.max(0.0)),
        bottom: unit(border_f32.bottom.max(0.0)),
        left: unit(border_f32.left.max(0.0)),
    };

    let scrollbar_gutter = if style.scrollbar_width > 0.0 {
        let g = unit(style.scrollbar_width);
        let inline_g = if style.overflow.y == Overflow::Scroll {
            g
        } else {
            el::LayoutUnit::ZERO
        };
        let (left_g, right_g) = if style.direction == Direction::Rtl {
            (inline_g, el::LayoutUnit::ZERO)
        } else {
            (el::LayoutUnit::ZERO, inline_g)
        };
        el::LayoutSides {
            top: el::LayoutUnit::ZERO,
            right: right_g,
            bottom: if style.overflow.x == Overflow::Scroll {
                g
            } else {
                el::LayoutUnit::ZERO
            },
            left: left_g,
        }
    } else {
        el::LayoutSides::default()
    };

    let mut flex_item_keywords = el::FlexItemKeywords::default();
    let kw_of = |d: Dimension| match d.expand() {
        ExpandedDimension::MinContent => Some(el::IntrinsicSizeKeyword::MinContent),
        ExpandedDimension::MaxContent => Some(el::IntrinsicSizeKeyword::MaxContent),
        _ => None,
    };
    let parent_is_flex = parent_style.is_some_and(|p| p.display == Display::Flex);
    let mut size = [
        lower_dim(style.size.width, calc),
        lower_dim(style.size.height, calc),
    ];
    let mut flex_basis = lower_dim(style.flex_basis, calc);
    if parent_is_flex {
        if let Some(kw) = kw_of(style.size.width) {
            flex_item_keywords.set_preferred(0, Some(kw));
            size[0] = el::LengthValue::Auto;
        }
        if let Some(kw) = kw_of(style.size.height) {
            flex_item_keywords.set_preferred(1, Some(kw));
            size[1] = el::LengthValue::Auto;
        }
        if let Some(kw) = kw_of(style.flex_basis) {
            flex_item_keywords.set_basis(Some(kw));
            flex_basis = el::LengthValue::Auto;
        }
    } else {
        for s in &mut size {
            if matches!(s, el::LengthValue::Keyword(_)) {
                *s = el::LengthValue::Auto;
            }
        }
        if matches!(flex_basis, el::LengthValue::Keyword(_)) {
            flex_basis = el::LengthValue::Auto;
        }
    }

    let (cols, col_auto_repeat) = lower_tracks(&style.rare.grid_template_columns, calc);
    let (rows, row_auto_repeat) = lower_tracks(&style.rare.grid_template_rows, calc);
    let auto_cols: Vec<_> = style
        .rare
        .grid_auto_columns
        .iter()
        .map(|t| lower_track(*t, calc))
        .collect();
    let auto_rows: Vec<_> = style
        .rare
        .grid_auto_rows
        .iter()
        .map(|t| lower_track(*t, calc))
        .collect();

    let (grid_axis, grid_packing) = match style.grid_auto_flow {
        GridAutoFlow::Row => (el::GridFlowAxis::Row, el::GridPacking::Sparse),
        GridAutoFlow::Column => (el::GridFlowAxis::Column, el::GridPacking::Sparse),
        GridAutoFlow::RowDense => (el::GridFlowAxis::Row, el::GridPacking::Dense),
        GridAutoFlow::ColumnDense => (el::GridFlowAxis::Column, el::GridPacking::Dense),
    };

    let parent_col_names = parent_style.map(|p| p.rare.grid_template_column_names.as_slice());
    let parent_row_names = parent_style.map(|p| p.rare.grid_template_row_names.as_slice());

    let aspect_ratio = style
        .aspect_ratio_pair
        .map(|[w, h]| el::AspectRatio::new(w, h))
        .or_else(|| {
            style
                .aspect_ratio
                .filter(|r| r.is_finite() && *r > 0.0)
                .map(|r| el::AspectRatio::new(r, 1.0))
        });

    let mut align_self = lower_align_self(style.align_self);
    if parent_is_flex {
        if let Some(p) = parent_style {
            let cross_is_inline = matches!(
                p.flex_direction,
                FlexDirection::Column | FlexDirection::ColumnReverse
            );
            if cross_is_inline {
                let effective = style.align_self.or(p.align_items);
                if let Some(a) = effective {
                    let opposite = style.direction != p.direction;
                    match a.keyword {
                        AlignItemsKeyword::SelfStart => {
                            align_self = if opposite {
                                el::AlignSelf::End
                            } else {
                                el::AlignSelf::Start
                            };
                        }
                        AlignItemsKeyword::SelfEnd => {
                            align_self = if opposite {
                                el::AlignSelf::Start
                            } else {
                                el::AlignSelf::End
                            };
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    el::BoxStyle {
        display,
        writing: el::Writing {
            mode: el::WritingMode::HorizontalTb,
            direction,
        },
        box_sizing,
        leaf_sizing: if style.item_is_replaced {
            el::LeafSizing::Replaced {
                ratio_from_host: style.aspect_ratio.is_none(),
            }
        } else {
            el::LeafSizing::Intrinsic
        },
        position,
        hypothetical_inline: false,
        size,
        min_size: [
            lower_lpa(style.min_size.width, calc),
            lower_lpa(style.min_size.height, calc),
        ],
        max_size: [
            lower_lpa(style.max_size.width, calc),
            lower_lpa(style.max_size.height, calc),
        ],
        margin: [
            lower_lpa(style.margin.top, calc),
            lower_lpa(style.margin.right, calc),
            lower_lpa(style.margin.bottom, calc),
            lower_lpa(style.margin.left, calc),
        ],
        padding: [
            lower_lp(style.padding.top, calc),
            lower_lp(style.padding.right, calc),
            lower_lp(style.padding.bottom, calc),
            lower_lp(style.padding.left, calc),
        ],
        border,
        inset: [
            lower_lpa(style.inset.top, calc),
            lower_lpa(style.inset.right, calc),
            lower_lpa(style.inset.bottom, calc),
            lower_lpa(style.inset.left, calc),
        ],
        float: el::FloatSide::None,
        clear: el::ClearSide::None,
        overflow: [
            lower_overflow(style.overflow.x),
            lower_overflow(style.overflow.y),
        ],
        scrollbar_gutter,
        flex_direction: match style.flex_direction {
            FlexDirection::Row => el::FlexDirection::Row,
            FlexDirection::Column => el::FlexDirection::Column,
            FlexDirection::RowReverse => el::FlexDirection::RowReverse,
            FlexDirection::ColumnReverse => el::FlexDirection::ColumnReverse,
        },
        flex_wrap: match style.flex_wrap {
            FlexWrap::NoWrap => el::FlexWrap::Nowrap,
            FlexWrap::Wrap => el::FlexWrap::Wrap,
            FlexWrap::WrapReverse => el::FlexWrap::WrapReverse,
        },
        flex_grow: style.flex_grow,
        flex_shrink: style.flex_shrink,
        flex_basis,
        flex_item_keywords,
        justify_content: lower_justify_content(style.justify_content),
        align_items: lower_align_items(style.align_items),
        align_self,
        align_content: lower_align_content(style.align_content),
        gap: [
            lower_lp(style.gap.width, calc),
            lower_lp(style.gap.height, calc),
        ],
        // Kernel cuts multi-column containers itself in `kernel/src/fragment.rs`.
        columns: None,
        order: 0,
        aspect_ratio,
        aspect_ratio_content_box: style.aspect_ratio_content_box,
        grid: el::GridStyle {
            columns: cols,
            rows,
        },
        grid_container: el::GridContainerStyle {
            auto_flow: el::GridAutoFlow {
                axis: grid_axis,
                packing: grid_packing,
            },
            auto_tracks: [auto_cols, auto_rows],
            auto_repeat: [col_auto_repeat, row_auto_repeat],
            justify_items: lower_grid_alignment(style.justify_items),
            align_items: lower_grid_alignment(style.align_items),
            flow_tolerance: el::GridFlowTolerance::Normal,
            track_limit: (style.rare.grid_line_limit > 10_000)
                .then_some(u32::from(style.rare.grid_line_limit)),
        },
        grid_item: el::GridItemStyle {
            placement: [
                [
                    lower_grid_placement(&style.rare.grid_column.start, parent_col_names, false),
                    lower_grid_placement_capped(
                        &style.rare.grid_column.start,
                        &style.rare.grid_column.end,
                        parent_col_names,
                        parent_style.map(|p| p.rare.grid_line_limit),
                    ),
                ],
                [
                    lower_grid_placement(&style.rare.grid_row.start, parent_row_names, false),
                    lower_grid_placement_capped(
                        &style.rare.grid_row.start,
                        &style.rare.grid_row.end,
                        parent_row_names,
                        parent_style.map(|p| p.rare.grid_line_limit),
                    ),
                ],
            ],
            justify_self: lower_grid_alignment(style.justify_self),
            align_self: lower_grid_alignment(style.align_self),
        },
        absolute_clearance: el::LayoutSides {
            top: unit(style.rare.absolute_clearance.top.max(0.0)),
            right: unit(style.rare.absolute_clearance.right.max(0.0)),
            bottom: unit(style.rare.absolute_clearance.bottom.max(0.0)),
            left: unit(style.rare.absolute_clearance.left.max(0.0)),
        },
        inset_credit: style.rare.inset_credit,
        resolved_deps: el::SubtreeDeps::default(),
    }
}
