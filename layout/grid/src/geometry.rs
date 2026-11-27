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
    let [inline, block] = match writing.mode {
        WritingMode::HorizontalTb => [[s.left, s.right], [s.top, s.bottom]],
        WritingMode::VerticalRl => [[s.top, s.bottom], [s.right, s.left]],
        WritingMode::VerticalLr => [[s.top, s.bottom], [s.left, s.right]],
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
                env: input.env,
                ..Default::default()
            },
        };
        let writing = space.writing;
        let padding = sides(
            resolve_lengths(style.padding, [space.percent_basis[0]; 4], calc)?
                .map(|v| v.unwrap_or_default().max(LayoutUnit::ZERO)),
        );
        let border = style.border;
        let padding_sides = logical_sides(writing, padding);
        let border_sides = logical_sides(writing, border);
        let start = std::array::from_fn(|a| padding_sides[a][0] + border_sides[a][0]);
        let edges = std::array::from_fn(|a| start[a] + padding_sides[a][1] + border_sides[a][1]);
        let mut limits = [[LayoutUnit::ZERO, LayoutUnit::MAX]; 2];
        let mut basis = [None; 2];
        let mut definite_block = false;
        for axis in 0..2 {
            let as_inner = |v: LayoutUnit| {
                if style.box_sizing == BoxSizing::BorderBox {
                    (v - edges[axis]).max(LayoutUnit::ZERO)
                } else {
                    v.max(LayoutUnit::ZERO)
                }
            };
            let resolve_size =
                |v| resolve_length(v, space.percent_basis[axis], calc).map(|v| v.map(as_inner));
            if !space.ignore_own_size[axis] {
                let min = resolve_size(style.min_size[axis])?.unwrap_or_default();
                let max = resolve_size(style.max_size[axis])?
                    .unwrap_or(LayoutUnit::MAX)
                    .max(min);
                limits[axis] = [min, max];
            }
            let [min, max] = limits[axis];
            let (size, definite) = if let Some((size, definite)) = space.fixed[axis] {
                (Some((size - edges[axis]).max(LayoutUnit::ZERO)), definite.0)
            } else if !space.ignore_own_size[axis] {
                let specified = resolve_size(style.size[axis])?;
                let available = match space.available[axis] {
                    Available::Definite(v) if axis == 0 && style.display == Display::Grid => {
                        Some((v - edges[axis]).max(LayoutUnit::ZERO))
                    }
                    _ => None,
                };
                (specified.or(available), specified.is_some())
            } else {
                (None, false)
            };
            basis[axis] = size.map(|v| v.max(min).min(max));
            if axis == 1 {
                definite_block = definite;
            }
        }
        Ok(Self {
            writing,
            padding,
            border,
            start,
            edges,
            basis,
            definite_block,
            limits,
            available: space.available,
            env: space.env,
            align: [style.justify_content.into(), style.align_content.into()],
        })
    }
}

pub(crate) struct ItemGeometry {
    pub align: [AlignSelf; 2],
    pub margin: [[Option<LayoutUnit>; 2]; 2],
    pub space: ConstraintSpace,
    pub origin: [i64; 2],
    pub size: [LayoutUnit; 2],
}

impl ItemGeometry {
    pub fn new(
        parent: (&BoxGeometry, &BoxStyle, &GridOptions),
        item: (GridItemStyle, &BoxStyle),
        area: [(i64, LayoutUnit); 2],
        measure: bool,
        calc: &CalcTable,
    ) -> Result<Self, UnitDiagnostic> {
        let (parent, parent_style, grid) = parent;
        let (item, style) = item;
        let align = [
            if item.justify_self == AlignSelf::Auto {
                as_self(grid.justify_items)
            } else {
                item.justify_self
            },
            if style.align_self == AlignSelf::Auto {
                as_self(parent_style.align_items)
            } else {
                style.align_self
            },
        ];
        let margin_values = resolve_lengths(style.margin, [Some(area[0].1); 4], calc)?;
        let margin = logical_sides(
            parent.writing,
            sides(margin_values.map(Option::unwrap_or_default)),
        );
        let auto = logical_sides(
            parent.writing,
            sides(margin_values.map(|v| LayoutUnit::from_raw(i32::from(v.is_none())))),
        );
        let margin = std::array::from_fn(|axis| {
            std::array::from_fn(|side| {
                (auto[axis][side] == LayoutUnit::ZERO).then_some(margin[axis][side])
            })
        });
        let size = area.map(|a| a.1);
        let mut available = [Available::MaxContent; 2];
        let mut fixed = [None; 2];
        let mut basis = [Some(size[0]), (!measure).then_some(size[1])];
        let orthogonal = (style.writing.mode == WritingMode::HorizontalTb)
            != (parent.writing.mode == WritingMode::HorizontalTb);
        for axis in 0..if measure { 1 } else { 2 } {
            let child_axis = if orthogonal { 1 - axis } else { axis };
            let available_size = (size[axis]
                - margin[axis][0].unwrap_or_default()
                - margin[axis][1].unwrap_or_default())
            .max(LayoutUnit::ZERO);
            let stretch = align[axis] == AlignSelf::Stretch
                || (align[axis] == AlignSelf::Normal && style.aspect_ratio.is_none());
            if stretch
                && !item.replaced
                && margin[axis].iter().all(Option::is_some)
                && style.size[child_axis] == LengthValue::Auto
            {
                fixed[axis] = Some((available_size, Definite(true)));
            }
            available[axis] = Available::Definite(available_size);
        }
        if orthogonal {
            available.swap(0, 1);
            fixed.swap(0, 1);
            basis.swap(0, 1);
        }
        Ok(Self {
            align,
            margin,
            space: ConstraintSpace {
                available,
                fixed,
                percent_basis: basis,
                new_formatting_context: true,
                writing: style.writing,
                env: parent.env,
                ..Default::default()
            },
            origin: area.map(|a| a.0),
            size,
        })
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
            (Some(_), Some(_)) => match self.align[axis] {
                AlignSelf::End | AlignSelf::FlexEnd => free,
                AlignSelf::Center => free.div_euclid(2),
                _ => 0,
            },
        };
        self.origin[axis] + before_raw + adjust
    }
}
