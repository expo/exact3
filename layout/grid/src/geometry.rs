#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::{tracks::unit, *};

pub(crate) fn sides(values: [LayoutUnit; 4]) -> LayoutSides {
    let [top, right, bottom, left] = values;
    LayoutSides {
        top,
        right,
        bottom,
        left,
    }
}

pub(crate) fn logical_sides(writing: Writing, s: LayoutSides) -> [[LayoutUnit; 2]; 2] {
    logical_edges(writing, [s.top, s.right, s.bottom, s.left])
}

pub(crate) fn logical_edges<T: Copy>(
    writing: Writing,
    [top, right, bottom, left]: [T; 4],
) -> [[T; 2]; 2] {
    let [inline, block] = match writing.mode {
        WritingMode::HorizontalTb => [[left, right], [top, bottom]],
        WritingMode::VerticalRl | WritingMode::SidewaysRl => [[top, bottom], [right, left]],
        WritingMode::VerticalLr => [[top, bottom], [left, right]],
        WritingMode::SidewaysLr => [[bottom, top], [left, right]],
    };
    let inline = if writing.direction == Direction::Rtl {
        [inline[1], inline[0]]
    } else {
        inline
    };
    [inline, block]
}

pub(crate) fn logical_size(writing: Writing, size: LayoutSize) -> [LayoutUnit; 2] {
    if writing.mode == WritingMode::HorizontalTb {
        [size.width, size.height]
    } else {
        [size.height, size.width]
    }
}

pub(crate) fn physical_size(writing: Writing, [inline, block]: [LayoutUnit; 2]) -> LayoutSize {
    if writing.mode == WritingMode::HorizontalTb {
        LayoutSize {
            width: inline,
            height: block,
        }
    } else {
        LayoutSize {
            width: block,
            height: inline,
        }
    }
}

pub(crate) fn physical_offset(
    writing: Writing,
    parent: [LayoutUnit; 2],
    child: [LayoutUnit; 2],
    [mut inline, mut block]: [i64; 2],
) -> LayoutPoint {
    if writing.direction == Direction::Rtl {
        inline = i64::from(parent[0].raw()) - inline - i64::from(child[0].raw());
    }
    if writing.mode == WritingMode::VerticalRl {
        block = i64::from(parent[1].raw()) - block - i64::from(child[1].raw());
    }
    let [inline, block] = [unit(inline), unit(block)];
    if writing.mode == WritingMode::HorizontalTb {
        LayoutPoint {
            x: inline,
            y: block,
        }
    } else {
        LayoutPoint {
            x: block,
            y: inline,
        }
    }
}

pub(crate) fn union(a: LayoutRect, b: LayoutRect, offset: LayoutPoint) -> LayoutRect {
    if !has_scrollable_area(b) {
        return a;
    }
    let ax = i64::from(a.x.raw());
    let ay = i64::from(a.y.raw());
    let bx = i64::from(b.x.raw()) + i64::from(offset.x.raw());
    let by = i64::from(b.y.raw()) + i64::from(offset.y.raw());
    let x = ax.min(bx);
    let y = ay.min(by);
    LayoutRect {
        x: unit(x),
        y: unit(y),
        width: unit((ax + i64::from(a.width.raw())).max(bx + i64::from(b.width.raw())) - x),
        height: unit((ay + i64::from(a.height.raw())).max(by + i64::from(b.height.raw())) - y),
    }
}

pub(crate) fn border_box(size: LayoutSize) -> LayoutRect {
    LayoutRect {
        width: size.width,
        height: size.height,
        ..Default::default()
    }
}

pub(crate) struct BoxGeometry {
    pub writing: Writing,
    pub padding: LayoutSides,
    pub border: LayoutSides,
    pub start: [LayoutUnit; 2],
    pub edges: [LayoutUnit; 2],
    pub basis: [Option<LayoutUnit>; 2],
    pub definite_block: bool,
    pub ratio_minimum: [bool; 2],
    ratio: Option<AspectRatio>,
    ignore_own_size: [bool; 2],
    ratio_edges: [LayoutUnit; 2],
    pub limits: [[LayoutUnit; 2]; 2],
    pub available: [Available; 2],
    pub env: EnvRevision,
    pub align: [ContentAlign; 2],
}

