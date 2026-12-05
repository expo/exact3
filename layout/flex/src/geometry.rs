//! Axis mapping and the conversion between CSS sizes and used border boxes.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_layout::*;

pub(crate) type U = LayoutUnit;
pub(crate) const ZERO: U = U::ZERO;

pub(crate) fn unit(raw: i64) -> U {
    LayoutSum::from_raw(raw).saturate_to_unit()
}

pub(crate) fn vertical(w: Writing) -> bool {
    w.mode != WritingMode::HorizontalTb
}

pub(crate) fn physical(axis: usize, w: Writing) -> usize {
    axis ^ usize::from(vertical(w))
}

pub(crate) fn dimensions(size: LayoutSize, writing: Writing) -> [U; 2] {
    let a = [size.width, size.height];
    [a[physical(0, writing)], a[physical(1, writing)]]
}

pub(crate) fn physical_size(a: [U; 2], writing: Writing) -> LayoutSize {
    LayoutSize {
        width: a[physical(0, writing)],
        height: a[physical(1, writing)],
    }
}

pub(crate) fn axis_sides(axis: usize, w: Writing) -> [usize; 2] {
    if physical(axis, w) == 0 {
        [3, 1]
    } else {
        [0, 2]
    }
}

pub(crate) fn side_array(s: LayoutSides) -> [U; 4] {
    [s.top, s.right, s.bottom, s.left]
}

pub(crate) fn outer(v: [U; 4]) -> LayoutSides {
    LayoutSides {
        top: v[0],
        right: v[1],
        bottom: v[2],
        left: v[3],
    }
}

#[derive(Clone, Copy)]
pub(crate) struct BoxMetrics {
    pub padding: LayoutSides,
    pub border: LayoutSides,
    pub edges: [U; 2],
    pub size: [Option<U>; 2],
    pub min: [U; 2],
    pub max: [Option<U>; 2],
    ratio: Option<AspectRatio>,
    ratio_edges: [U; 2],
}

