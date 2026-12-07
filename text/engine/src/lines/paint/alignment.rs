use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_layout::no_std_collections::HashMap;

#[derive(Clone, Copy, Default)]
pub(in crate::lines) struct Extent {
    pub above: f64,
    pub below: f64,
}

impl Extent {
    fn height(self) -> f64 {
        self.above + self.below
    }

    fn include(&mut self, other: Self, down: f64) {
        self.above = self.above.max(other.above - down);
        self.below = self.below.max(other.below + down);
    }

    fn grow(&mut self, required: Self, align: VerticalAlign) {
        if required.height() > self.height() {
            match align {
                VerticalAlign::Top => self.below = required.height() - self.above,
                VerticalAlign::Bottom => self.above = required.height() - self.below,
                _ => unreachable!(),
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Relative {
    Baseline(f64),
    Top(f64),
    Bottom(f64),
}

#[derive(Clone, Copy)]
pub(super) struct Attachment {
    group: usize,
    relative: Relative,
}

impl Default for Attachment {
    fn default() -> Self {
        Self {
            group: 0,
            relative: Relative::Baseline(0.),
        }
    }
}

struct Group {
    inline: Option<usize>,
    style: usize,
    font: FontMetrics,
    extent: Extent,
    parent: usize,
    /// Nearest enclosing top or bottom group, or the root strut.
    anchor: usize,
    required: Option<(Extent, VerticalAlign)>,
    attachment: Attachment,
    down: f64,
}

impl Group {
    fn require(&mut self, extent: Extent, align: VerticalAlign) {
        if self
            .required
            .is_none_or(|(old, _)| extent.height() > old.height())
        {
            self.required = Some((extent, align));
        }
    }

    fn finish(&mut self) {
        if let Some((required, side)) = self.required {
            self.extent.grow(required, side);
        }
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Cells,
    Parents(Option<usize>),
    Open,
    Resolve(usize),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_walk_refuses_repeated_resolution() {
        for boxes in [8u32, 64] {
            let mut items = Items::default();
            for index in 0..boxes {
                let at = index as usize * 2;
                let node = NodeKey {
                    index,
                    generation: 0,
                };
                items.push(
                    ItemKind::InlineBoxStart {
                        node,
                        direction: Direction::Ltr,
                        continuation: false,
                        padding_start: LayoutUnit::ZERO,
                        border_start: LayoutUnit::ZERO,
                        margin_start: LayoutUnit::ZERO,
                        vertical_align: VerticalAlign::Sub,
                        paint_only: false,
                    },
                    at..at,
                    0,
                );
                items.push_text("xx", at, 0);
                items.push(
                    ItemKind::InlineBoxEnd {
                        node,
                        padding_end: LayoutUnit::ZERO,
                        border_end: LayoutUnit::ZERO,
                        margin_end: LayoutUnit::ZERO,
                    },
                    at + 2..at + 2,
                    0,
                );
            }
            let p = Prepared::new(
                &items,
                &[TextStyle::default()],
                Settings::default(),
                &mut DeterministicShaper { em: 1. },
            )
            .unwrap();
            let cells = p.flow.cells.len();
            let limit = cells + 7 * boxes as usize + 2;
            let run = |repeat_resolution| {
                let start = std::time::Instant::now();
                let mut a = Alignment::new(p.as_ref(), 0..cells);
                let mut slots = vec![
                    Slot {
                        measured: true,
                        ..Slot::default()
                    };
                    cells
                ];
                let mut steps = 0;
                loop {
                    if repeat_resolution {
                        if let Phase::Resolve(i) = a.phase {
                            if i <= boxes as usize {
                                assert!(!a.step(p.as_ref(), 0, &mut slots));
                                steps += 1;
                                a.phase = Phase::Resolve(i);
                            }
                        }
                    }
                    steps += 1;
                    if a.step(p.as_ref(), 0, &mut slots) {
                        println!(
                            "{cells} cells and {boxes} boxes: {steps} alignment steps, {:?}",
                            start.elapsed()
                        );
                        return (steps, steps <= limit);
                    }
                }
            };
            assert_eq!(run(false), (limit, true));
            assert_eq!(run(true), (limit + boxes as usize, false));
        }
    }
}

pub(super) struct Alignment {
    groups: Vec<Group>,
    active: Vec<usize>,
    by_inline: HashMap<usize, usize>,
    opening: Vec<usize>,
    cell: usize,
    end: usize,
    phase: Phase,
    pub shifted: bool,
}

impl Alignment {
    pub fn new(p: PreparedRef<'_>, cells: Range<usize>) -> Self {
        Self {
            groups: vec![Group {
                inline: None,
                style: 0,
                font: p.strut,
                extent: extents(p.strut, &p.styles[0]),
                parent: 0,
                anchor: 0,
                required: None,
                attachment: Attachment::default(),
                down: 0.,
            }],
            active: vec![0],
            by_inline: HashMap::new(),
            opening: Vec::new(),
            cell: cells.start,
            end: cells.end,
            phase: Phase::Cells,
            shifted: false,
        }
    }

    /// The cell order gives a stack walk over the clipped inline tree.
    /// Each step visits one cell or one box.
    pub fn step(&mut self, p: PreparedRef<'_>, start: usize, slots: &mut [Slot]) -> bool {
        let group = *self.active.last().unwrap_or(&0);
        let current = self.groups[group].inline;
        match self.phase {
            Phase::Cells
                if current.is_some_and(|i| {
                    self.cell == self.end || self.cell >= p.itemization.boxes[i].cells.end
                }) =>
            {
                self.close(p, group);
                self.active.pop();
            }
            Phase::Cells if self.cell == self.end => {
                self.groups[0].finish();
                self.phase = Phase::Resolve(1);
            }
            Phase::Cells => {
                let target = p.itemization.context(self.cell);
                if target == current {
                    let slot = &mut slots[self.cell - start];
                    if slot.measured {
                        slot.attachment =
                            self.attach(p, group, slot.extent, slot.align, slot.line_height);
                    }
                    self.cell += 1;
                } else {
                    self.phase = Phase::Parents(target);
                }
            }
            Phase::Parents(Some(i)) if Some(i) != current => {
                self.opening.push(i);
                self.phase = Phase::Parents(p.itemization.boxes[i].parent);
            }
            Phase::Parents(_) => self.phase = Phase::Open,
            Phase::Open => {
                if let Some(i) = self.opening.pop() {
                    let bx = &p.itemization.boxes[i];
                    let font = p.box_fonts()[i];
                    let next = self.groups.len();
                    self.by_inline.insert(i, next);
                    self.groups.push(Group {
                        inline: Some(i),
                        style: bx.style,
                        font,
                        extent: extents(font, &p.styles[bx.style]),
                        parent: group,
                        anchor: if matches!(bx.align, VerticalAlign::Top | VerticalAlign::Bottom) {
                            next
                        } else {
                            self.groups[group].anchor
                        },
                        required: None,
                        attachment: Attachment::default(),
                        down: 0.,
                    });
                    self.active.push(next);
                } else {
                    self.phase = Phase::Cells;
                }
            }
            Phase::Resolve(i) => {
                if i == self.groups.len() {
                    return true;
                }
                self.groups[i].down = self.offset(self.groups[i].attachment);
                self.phase = Phase::Resolve(i + 1);
            }
        }
        false
    }

    fn close(&mut self, p: PreparedRef<'_>, i: usize) {
        let group = &mut self.groups[i];
        group.finish();
        let align = p.itemization.boxes[group.inline.unwrap()].align;
        let (parent, extent, line_height) = (
            group.parent,
            group.extent,
            height(group.font, &p.styles[group.style]),
        );
        self.groups[i].attachment = self.attach(p, parent, extent, align, line_height);
    }

    fn attach(
        &mut self,
        p: PreparedRef<'_>,
        parent: usize,
        extent: Extent,
        align: VerticalAlign,
        line_height: f64,
    ) -> Attachment {
        self.shifted |= align != VerticalAlign::Baseline;
        let g = &mut self.groups[parent];
        let font_size = unit(f64::from(p.styles[g.style].font.size), Rounding::Trunc);
        let relative = match align {
            VerticalAlign::Top | VerticalAlign::Bottom => {
                let anchor = g.anchor;
                self.groups[anchor].require(extent, align);
                return Attachment {
                    group: anchor,
                    relative: if align == VerticalAlign::Top {
                        Relative::Top(extent.above)
                    } else {
                        Relative::Bottom(extent.below)
                    },
                };
            }
            VerticalAlign::Sub => LayoutUnit::from_raw(font_size.raw() / 5 + 64).to_f64(),
            VerticalAlign::Super => -LayoutUnit::from_raw(font_size.raw() / 3 + 64).to_f64(),
            VerticalAlign::Middle => {
                unit((extent.above - extent.below) * 0.5, Rounding::Trunc).to_f64()
                    - unit(f64::from(g.font.x_height) * 0.5, Rounding::NearestAway).to_f64()
            }
            VerticalAlign::TextTop => extent.above - f64::from(g.font.ascent),
            VerticalAlign::TextBottom => f64::from(g.font.descent) - extent.below,
            VerticalAlign::Length(LengthValue::Px(v)) => {
                -unit(f64::from(v), Rounding::Trunc).to_f64()
            }
            VerticalAlign::Length(LengthValue::Percent(v)) => {
                -unit(f64::from(v) * line_height, Rounding::Trunc).to_f64()
            }
            // An authored percentage or a `calc()` of the element's own used
            // line height (CSS 2 §10.8.1), by the shared length resolver.
            VerticalAlign::Length(value) => {
                let mut table = CalcTable::default();
                let value = match value {
                    LengthValue::Calc(CalcId(i)) => {
                        LengthValue::Calc(table.insert(p.settings.vertical_calc[i as usize]))
                    }
                    other => other,
                };
                let basis = unit(line_height, Rounding::Trunc);
                -resolve_length(value, Some(basis), &table)
                    .ok()
                    .flatten()
                    .unwrap_or_default()
                    .to_f64()
            }
            VerticalAlign::Baseline => 0.,
        };
        g.extent.include(extent, relative);
        Attachment {
            group: parent,
            relative: Relative::Baseline(relative),
        }
    }

    pub fn extent(&self) -> Extent {
        self.groups[0].extent
    }

    pub fn offset(&self, at: Attachment) -> f64 {
        let group = &self.groups[at.group];
        group.down
            + match at.relative {
                Relative::Baseline(down) => down,
                Relative::Top(above) => above - group.extent.above,
                Relative::Bottom(below) => group.extent.below - below,
            }
    }

    pub fn box_offset(&self, inline: usize) -> f64 {
        self.groups[self.by_inline[&inline]].down
    }
}