impl BoxGeometry {
    pub fn new(
        style: &BoxStyle,
        kind: &QuestionKind,
        calc: &CalcTable,
    ) -> Result<Self, UnitDiagnostic> {
        let space = match kind {
            QuestionKind::Layout(space) | QuestionKind::Measure(space) => space.clone(),
            QuestionKind::Intrinsic(input) => ConstraintSpace {
                percent_basis: input.percent_basis,
                writing: input.writing,
                fixed: [
                    None,
                    input.definite_block.map(|size| (size, Definite(true))),
                ],
                ignore_own_size: [true, false],
                ignore_own_bounds: [input.ignore_inline_bounds, false],
                env: input.env,
                ..Default::default()
            },
        };
        let writing = space.writing;
        let padding = sides(resolve_nonneg_edges(
            &style.padding,
            space.percent_basis[0],
            calc,
        )?);
        let border = style.padding_edge_inset();
        let padding_sides = logical_sides(writing, padding);
        let border_sides = logical_sides(writing, border);
        let start = core::array::from_fn(|a| padding_sides[a][0] + border_sides[a][0]);
        let edges = core::array::from_fn(|a| start[a] + padding_sides[a][1] + border_sides[a][1]);
        let mut limits = [[LayoutUnit::ZERO, LayoutUnit::MAX]; 2];
        let mut basis = [None; 2];
        let mut definite = [false; 2];
        for axis in 0..2 {
            let as_inner =
                |v: LayoutUnit| style.specified_border_size(v, axis, edges[axis]) - edges[axis];
            let resolve_size =
                |v| resolve_length(v, space.percent_basis[axis], calc).map(|v| v.map(as_inner));
            if !space.ignore_own_size[axis] && !space.ignore_own_bounds[axis] {
                let min = if style.min_size[axis].is_stretch() {
                    resolve_stretch(
                        style,
                        axis,
                        space.percent_basis[axis],
                        space.percent_basis[0],
                        edges[axis],
                        calc,
                    )?
                    .map_or(LayoutUnit::ZERO, |v| {
                        (v - edges[axis]).max(LayoutUnit::ZERO)
                    })
                } else {
                    resolve_size(style.min_size[axis])?.unwrap_or_default()
                };
                let max = if style.max_size[axis].is_stretch() {
                    resolve_stretch(
                        style,
                        axis,
                        space.percent_basis[axis],
                        space.percent_basis[0],
                        edges[axis],
                        calc,
                    )?
                    .map_or(LayoutUnit::MAX, |v| (v - edges[axis]).max(LayoutUnit::ZERO))
                    .max(min)
                } else {
                    resolve_size(style.max_size[axis])?
                        .unwrap_or(LayoutUnit::MAX)
                        .max(min)
                };
                limits[axis] = [min, max];
            }
            let [min, max] = limits[axis];
            let size = if let Some((size, fixed)) = space.fixed[axis] {
                definite[axis] = fixed.0;
                Some((size - edges[axis]).max(LayoutUnit::ZERO))
            } else if !space.ignore_own_size[axis] {
                let specified = if style.size[axis].is_stretch() {
                    resolve_stretch(
                        style,
                        axis,
                        space.percent_basis[axis],
                        space.percent_basis[0],
                        edges[axis],
                        calc,
                    )?
                    .map(|v| (v - edges[axis]).max(LayoutUnit::ZERO))
                } else {
                    resolve_size(style.size[axis])?
                };
                definite[axis] = specified.is_some();
                specified
            } else {
                None
            };
            basis[axis] = size.map(|v| v.max(min).min(max));
        }
        let ratio = AspectRatio::preferred(style.aspect_ratio)?;
        // The track space excludes a posted gutter.
        let ratio_edges = if style.ratio_box_sizing() == BoxSizing::BorderBox {
            edges
        } else {
            [0, 1].map(|axis| style.gutter_extent(axis))
        };
        let mut geometry = Self {
            writing,
            padding,
            border,
            start,
            edges,
            basis,
            definite_block: definite[1],
            ratio_minimum: [false; 2],
            ratio,
            ignore_own_size: space.ignore_own_size,
            ratio_edges,
            limits,
            available: space.available,
            env: space.env,
            align: [style.justify_content.into(), style.align_content.into()],
        };
        let inline_kw = !space.ignore_own_size[0] && style.size[0].is_intrinsic_keyword();
        let inline_bound_kw = !space.ignore_own_bounds[0]
            && (style.min_size[0].is_intrinsic_keyword()
                || style.max_size[0].is_intrinsic_keyword());
        if !space.ignore_own_size[0]
            && geometry.basis[0].is_none()
            && !inline_kw
            && !inline_bound_kw
        {
            if let Some(height) = geometry.basis[1] {
                geometry.set_ratio_size(style, 0, height);
            }
            if geometry.basis[0].is_none()
                && matches!(style.display, Display::Grid | Display::GridLanes)
            {
                if let Available::Definite(width) = space.available[0] {
                    let mut width = (width - edges[0]).max(LayoutUnit::ZERO);
                    if let Some(min) = geometry.transfer(0, limits[1][0]) {
                        width = width.max(min);
                    }
                    if limits[1][1] != LayoutUnit::MAX {
                        if let Some(max) = geometry.transfer(0, limits[1][1]) {
                            width = width.min(max);
                        }
                    }
                    geometry.basis[0] = Some(geometry.clamp(0, width));
                    definite[0] = true;
                }
            }
        } else if inline_bound_kw && space.fixed[0].is_none() {
            geometry.basis[0] = None;
        }
        // Propagate inline intrinsic keyword intent to available[0] when not already fixed.
        if space.fixed[0].is_none() && inline_kw {
            if let Some(SizeKeyword::MinContent) = style.size[0].intrinsic_keyword() {
                geometry.available[0] = Available::MinContent;
            } else if let Some(SizeKeyword::MaxContent) = style.size[0].intrinsic_keyword() {
                geometry.available[0] = Available::MaxContent;
            }
        }
        if !space.ignore_own_size[1] && geometry.basis[1].is_none() {
            if let Some(width) = geometry.basis[0] {
                geometry.set_ratio_size(style, 1, width);
                geometry.definite_block = definite[0] && geometry.basis[1].is_some();
            }
        }
        Ok(geometry)
    }