impl BoxMetrics {
    pub fn new(
        s: &BoxStyle,
        basis: [Option<U>; 2],
        inline_basis: Option<U>,
        calc: &CalcTable,
        include_gutter: bool,
    ) -> Result<Self, UnitDiagnostic> {
        let padding = resolve_lengths(s.padding, [inline_basis; 4], calc)?
            .map(|p| p.unwrap_or(ZERO).max(ZERO));
        let padding_edge = if include_gutter {
            s.padding_edge_inset()
        } else {
            s.border
        };
        let border = side_array(padding_edge);
        let edges = [0, 1].map(|axis| {
            let [a, b] = axis_sides(axis, s.writing);
            padding[a] + padding[b] + border[a] + border[b]
        });
        let gutters = if include_gutter {
            [0, 1].map(|axis| s.gutter_extent(axis))
        } else {
            [ZERO; 2]
        };
        let authored_edges = [0, 1].map(|axis| edges[axis] - gutters[axis]);
        let border_size = |values| {
            let [inline, block] = resolve_lengths(values, basis, calc)?;
            let to_border = |axis: usize, length: U| {
                s.box_sizing
                    .border_size(length, authored_edges[axis])
                    .max(edges[axis])
            };
            Ok([
                inline.map(|n| to_border(0, n)),
                block.map(|n| to_border(1, n)),
            ])
        };
        let [min_inline, min_block] = border_size(s.min_size)?;
        Ok(Self {
            padding: outer(padding),
            border: padding_edge,
            edges,
            ratio: AspectRatio::preferred(s.aspect_ratio)?,
            ratio_edges: match s.ratio_box_sizing() {
                BoxSizing::ContentBox => authored_edges,
                BoxSizing::BorderBox => [ZERO; 2],
            },
            size: border_size(s.size)?,
            min: [
                min_inline.unwrap_or(edges[0]),
                min_block.unwrap_or(edges[1]),
            ],
            max: border_size(s.max_size)?,
        })
    }
    pub fn clamp(&self, axis: usize, v: U) -> U {
        v.min(self.max[axis].unwrap_or(U::MAX)).max(self.min[axis])
    }
    pub fn ratio(&self, s: &BoxStyle, to: usize, from: U) -> Option<U> {
        let edges = self.ratio_edges;
        let width = physical(to, s.writing) == 0;
        Some(self.ratio?.transfer(from - edges[1 - to], width) + edges[to])
    }
    fn constrain_ratio_inline(&self, style: &BoxStyle, mut size: U) -> U {
        if self.min[1] > self.edges[1] {
            if let Some(min) = self.ratio(style, 0, self.min[1]) {
                size = size.max(min);
            }
        }
        if let Some(max) = self.max[1].and_then(|v| self.ratio(style, 0, v.max(self.min[1]))) {
            size = size.min(max);
        }
        size
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Container {
    pub metrics: BoxMetrics,
    pub inner: [Option<U>; 2],
    pub definite: [bool; 2],
    pub ratio_axis: Option<usize>,
    pub main: usize,
    pub reverse: [bool; 2], // physical reversal by logical axis
    pub flex_reverse: [bool; 2],
    pub gap: [U; 2],
    pub writing: Writing,
}

impl Container {
    pub fn new(
        s: &BoxStyle,
        space: &ConstraintSpace,
        calc: &CalcTable,
    ) -> Result<Self, UnitDiagnostic> {
        let mut metrics =
            BoxMetrics::new(s, space.percent_basis, space.percent_basis[0], calc, true)?;
        for a in 0..2 {
            if space.ignore_own_bounds[a] {
                metrics.min[a] = metrics.edges[a];
                metrics.max[a] = None;
            }
        }
        let mut definite = [false; 2];
        let mut ratio_axis = None;
        let mut inner = [0, 1].map(|a| {
            let specified = metrics.size[a].filter(|_| !space.ignore_own_size[a]);
            let used = space.fixed[a]
                .map(|p| p.0)
                .or_else(|| specified.map(|n| metrics.clamp(a, n)))?;
            definite[a] = space.fixed[a].is_none_or(|p| p.1 .0);
            Some((used - metrics.edges[a]).max(ZERO))
        });
        for a in 0..2 {
            if inner[a].is_none() && !space.ignore_own_size[a] {
                if let Some(v) =
                    inner[1 - a].and_then(|v| metrics.ratio(s, a, v + metrics.edges[1 - a]))
                {
                    inner[a] = Some(metrics.clamp(a, v) - metrics.edges[a]);
                    definite[a] = definite[1 - a];
                    ratio_axis = Some(a);
                } else if a == 0 && s.display == Display::Flex {
                    if let Available::Definite(offer) = space.available[a] {
                        let inline = if space.ignore_own_size[1] {
                            offer
                        } else {
                            metrics.constrain_ratio_inline(s, offer)
                        };
                        inner[a] = Some(metrics.clamp(a, inline) - metrics.edges[a]);
                        definite[a] = true;
                    }
                }
            }
        }
        let main = usize::from(matches!(
            s.flex_direction,
            FlexDirection::Column | FlexDirection::ColumnReverse
        ));
        let mut flex_reverse = [false; 2];
        flex_reverse[main] = matches!(
            s.flex_direction,
            FlexDirection::RowReverse | FlexDirection::ColumnReverse
        );
        flex_reverse[1 - main] = s.flex_wrap == FlexWrap::WrapReverse;
        let reverse = [
            flex_reverse[0] ^ (s.writing.direction == Direction::Rtl),
            flex_reverse[1] ^ (s.writing.mode == WritingMode::VerticalRl),
        ];
        // The style table indexes gaps by the logical axis in which space is inserted.
        let gap = resolve_lengths(
            s.gap,
            [0, 1].map(|a| inner[a].filter(|_| definite[a])),
            calc,
        )?
        .map(|v| v.unwrap_or(ZERO).max(ZERO));
        Ok(Self {
            metrics,
            inner,
            definite,
            ratio_axis,
            main,
            reverse,
            flex_reverse,
            gap,
            writing: s.writing,
        })
    }
    pub fn used_inner(&self, axis: usize, content: U) -> U {
        self.inner[axis].unwrap_or_else(|| {
            self.metrics.clamp(axis, content + self.metrics.edges[axis]) - self.metrics.edges[axis]
        })
    }
    pub fn set_intrinsic_inline(
        &mut self,
        style: &BoxStyle,
        border: U,
        transfer_block: bool,
        calc: &CalcTable,
    ) -> Result<(), UnitDiagnostic> {
        let metrics = self.metrics;
        let mut inline = border;
        if transfer_block && self.inner[1].is_none() {
            inline = metrics.clamp(0, metrics.constrain_ratio_inline(style, inline));
            if let Some(block) = metrics.ratio(style, 1, inline) {
                let block = metrics.clamp(1, block) - metrics.edges[1];
                self.inner[1] = Some(block);
                self.definite[1] = true;
                self.ratio_axis = Some(1);
                self.gap[1] = resolve_length(style.gap[1], Some(block), calc)?
                    .unwrap_or(ZERO)
                    .max(ZERO);
            }
        }
        self.inner[0] = Some(metrics.clamp(0, inline) - metrics.edges[0]);
        Ok(())
    }
    pub fn basis(&self) -> [Option<U>; 2] {
        [0, 1].map(|a| self.inner[a].filter(|_| self.definite[a]))
    }
    pub fn item_basis(&self) -> [Option<U>; 2] {
        [self.inner[0], self.inner[1].filter(|_| self.definite[1])]
    }
    pub fn sides(&self, axis: usize) -> [usize; 2] {
        let mut sides = axis_sides(axis, self.writing);
        if self.reverse[axis] {
            sides.swap(0, 1);
        }
        sides
    }
    pub fn point(&self, pos: [i64; 2], child: [U; 2], inner: [U; 2]) -> LayoutPoint {
        let p = side_array(self.metrics.padding);
        let b = side_array(self.metrics.border);
        let coords = [0, 1].map(|a| {
            let start = axis_sides(a, self.writing)[0];
            let v = if self.reverse[a] {
                i64::from(inner[a].raw()) - pos[a] - i64::from(child[a].raw())
            } else {
                pos[a]
            };
            unit(v + i64::from(p[start].raw()) + i64::from(b[start].raw()))
        });
        LayoutPoint {
            x: coords[physical(0, self.writing)],
            y: coords[physical(1, self.writing)],
        }
    }
    pub fn physical_reverse(&self) -> [bool; 2] {
        [0, 1].map(|axis| self.reverse[physical(axis, self.writing)])
    }
}

pub(crate) fn align(s: &BoxStyle, item: &BoxStyle) -> AlignItems {
    match item.align_self {
        AlignSelf::Auto => s.align_items,
        AlignSelf::Normal => AlignItems::Normal,
        AlignSelf::Stretch => AlignItems::Stretch,
        AlignSelf::Start => AlignItems::Start,
        AlignSelf::End => AlignItems::End,
        AlignSelf::FlexStart => AlignItems::FlexStart,
        AlignSelf::FlexEnd => AlignItems::FlexEnd,
        AlignSelf::Center => AlignItems::Center,
        AlignSelf::Baseline => AlignItems::Baseline,
    }
}

pub(crate) fn solver(s: &BoxStyle) -> Solver {
    match s.display {
        Display::Flex | Display::InlineFlex => Solver::Flex,
        Display::Grid | Display::InlineGrid => Solver::Grid,
        Display::Table | Display::TableRow | Display::TableCell => Solver::Table,
        _ => Solver::Block,
    }
}
