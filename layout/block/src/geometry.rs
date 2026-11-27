use exact_layout::*;

pub(crate) type U = LayoutUnit;
pub(crate) const Z: U = U::ZERO;
pub(crate) fn sides(
    values: [LengthValue; 4],
    basis: Option<U>,
    calc: &CalcTable,
) -> Result<LayoutSides, UnitDiagnostic> {
    let [top, right, bottom, left] =
        resolve_lengths(values, [basis; 4], calc)?.map(|v| v.unwrap_or(Z));
    Ok(LayoutSides {
        top,
        right,
        bottom,
        left,
    })
}
pub(crate) fn join(a: MarginStrut, b: MarginStrut) -> MarginStrut {
    MarginStrut {
        positive: a.positive.max(b.positive),
        negative: a.negative.min(b.negative),
    }
}
pub(crate) fn margin(a: MarginStrut, b: U) -> MarginStrut {
    join(
        a,
        MarginStrut {
            positive: b.max(Z),
            negative: b.min(Z),
        },
    )
}
pub(crate) fn sum(s: MarginStrut) -> U {
    s.positive + s.negative
}
pub(crate) fn positioned(s: &BoxStyle) -> bool {
    matches!(s.position, Position::Absolute | Position::Fixed)
}
pub(crate) fn separate(s: &BoxStyle) -> bool {
    positioned(s)
        || s.float != FloatSide::None
        || matches!(
            s.display,
            Display::Flex
                | Display::InlineFlex
                | Display::Grid
                | Display::InlineGrid
                | Display::InlineBlock
                | Display::Table
                | Display::TableCell
        )
        || s.overflow
            .iter()
            .any(|v| !matches!(v, Overflow::Visible | Overflow::Clip))
}
pub(crate) fn solver(s: &BoxStyle) -> Solver {
    match s.display {
        Display::Flex | Display::InlineFlex => Solver::Flex,
        Display::Grid | Display::InlineGrid => Solver::Grid,
        Display::Table => Solver::Table,
        _ => Solver::Block,
    }
}
pub(crate) fn is_inline(s: &BoxStyle) -> bool {
    !positioned(s)
        && s.float == FloatSide::None
        && matches!(
            s.display,
            Display::Inline
                | Display::Contents
                | Display::InlineBlock
                | Display::InlineGrid
                | Display::InlineFlex
        )
}
pub(crate) fn point(x: U, y: U) -> LayoutPoint {
    LayoutPoint { x, y }
}
pub(crate) fn translate(p: LayoutPoint, d: LayoutPoint) -> LayoutPoint {
    point(p.x + d.x, p.y + d.y)
}
pub(crate) fn left(side: FloatSide, dir: Direction) -> bool {
    matches!(
        (side, dir),
        (FloatSide::Left, _)
            | (FloatSide::InlineStart, Direction::Ltr)
            | (FloatSide::InlineEnd, Direction::Rtl)
    )
}
pub(crate) fn clears(clear: ClearSide, on_left: bool, dir: Direction) -> bool {
    match clear {
        ClearSide::None => false,
        ClearSide::Both => true,
        ClearSide::Left => on_left,
        ClearSide::Right => !on_left,
        ClearSide::InlineStart => on_left == (dir == Direction::Ltr),
        ClearSide::InlineEnd => on_left == (dir == Direction::Rtl),
    }
}
#[derive(Default)]
pub(crate) struct Metrics {
    pub padding: LayoutSides,
    pub start: LayoutPoint,
    pub edges: [U; 2],
    pub size: [Option<U>; 2],
    pub min: [U; 2],
    max: [U; 2],
}
impl Metrics {
    pub fn new(
        s: &BoxStyle,
        sp: &ConstraintSpace,
        calc: &CalcTable,
    ) -> Result<Self, UnitDiagnostic> {
        let ratio = match s.aspect_ratio {
            Some(v) if v.is_nan() => return Err(UnitDiagnostic::NanInput),
            Some(v) if v.is_infinite() => return Err(UnitDiagnostic::Saturated),
            Some(v) if v > 0. => Some(f64::from(v)),
            _ => None,
        };
        let padding = sides(s.padding, sp.percent_basis[0], calc)?;
        let start = point(padding.left + s.border.left, padding.top + s.border.top);
        let edges = [
            start.x + padding.right + s.border.right,
            start.y + padding.bottom + s.border.bottom,
        ];
        let border_box = |v, axis: usize| {
            Ok(
                resolve_length(v, sp.percent_basis[axis], calc)?.map(|v| match s.box_sizing {
                    BoxSizing::BorderBox => v.max(edges[axis]),
                    BoxSizing::ContentBox => v.max(Z) + edges[axis],
                }),
            )
        };
        let mut min = [Z; 2];
        let mut max = [U::MAX; 2];
        let mut size = [None; 2];
        for a in 0..2 {
            min[a] = border_box(s.min_size[a], a)?.unwrap_or(edges[a]);
            max[a] = border_box(s.max_size[a], a)?.unwrap_or(U::MAX);
            size[a] = if let Some((fixed, _)) = sp.fixed[a] {
                Some(fixed)
            } else if sp.ignore_own_size[a] {
                None
            } else {
                border_box(s.size[a], a)?.map(|v| v.min(max[a]).max(min[a]))
            };
        }
        let transfer = |value: U, to: usize, r: f64| -> Result<U, UnitDiagnostic> {
            let e = if s.box_sizing == BoxSizing::ContentBox {
                edges
            } else {
                [Z; 2]
            };
            let n = (value - e[1 - to]).to_f64();
            let transferred =
                U::saturating_from_f64(if to == 0 { n * r } else { n / r }, Rounding::Trunc)?;
            Ok((transferred + e[to]).min(max[to]).max(min[to]))
        };
        if let (None, Some(h), Some(r)) = (size[0], size[1], ratio) {
            size[0] = Some(transfer(h, 0, r)?)
        }
        if size[0].is_none() {
            if let Available::Definite(w) = sp.available[0] {
                size[0] = Some(w.min(max[0]).max(min[0]))
            }
        }
        if let (Some(w), None, Some(r)) = (size[0], size[1], ratio) {
            size[1] = Some(transfer(w, 1, r)?)
        }
        Ok(Self {
            padding,
            start,
            edges,
            size,
            min,
            max,
        })
    }
    pub fn clamp(&self, axis: usize, border: U) -> U {
        border.min(self.max[axis]).max(self.min[axis])
    }
    pub fn used(&self, axis: usize, content: U) -> U {
        self.size[axis].unwrap_or_else(|| {
            (content + self.edges[axis])
                .min(self.max[axis])
                .max(self.min[axis])
        })
    }
    pub fn inner(&self, axis: usize) -> Option<U> {
        self.size[axis].map(|n| (n - self.edges[axis]).max(Z))
    }
    pub fn collapses_end(&self) -> bool {
        self.edges[1] == self.start.y && self.size[1].is_none() && self.min[1] == self.edges[1]
    }
    pub fn empty(&self) -> bool {
        self.edges[1] == Z && self.used(1, Z) == Z
    }
}