    fn clamp(&self, axis: usize, value: LayoutUnit) -> LayoutUnit {
        let [min, max] = self.limits[axis];
        value.max(min).min(max)
    }

    fn transfer(&self, to: usize, from: LayoutUnit) -> Option<LayoutUnit> {
        let size = from + self.ratio_edges[1 - to];
        let width = (to == 0) == (self.writing.mode == WritingMode::HorizontalTb);
        Some(self.ratio?.transfer(size, width) - self.ratio_edges[to])
    }

    pub fn set_ratio_size(&mut self, style: &BoxStyle, to: usize, from: LayoutUnit) {
        if let Some(transfer) = self
            .transfer(to, from)
            .filter(|_| !self.ignore_own_size[to])
        {
            self.basis[to] = Some(self.clamp(to, transfer));
            self.ratio_minimum[to] = style.min_size[to] == LengthValue::Auto
                && matches!(style.overflow[to], Overflow::Visible | Overflow::Clip);
        }
    }
}

// CSS Grid 2 §11.5 excludes a synthesized horizontal baseline if
// the height of the border box depends on the track it would grow.
pub(crate) fn cyclic_baseline(
    style: &BoxStyle,
    lines: Baselines,
    last: bool,
    calc: &CalcTable,
) -> bool {
    let vertical = style.writing.mode.is_vertical();
    let height = usize::from(!vertical);
    (vertical || lines.for_alignment(last).is_none())
        && [style.size, style.min_size, style.max_size]
            .iter()
            .any(|size| size[height].is_stretch() || size[height].reads_basis(calc))
}

pub(crate) fn item_alignment(
    parent: &BoxStyle,
    child: &BoxStyle,
    axis: usize,
) -> (AlignSelf, bool) {
    let container = &parent.grid_container;
    let item = &child.grid_item;
    let auto = GridAlignment::default();
    let (own, default, fallback) = if axis == 0 {
        (
            item.justify_self,
            container.justify_items,
            AlignSelf::Normal,
        )
    } else if item.align_self == auto && child.align_self != AlignSelf::Auto {
        (
            GridAlignment::Standard(child.align_self),
            auto,
            AlignSelf::Normal,
        )
    } else {
        (
            item.align_self,
            container.align_items,
            as_self(parent.align_items),
        )
    };
    let value = if own == auto { default } else { own };
    resolve_alignment(value, fallback, axis, parent.writing, child.writing)
}

pub(crate) struct ItemGeometry {
    pub align: [AlignSelf; 2],
    pub safe: [bool; 2],
    pub margin: [[Option<LayoutUnit>; 2]; 2],
    pub space: ConstraintSpace,
    pub origin: [i64; 2],
    pub size: [LayoutUnit; 2],
    pub fit_inline: bool,
}

impl ItemGeometry {
    pub fn new(
        parent: (&BoxGeometry, &BoxStyle),
        item: (&BoxStyle, bool),
        area: [(i64, LayoutUnit); 2],
        measure: bool,
        calc: &CalcTable,
    ) -> Result<Self, UnitDiagnostic> {
        let (parent, parent_style) = parent;
        let (style, measured) = item;
        let orthogonal = parent.writing.mode.is_vertical() != style.writing.mode.is_vertical();
        let alignments = [0, 1].map(|axis| item_alignment(parent_style, style, axis));
        let align = alignments.map(|(align, _)| align);
        let margin_values = resolve_lengths(style.margin, [Some(area[0].1); 4], calc)?;
        let margin = logical_sides(
            parent.writing,
            sides(margin_values.map(Option::unwrap_or_default)),
        );
        let auto = logical_sides(
            parent.writing,
            sides(margin_values.map(|v| LayoutUnit::from_raw(i32::from(v.is_none())))),
        );
        let margin = core::array::from_fn(|axis| {
            core::array::from_fn(|side| {
                (auto[axis][side] == LayoutUnit::ZERO).then_some(margin[axis][side])
            })
        });
        let size = area.map(|a| a.1);
        let mut available = [Available::MaxContent; 2];
        let mut fixed = [None; 2];
        let parent_basis = [Some(size[0]), (!measure).then_some(size[1])];
        let child_basis = if orthogonal {
            [parent_basis[1], parent_basis[0]]
        } else {
            parent_basis
        };
        // A ratio item that fits its content inline under an explicit
        // alignment takes the ratio transfer of its stretched block size
        // under `normal`; its block size then follows from that inline size,
        // each transfer rounded down (the pinned browser's grid-ratio
        // controls).
        let ratio_block_stretch = |axis: usize| {
            !measure
                && !orthogonal
                && axis == 1
                && style.aspect_ratio.is_some()
                && style.size == [LengthValue::Auto; 2]
                && !matches!(align[0], AlignSelf::Normal | AlignSelf::Stretch)
                && !style.leaf_sizing.is_replaced()
        };
        for grid_axis in 0..if measure { 1 } else { 2 } {
            let child_axis = grid_axis ^ usize::from(orthogonal);
            let available_size = (size[grid_axis]
                - margin[grid_axis][0].unwrap_or_default()
                - margin[grid_axis][1].unwrap_or_default())
            .max(LayoutUnit::ZERO);
            // CSS Grid 2 §6.2 uses block sizing under normal alignment
            // for a ratio box. Flow solvers already size an automatic
            // inline axis from its offer. A host leaf needs that used
            // size as a constraint when there is no block preference.
            let normal_inline = measured
                && !orthogonal
                && grid_axis == 0
                && align[1] != AlignSelf::Stretch
                && resolve_length(style.size[1], child_basis[1], calc)?.is_none();
            let stretch = align[grid_axis] == AlignSelf::Stretch
                || (align[grid_axis] == AlignSelf::Normal
                    && !style.leaf_sizing.is_replaced()
                    && (style.aspect_ratio.is_none()
                        || normal_inline
                        || ratio_block_stretch(grid_axis)));
            // CSS Grid 2 §6.6 / CSS Box Alignment 3 §6.1:
            // Explicit `stretch` on a replaced grid item stretches that axis (and transfers
            // through the natural ratio when the opposite axis is `auto` and not explicitly
            // stretched). A replaced item with explicit `stretch` on BOTH axes stretches both
            // axes independently unless it is a non-measured synthetic stub.
            let replaced_explicit_stretch = style.leaf_sizing.is_replaced()
                && measured
                && align[grid_axis] == AlignSelf::Stretch;
            if (stretch && !style.leaf_sizing.is_replaced() || replaced_explicit_stretch)
                && margin[grid_axis].iter().all(Option::is_some)
                && style.size[child_axis] == LengthValue::Auto
                && !style.min_size[child_axis].is_intrinsic_keyword()
                && !style.max_size[child_axis].is_intrinsic_keyword()
            {
                let inline_basis = child_basis[0];
                let mut fixed_size = clamp_stretch(
                    style,
                    child_axis,
                    available_size,
                    child_basis[child_axis],
                    inline_basis,
                    calc,
                )?;
                if normal_inline && align[grid_axis] == AlignSelf::Normal {
                    if let Some(ratio) = AspectRatio::preferred(style.aspect_ratio)? {
                        let edges = box_edges(style, inline_basis, calc)?;
                        let e = if style.ratio_box_sizing() == BoxSizing::ContentBox {
                            edges
                        } else {
                            [LayoutUnit::ZERO; 2]
                        };
                        let to_width = !style.writing.mode.is_vertical();
                        let transfer = |block| ratio.transfer(block - e[1], to_width) + e[0];
                        let limit = |block| {
                            clamp_stretch(style, 1, block, child_basis[1], inline_basis, calc)
                        };
                        if resolve_length(style.max_size[1], child_basis[1], calc)?.is_some() {
                            fixed_size = fixed_size.min(transfer(limit(LayoutUnit::MAX)?));
                        }
                        if resolve_length(style.min_size[1], child_basis[1], calc)?.is_some() {
                            fixed_size = fixed_size.max(transfer(limit(LayoutUnit::ZERO)?));
                        }
                        fixed_size = clamp_stretch(
                            style,
                            0,
                            fixed_size,
                            child_basis[0],
                            inline_basis,
                            calc,
                        )?;
                    }
                }
                fixed[child_axis] = Some((fixed_size, Definite(true)));
            }
            available[child_axis] = Available::Definite(available_size);
        }
        if let (None, Some((block, _)), true) = (fixed[0], fixed[1], ratio_block_stretch(1)) {
            if let Some(ratio) = AspectRatio::preferred(style.aspect_ratio)? {
                let edges = box_edges(style, child_basis[0], calc)?;
                let e = if style.ratio_box_sizing() == BoxSizing::ContentBox {
                    edges
                } else {
                    [LayoutUnit::ZERO; 2]
                };
                let to_width = !style.writing.mode.is_vertical();
                let inline = ratio.transfer(block - e[1], to_width) + e[0];
                let inline = clamp_stretch(style, 0, inline, child_basis[0], child_basis[0], calc)?;
                fixed[0] = Some((inline, Definite(true)));
                // The block size follows from the inline size again.
                fixed[1] = None;
            }
        }
        let inline_grid_axis = usize::from(orthogonal);
        let fit_inline = fixed[0].is_none()
            && matches!(available[0], Available::Definite(_))
            && (style.size[0] == LengthValue::Auto
                || style.size[0].is_intrinsic_keyword()
                || style.min_size[0].is_intrinsic_keyword()
                || style.max_size[0].is_intrinsic_keyword())
            // CSS Grid §6.2: an item with a preferred ratio stretches under
            // `normal`; an explicit non-stretch alignment fits its content
            // and the ratio transfers that size to the block axis.
            && (style.size[0].is_intrinsic_keyword()
                || style.min_size[0].is_intrinsic_keyword()
                || style.max_size[0].is_intrinsic_keyword()
                || style.aspect_ratio.is_none()
                || !matches!(align[inline_grid_axis], AlignSelf::Normal | AlignSelf::Stretch))
            && !style.leaf_sizing.is_replaced();
        Ok(Self {
            align,
            safe: alignments.map(|(_, safe)| safe),
            margin,
            space: ConstraintSpace {
                available,
                fixed,
                percent_basis: child_basis,
                new_formatting_context: true,
                writing: style.writing,
                env: parent.env,
                ..Default::default()
            },
            origin: area.map(|a| a.0),
            size,
            fit_inline,
        })
    }

    pub fn ratio_block_size(
        &self,
        style: &BoxStyle,
        edges: LayoutUnit,
        calc: &CalcTable,
    ) -> Result<Option<LayoutUnit>, UnitDiagnostic> {
        if let Some((fixed, _)) = self.space.fixed[1] {
            return Ok(Some(fixed));
        }
        let [inline, block] = self.space.percent_basis;
        let specified =
            resolve_length(style.size[1], block, calc)?.map(|size| match style.box_sizing {
                BoxSizing::ContentBox => size.max(LayoutUnit::ZERO) + edges,
                BoxSizing::BorderBox => size.max(edges),
            });
        // Normal alignment sizes an automatic block axis in the grid area.
        // Start and other fit-content alignments still use the content fit.
        let stretch = self.align[1] == AlignSelf::Normal
            && self.margin[1].iter().all(Option::is_some)
            && self.space.fixed[0].is_none();
        let size = specified.or_else(|| match self.space.available[1] {
            Available::Definite(v) if stretch => Some(v),
            _ => None,
        });
        size.map(|s| clamp_stretch(style, 1, s, block, inline, calc))
            .transpose()
    }

    /// Baseline from the item's logical start and whether the
    /// sharing group is keyed by the last spanned track (CSS Align 3 §9).
    pub fn baseline(
        &self,
        parent: Writing,
        axis: usize,
        size: LayoutUnit,
        lines: Baselines,
    ) -> Option<(LayoutUnit, bool)> {
        let last = match self.align[axis] {
            AlignSelf::Baseline => false,
            AlignSelf::LastBaseline => true,
            _ => return None,
        };
        if self.margin[axis].contains(&None) {
            return None;
        }
        let child = self.space.writing;
        let physical = axis ^ usize::from(parent.mode.is_vertical());
        let (offset, reversed) = if physical == 1 {
            (
                lines.horizontal(parent.mode, child.mode, size, last),
                parent.reversed_physical_axes()[1],
            )
        } else if child.mode.is_vertical() {
            let line = lines.for_alignment(last);
            (
                line.unwrap_or(size),
                parent.reversed_physical_axes()[0] != child.reversed_physical_axes()[0],
            )
        } else {
            return None;
        };
        Some((
            if reversed { size - offset } else { offset },
            last ^ reversed,
        ))
    }

    pub fn offset(&self, axis: usize, child_size: LayoutUnit) -> i64 {
        let [before, after] = self.margin[axis];
        let before_raw = i64::from(before.unwrap_or_default().raw());
        let free = i64::from(self.size[axis].raw())
            - i64::from(child_size.raw())
            - before_raw
            - i64::from(after.unwrap_or_default().raw());
        let adjust = match (before, after) {
            (None, None) => free.max(0) / 2,
            (None, Some(_)) => free.max(0),
            (Some(_), None) => 0,
            (Some(_), Some(_)) if self.safe[axis] && free < 0 => 0,
            (Some(_), Some(_)) => match self.align[axis] {
                AlignSelf::End | AlignSelf::FlexEnd | AlignSelf::LastBaseline => free,
                AlignSelf::Center => free / 2,
                _ => 0,
            },
        };
        self.origin[axis] + before_raw + adjust
    }
}

pub(crate) fn box_edges(
    style: &BoxStyle,
    inline: Option<LayoutUnit>,
    calc: &CalcTable,
) -> Result<[LayoutUnit; 2], UnitDiagnostic> {
    let border = style.padding_edge_inset();
    let padding = resolve_nonneg_edges(&style.padding, inline, calc)?;
    if style.writing.mode == WritingMode::HorizontalTb {
        return Ok([
            border.left + border.right + padding[3] + padding[1],
            border.top + border.bottom + padding[0] + padding[2],
        ]);
    }
    let border = logical_sides(style.writing, border);
    let padding = logical_edges(style.writing, padding);
    Ok(core::array::from_fn(|axis| {
        border[axis][0] + border[axis][1] + padding[axis][0] + padding[axis][1]
    }))
}

/// Resolve a grid item's inline border-box width from its intrinsic sizes and area offer.
pub(crate) fn resolve_fit_inline_width(
    style: &BoxStyle,
    offer_u: LayoutUnit,
    basis: Option<LayoutUnit>,
    sizes: MinMaxSizes,
    calc: &CalcTable,
) -> Result<LayoutUnit, UnitDiagnostic> {
    let edges = box_edges(style, basis, calc)?[0];
    let mut min_b = if style.min_size[0] == LengthValue::Auto || style.min_size[0].is_zero_px() {
        edges
    } else if let Some(kw) = style.min_size[0].intrinsic_keyword() {
        kw.evaluate(sizes, Some(offer_u)).unwrap_or(edges)
    } else {
        resolve_length(style.min_size[0], basis, calc)?
            .map_or(edges, |v| style.specified_border_size(v, 0, edges))
    };
    let mut max_b = if style.max_size[0] == LengthValue::Auto {
        LayoutUnit::MAX
    } else if let Some(kw) = style.max_size[0].intrinsic_keyword() {
        kw.evaluate(sizes, Some(offer_u)).unwrap_or(LayoutUnit::MAX)
    } else {
        resolve_length(style.max_size[0], basis, calc)?.map_or(LayoutUnit::MAX, |v| {
            style.specified_border_size(v, 0, edges)
        })
    };
    max_b = max_b.max(min_b);
    let preferred = if let Some(kw) = style.size[0].intrinsic_keyword() {
        kw.evaluate(sizes, Some(offer_u))
            .unwrap_or_else(|| sizes.max_content.min(offer_u).max(sizes.min_content))
    } else if let Some(v) = resolve_length(style.size[0], basis, calc)? {
        style.specified_border_size(v, 0, edges)
    } else {
        sizes.max_content.min(offer_u).max(sizes.min_content)
    };
    min_b = min_b.max(edges);
    Ok(preferred.min(max_b).max(min_b))
}

/// Apply container-level inline intrinsic sizing keywords (`min-content`, `max-content`, `fit-content`)
/// when computing a grid container's own intrinsic contribution.
pub(crate) fn apply_container_inline_keywords(
    style: &BoxStyle,
    input: &IntrinsicInput,
    raw: MinMaxSizes,
    limits: [LayoutUnit; 2],
    edges: LayoutUnit,
) -> MinMaxSizes {
    let mut min_b = limits[0] + edges;
    let mut max_b = if limits[1] == LayoutUnit::MAX {
        LayoutUnit::MAX
    } else {
        limits[1] + edges
    };
    if !input.ignore_inline_bounds {
        if let Some(kw) = style.min_size[0].intrinsic_keyword() {
            if let Some(v) = kw.evaluate(raw, None) {
                min_b = min_b.max(v);
            }
        }
        if let Some(kw) = style.max_size[0].intrinsic_keyword() {
            if let Some(v) = kw.evaluate(raw, None) {
                max_b = max_b.min(v);
            }
        }
    }
    max_b = max_b.max(min_b);
    let clamp = |v: LayoutUnit| v.min(max_b).max(min_b);
    if !input.ignore_preferred_inline_size {
        if let Some(kw) = style.size[0].intrinsic_keyword() {
            return match kw {
                SizeKeyword::MinContent => {
                    let v = clamp(raw.min_content);
                    MinMaxSizes {
                        min_content: v,
                        max_content: v,
                    }
                }
                SizeKeyword::MaxContent => {
                    let v = clamp(raw.max_content);
                    MinMaxSizes {
                        min_content: v,
                        max_content: v,
                    }
                }
                SizeKeyword::FitContent => MinMaxSizes {
                    min_content: clamp(raw.min_content),
                    max_content: clamp(raw.max_content),
                },
                _ => unreachable!(),
            };
        }
    }
    MinMaxSizes {
        min_content: clamp(raw.min_content),
        max_content: clamp(raw.max_content),
    }
}

pub(crate) fn clamp_stretch(
    style: &BoxStyle,
    axis: usize,
    size: LayoutUnit,
    basis: Option<LayoutUnit>,
    inline: Option<LayoutUnit>,
    calc: &CalcTable,
) -> Result<LayoutUnit, UnitDiagnostic> {
    let edges = box_edges(style, inline, calc)?[axis];
    let min = if style.min_size[axis] == LengthValue::Auto || style.min_size[axis].is_zero_px() {
        edges
    } else {
        resolve_length(style.min_size[axis], basis, calc)?
            .map_or(edges, |v| style.specified_border_size(v, axis, edges))
    };
    let max = if style.max_size[axis] == LengthValue::Auto {
        LayoutUnit::MAX
    } else {
        resolve_length(style.max_size[axis], basis, calc)?.map_or(LayoutUnit::MAX, |v| {
            style.specified_border_size(v, axis, edges)
        })
    };
    Ok(size.min(max).max(min))
}

pub(crate) fn row_dependent_ratio(style: &BoxStyle) -> bool {
    style.aspect_ratio.is_some()
        && style.size[0] == LengthValue::Auto
        && !style.leaf_sizing.is_replaced()
}

fn min_h_unbounded(s: &BoxStyle, calc: &CalcTable) -> bool {
    matches!(
        resolve_length(s.min_size[1], None, calc),
        Ok(None) | Ok(Some(LayoutUnit::ZERO))
    )
}

fn row_track_independent(track: &GridTrackSize, calc: &CalcTable) -> bool {
    match track {
        GridTrackSize::Auto | GridTrackSize::MinContent | GridTrackSize::MaxContent => true,
        GridTrackSize::Length(v) | GridTrackSize::FitContent(v) => !v.reads_basis(calc),
        GridTrackSize::MinLength([a, b]) => !a.reads_basis(calc) && !b.reads_basis(calc),
        GridTrackSize::MinMax(pair) => {
            row_track_independent(&pair.0, calc) && row_track_independent(&pair.1, calc)
        }
        GridTrackSize::Fr(_) => false,
    }
}

#[inline]
pub(crate) fn non_scrolling_overflow(s: &BoxStyle) -> bool {
    matches!(
        s.overflow[0],
        Overflow::Visible | Overflow::Clip | Overflow::Hidden
    ) && matches!(
        s.overflow[1],
        Overflow::Visible | Overflow::Clip | Overflow::Hidden
    ) && s.gutter_extent(0) == LayoutUnit::ZERO
        && s.gutter_extent(1) == LayoutUnit::ZERO
}

pub(crate) fn natural_grid_item(tree: &dyn LayoutTree, node: NodeKey, s: &BoxStyle) -> bool {
    if s.size[1] == LengthValue::Auto && tree.hints(node).unproven_natural_height == 0 {
        return true;
    }
    s.writing.mode == WritingMode::HorizontalTb
        && s.aspect_ratio.is_none()
        && s.size[1] == LengthValue::Auto
        && min_h_unbounded(s, tree.calc_table())
        && s.max_size[1] == LengthValue::Auto
        && if tree.has_measured_leaf(node) {
            tree.leaf_source(node)
                .flatten()
                .is_some_and(|src| src.natural_block_is_final())
        } else {
            let mut budget = 64u16;
            natural_box(tree, node, s, 12, &mut budget)
        }
}

fn natural_box(
    tree: &dyn LayoutTree,
    node: NodeKey,
    s: &BoxStyle,
    depth: u8,
    budget: &mut u16,
) -> bool {
    let calc = tree.calc_table();
    if s.display == Display::Grid {
        if !matches!(s.position, Position::Static | Position::Relative)
            || s.float != FloatSide::None
            || s.writing.mode != WritingMode::HorizontalTb
            || s.aspect_ratio.is_some()
            || s.size[1] != LengthValue::Auto
            || !min_h_unbounded(s, calc)
            || s.max_size[1] != LengthValue::Auto
            || !non_scrolling_overflow(s)
            || s.columns.is_some()
            || s.grid_container.auto_repeat[1].is_some()
            || s.gap[1].reads_basis(calc)
            || !tree.text(node).is_empty()
            || tree.text_style(node).properties.is_some()
        {
            return false;
        }
        let deps = tree.deps(node);
        if deps.percentage[1] != 0 || deps.calc[1] != 0 {
            return false;
        }
        return s.grid.rows.iter().all(|t| row_track_independent(t, calc))
            && s.grid_container.auto_tracks[1]
                .iter()
                .all(|t| row_track_independent(t, calc));
    }
    let is_flex = s.display == Display::Flex
        && (s.flex_wrap == FlexWrap::Nowrap
            || matches!(
                s.flex_direction,
                FlexDirection::Row | FlexDirection::RowReverse
            ));
    if depth == 0
        || (s.display != Display::Block && !is_flex)
        || !matches!(s.position, Position::Static | Position::Relative)
        || s.float != FloatSide::None
        || s.writing.mode != WritingMode::HorizontalTb
        || s.aspect_ratio.is_some()
        || s.size[1] != LengthValue::Auto
        || !min_h_unbounded(s, calc)
        || s.max_size[1] != LengthValue::Auto
        || !non_scrolling_overflow(s)
        || s.columns.is_some()
        || !tree.text(node).is_empty()
        || tree.text_style(node).properties.is_some()
    {
        return false;
    }
    if s.gap[1].reads_basis(calc) {
        return false;
    }
    let children = tree.children(node);
    if children.is_empty() {
        let deps = tree.deps(node);
        return deps.percentage[1] == 0 && deps.calc[1] == 0;
    }
    if children.len() > usize::from(*budget) {
        return false;
    }
    *budget -= children.len() as u16;
    let col_flex = is_flex
        && matches!(
            s.flex_direction,
            FlexDirection::Column | FlexDirection::ColumnReverse
        );
    for &c in children {
        let cs = tree.style(c);
        if cs.display == Display::None {
            continue;
        }
        if cs.float != FloatSide::None || cs.writing.mode != WritingMode::HorizontalTb {
            return false;
        }
        if cs.position == Position::Absolute {
            let cdeps = tree.deps(c);
            if s.position != Position::Relative
                || cdeps.percentage[1] != 0
                || cdeps.calc[1] != 0
                || !(tree.has_measured_leaf(c)
                    || (tree.children(c).is_empty() && tree.text(c).is_empty()))
            {
                return false;
            }
            continue;
        }
        if !matches!(cs.position, Position::Static | Position::Relative) {
            return false;
        }
        if col_flex && cs.flex_basis != LengthValue::Auto {
            return false;
        }
        let child_ok = if tree.has_measured_leaf(c) {
            tree.leaf_source(c).flatten().is_some_and(|src| {
                cs.aspect_ratio.is_none()
                    && (cs.size[1] == LengthValue::Auto
                        || matches!(resolve_length(cs.size[1], None, calc), Ok(Some(v)) if v >= LayoutUnit::ZERO))
                    && min_h_unbounded(cs, calc)
                    && cs.max_size[1] == LengthValue::Auto
                    && src.natural_block_is_final()
            })
        } else if tree.children(c).is_empty() && tree.text(c).is_empty() {
            let cdeps = tree.deps(c);
            cdeps.percentage[1] == 0
                && cdeps.calc[1] == 0
                && cdeps.available_block == 0
                && non_scrolling_overflow(cs)
                && cs.columns.is_none()
                && matches!(cs.display, Display::Block | Display::Flex | Display::Grid)
                && (cs.aspect_ratio.is_none()
                    || (col_flex
                        && cs.size[0] != LengthValue::Auto
                        && cs.size[1] == LengthValue::Auto
                        && min_h_unbounded(cs, calc)))
        } else if cs.aspect_ratio.is_none()
            && matches!(resolve_length(cs.size[1], None, calc), Ok(Some(v)) if v >= LayoutUnit::ZERO)
            && !cs.min_size[1].reads_basis(calc)
            && !cs.max_size[1].reads_basis(calc)
            && non_scrolling_overflow(cs)
            && cs.columns.is_none()
            && matches!(cs.display, Display::Block | Display::Flex | Display::Grid)
        {
            // Fixed non-percentage height isolates this subtree's block basis.
            true
        } else {
            cs.aspect_ratio.is_none()
                && cs.size[1] == LengthValue::Auto
                && min_h_unbounded(cs, calc)
                && cs.max_size[1] == LengthValue::Auto
                && natural_box(tree, c, cs, depth - 1, budget)
        };
        if !child_ok {
            return false;
        }
    }
    true
}
