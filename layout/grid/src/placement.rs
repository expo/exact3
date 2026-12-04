#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::*;
use alloc::collections::BTreeMap;

const CELLS_PER_CHARGE: usize = 64;
pub const MAX_GRID_TRACKS: usize = 4096;

pub(crate) fn track_limit() -> LayoutRefusal {
    LayoutRefusal::GridTrackLimit {
        maximum: MAX_GRID_TRACKS,
    }
}

fn extent_after(first: i64, end: i64, start: i64, span: i64) -> Result<i64, LayoutRefusal> {
    let end = start.checked_add(span).ok_or_else(track_limit)?.max(end);
    let size = end.checked_sub(first.min(start)).ok_or_else(track_limit)?;
    if size > MAX_GRID_TRACKS as i64 {
        return Err(track_limit());
    }
    Ok(end)
}

fn line_index(line: i32, explicit: i64) -> i64 {
    let line = i64::from(line);
    if line < 0 {
        explicit + 1 + line
    } else {
        line - 1
    }
}

fn placement([start, end]: [GridLine; 2], explicit: i64) -> (Option<i64>, i64) {
    use GridLine::*;
    let line = |line| line_index(line, explicit);
    let span = |span: u32| i64::from(span.max(1));
    match (start, end) {
        (Line(a), Line(b)) => {
            let [a, b] = [line(a), line(b)];
            (Some(a.min(b)), (a - b).abs().max(1))
        }
        (Line(a), Span(n)) => (Some(line(a)), span(n)),
        (Span(n), Line(b)) => (Some(line(b) - span(n)), span(n)),
        (Line(a), Auto) => (Some(line(a)), 1),
        (Auto, Line(b)) => (Some(line(b) - 1), 1),
        (Span(n), _) | (_, Span(n)) => (None, span(n)),
        (Auto, Auto) => (None, 1),
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Item {
    pub node: NodeKey,
    definite: [Option<i64>; 2],
    start: [i64; 2],
    span: [i64; 2],
}

impl Item {
    pub fn range(self, axis: usize, first: i64) -> core::ops::Range<usize> {
        let start = (self.start[axis] - first) as usize;
        start..start + self.span[axis] as usize
    }
}

#[derive(Clone, Copy)]
struct Candidate {
    start: [i64; 2],
    cell: [i64; 2],
}

impl Candidate {
    fn new(start: [i64; 2]) -> Self {
        Self { start, cell: start }
    }

    fn advance(&mut self, span: [i64; 2]) -> bool {
        self.cell[0] += 1;
        if self.cell[0] == self.start[0] + span[0] {
            self.cell[0] = self.start[0];
            self.cell[1] += 1;
        }
        self.cell[1] == self.start[1] + span[1]
    }
}

enum Phase {
    Gather(usize),
    Sort,
    Start,
    Probe(Candidate),
    Mark(Candidate),
    Placed,
    LockRows(i64),
    ClearOccupancy,
    Done,
}

pub(crate) struct Placement {
    pub items: Vec<Item>,
    pub out_of_flow: Vec<NodeKey>,
    explicit: [i64; 2],
    pub first: [i64; 2],
    pub end: [i64; 2],
    pub coverage: [Option<BTreeMap<i64, i64>>; 2],
    children: BoxChildren,
    phase: Phase,
    ordered: BTreeMap<(i32, usize), Item>,
    queue: [Vec<usize>; 3],
    group: usize,
    index: usize,
    occupied: BTreeMap<[i64; 2], u64>,
    locked_cursor: BTreeMap<i64, i64>,
    locked_first: i64,
    max_auto_span: i64,
    minor: usize,
    dense: bool,
    cursor: [i64; 2],
}

impl Placement {
    pub fn retire(&mut self, arena: &FragmentArena) {
        arena.retire_values(core::mem::take(&mut self.ordered));
        arena.retire_values(core::mem::take(&mut self.occupied));
        arena.retire_values(core::mem::take(&mut self.locked_cursor));
        for coverage in self.coverage.iter_mut().filter_map(Option::take) {
            arena.retire_values(coverage);
        }
    }

    pub fn new(
        explicit: [usize; 2],
        flow: GridAutoFlow,
        node: NodeKey,
        children: usize,
    ) -> Result<Self, LayoutRefusal> {
        if explicit.into_iter().any(|count| count > MAX_GRID_TRACKS) {
            return Err(track_limit());
        }
        let minor = usize::from(flow.axis == GridFlowAxis::Column);
        Ok(Self {
            items: Vec::with_capacity(children),
            out_of_flow: Vec::new(),
            explicit: explicit.map(|n| n as i64),
            first: [0; 2],
            end: explicit.map(|n| n as i64),
            coverage: Default::default(),
            children: BoxChildren::new(node),
            phase: Phase::Gather(0),
            ordered: BTreeMap::new(),
            queue: Default::default(),
            group: 0,
            index: 0,
            occupied: BTreeMap::new(),
            locked_cursor: BTreeMap::new(),
            locked_first: 0,
            max_auto_span: 0,
            minor,
            dense: flow.packing == GridPacking::Dense,
            cursor: [0; 2],
        })
    }

    /// Absolute placement uses existing grid lines and the padding edges.
    pub fn positioned_lines(&self, axis: usize, [start, end]: [GridLine; 2]) -> [Option<i64>; 2] {
        use GridLine::*;
        let line = |line| line_index(line, self.explicit[axis]);
        let [start, end] = match (start, end) {
            (Line(a), Line(b)) => {
                let [a, b] = [line(a), line(b)];
                [Some(a.min(b)), (a != b).then_some(a.max(b))]
            }
            (Line(a), Span(n)) => [Some(line(a)), Some(line(a) + i64::from(n.max(1)))],
            (Span(n), Line(b)) => [Some(line(b) - i64::from(n.max(1))), Some(line(b))],
            (Line(a), Auto) => [Some(line(a)), None],
            (Auto, Line(b)) => [None, Some(line(b))],
            _ => [None; 2],
        };
        [start, end].map(|line| line.filter(|v| (self.first[axis]..=self.end[axis]).contains(v)))
    }

    pub fn step(&mut self, ctx: &StepContext<'_>) -> Result<bool, LayoutRefusal> {
        let minor = self.minor;
        let major = 1 - minor;
        match self.phase {
            Phase::Gather(i) => {
                let node = match self.children.step(ctx.tree) {
                    Some(Some(node)) => node,
                    Some(None) => return Ok(false),
                    None => {
                        self.phase = Phase::Sort;
                        return Ok(false);
                    }
                };
                self.phase = Phase::Gather(i + 1);
                let style = ctx.tree.style(node);
                if matches!(style.position, Position::Absolute | Position::Fixed) {
                    self.out_of_flow.push(node);
                    return Ok(false);
                }
                let axes: [_; 2] = core::array::from_fn(|axis| {
                    placement(style.grid_item.placement[axis], self.explicit[axis])
                });
                let definite = axes.map(|(start, _)| start);
                let span = axes.map(|(_, span)| span);
                for axis in 0..2 {
                    if span[axis] > MAX_GRID_TRACKS as i64 {
                        return Err(track_limit());
                    }
                    if let Some(start) = definite[axis] {
                        self.end[axis] =
                            extent_after(self.first[axis], self.end[axis], start, span[axis])?;
                        self.first[axis] = self.first[axis].min(start);
                        if axis == minor && definite[major].is_some() {
                            self.locked_first = self.locked_first.min(start);
                        }
                    } else if axis == minor {
                        self.max_auto_span = self.max_auto_span.max(span[axis]);
                    }
                }
                self.ordered.insert(
                    (style.order, i),
                    Item {
                        node,
                        definite,
                        start: [0; 2],
                        span,
                    },
                );
            }
            Phase::Sort => {
                if let Some((_, item)) = self.ordered.pop_first() {
                    let definite = item.definite.map(|p| p.is_some());
                    let group = match (definite[major], definite[minor]) {
                        (true, true) => 0,
                        (true, false) => 1,
                        (false, _) => 2,
                    };
                    self.queue[group].push(self.items.len());
                    self.items.push(item);
                } else {
                    self.phase = Phase::Start;
                }
            }
            Phase::Start => {
                let Some(&index) = self.queue[self.group].get(self.index) else {
                    if self.group == 2 {
                        self.phase = Phase::ClearOccupancy;
                        return Ok(false);
                    }
                    self.group += 1;
                    self.index = 0;
                    if self.group == 2 {
                        self.end[minor] = extent_after(
                            self.first[minor],
                            self.end[minor],
                            self.first[minor],
                            self.max_auto_span,
                        )?;
                        self.cursor = self.first;
                    }
                    return Ok(false);
                };
                let item = self.items[index];
                let mut start = self.first;
                let axes = item.definite;
                match self.group {
                    0 => {
                        self.phase = Phase::Mark(Candidate::new(axes.map(Option::unwrap)));
                        return Ok(false);
                    }
                    1 => {
                        start[major] = axes[major].unwrap();
                        start[minor] = self.locked_first;
                        if !self.dense {
                            start[minor] = self
                                .locked_cursor
                                .get(&start[major])
                                .copied()
                                .unwrap_or(start[minor]);
                        }
                    }
                    _ => {
                        if !self.dense {
                            start = self.cursor;
                        }
                        if let Some(locked) = axes[minor] {
                            if locked < start[minor] {
                                start[major] += 1;
                            }
                            start[minor] = locked;
                        }
                    }
                }
                self.phase = Phase::Probe(Candidate::new(start));
            }
            Phase::Probe(candidate) => {
                let item = self.items[self.queue[self.group][self.index]];
                self.phase = self.probe(candidate, item)?;
            }
            Phase::Mark(mut candidate) => {
                let item = &mut self.items[self.queue[self.group][self.index]];
                let mut cached: Option<([i64; 2], u64)> = None;
                let mut finished = false;
                for _ in 0..CELLS_PER_CHARGE {
                    let (key, bit) = occupancy_location(candidate.cell);
                    match &mut cached {
                        Some((k, bits)) if *k == key => *bits |= bit,
                        other => {
                            if let Some((prev_key, prev_bits)) = other.take() {
                                *self.occupied.entry(prev_key).or_default() |= prev_bits;
                            }
                            *other = Some((key, bit));
                        }
                    }
                    if candidate.advance(item.span) {
                        item.start = candidate.start;
                        finished = true;
                        break;
                    }
                }
                if let Some((key, bits)) = cached {
                    *self.occupied.entry(key).or_default() |= bits;
                }
                if finished {
                    self.phase = Phase::Placed;
                    return Ok(false);
                }
                self.phase = Phase::Mark(candidate);
            }
            Phase::Placed => {
                let item = self.items[self.queue[self.group][self.index]];
                for axis in 0..2 {
                    self.end[axis] = extent_after(
                        self.first[axis],
                        self.end[axis],
                        item.start[axis],
                        item.span[axis],
                    )?;
                    if let Some(coverage) = &mut self.coverage[axis] {
                        let start = item.start[axis];
                        *coverage.entry(start).or_default() += 1;
                        *coverage.entry(start + item.span[axis]).or_default() -= 1;
                    }
                }
                if self.group == 1 && !self.dense {
                    self.phase = Phase::LockRows(item.start[major]);
                    return Ok(false);
                }
                if self.group == 2 && !self.dense {
                    self.cursor = item.start;
                }
                self.index += 1;
                self.phase = Phase::Start;
            }
            Phase::LockRows(row) => {
                let item = self.items[self.queue[self.group][self.index]];
                let end = item.start[minor] + item.span[minor];
                self.locked_cursor
                    .entry(row)
                    .and_modify(|locked| *locked = (*locked).max(end))
                    .or_insert(end);
                if row + 1 == item.start[major] + item.span[major] {
                    self.index += 1;
                    self.phase = Phase::Start;
                } else {
                    self.phase = Phase::LockRows(row + 1);
                }
            }
            Phase::ClearOccupancy => {
                for _ in 0..CELLS_PER_CHARGE {
                    if self.occupied.pop_first().is_none()
                        && self.locked_cursor.pop_first().is_none()
                    {
                        self.phase = Phase::Done;
                        return Ok(true);
                    }
                }
            }
            Phase::Done => return Ok(true),
        }
        Ok(false)
    }

    fn probe(&self, mut candidate: Candidate, item: Item) -> Result<Phase, LayoutRefusal> {
        let minor = self.minor;
        let major = 1 - minor;
        let mut cached: Option<([i64; 2], u64)> = None;
        if item.span == [1, 1] && minor == 0 && !(self.group == 2 && item.definite[0].is_some()) {
            let mut col = candidate.start[0];
            let mut row = candidate.start[1];
            let first_col = self.first[0];
            let end_col = self.end[0];
            let first_row = self.first[1];
            let end_row = self.end[1];
            let mut budget = CELLS_PER_CHARGE;
            while budget > 0 {
                if self.group == 2 && col + 1 > end_col {
                    row += 1;
                    col = first_col;
                }
                if col < first_col || col + 1 > end_col {
                    extent_after(first_col, end_col, col, 1)?;
                }
                if row < first_row || row + 1 > end_row {
                    extent_after(first_row, end_row, row, 1)?;
                }
                let word = col.div_euclid(64);
                let bit_idx = col.rem_euclid(64) as u32;
                let key = [row, word];
                let bits = match cached {
                    Some((k, b)) if k == key => b,
                    _ => {
                        let b = self.occupied.get(&key).copied().unwrap_or(0);
                        cached = Some((key, b));
                        b
                    }
                };
                let shifted = bits >> bit_idx;
                if shifted & 1 == 0 {
                    return Ok(Phase::Mark(Candidate::new([col, row])));
                }
                let ones = shifted.trailing_ones() as i64;
                let to_word_end = 64 - i64::from(bit_idx);
                let mut skip = ones.min(to_word_end).min(budget as i64);
                if self.group == 2 {
                    skip = skip.min(end_col - col);
                } else if col < first_col || col + skip > end_col {
                    skip = 1;
                }
                col += skip;
                budget -= skip as usize;
            }
            return Ok(Phase::Probe(Candidate::new([col, row])));
        }
        for _ in 0..CELLS_PER_CHARGE {
            if self.group == 2 && candidate.start[minor] + item.span[minor] > self.end[minor] {
                candidate.start[major] += 1;
                candidate.start[minor] = self.first[minor];
                candidate = Candidate::new(candidate.start);
            }
            if candidate.cell == candidate.start {
                for axis in 0..2 {
                    if candidate.start[axis] < self.first[axis]
                        || candidate.start[axis] + item.span[axis] > self.end[axis]
                    {
                        extent_after(
                            self.first[axis],
                            self.end[axis],
                            candidate.start[axis],
                            item.span[axis],
                        )?;
                    }
                }
            }
            let (key, bit) = occupancy_location(candidate.cell);
            let bits = match cached {
                Some((k, b)) if k == key => b,
                _ => {
                    let b = self.occupied.get(&key).copied().unwrap_or(0);
                    cached = Some((key, b));
                    b
                }
            };
            if bits & bit != 0 {
                if self.group == 2 && item.definite[minor].is_some() {
                    candidate.start[major] += 1;
                } else {
                    candidate.start[minor] += 1;
                }
                candidate = Candidate::new(candidate.start);
            } else if candidate.advance(item.span) {
                return Ok(Phase::Mark(Candidate::new(candidate.start)));
            }
        }
        Ok(Phase::Probe(candidate))
    }
}

fn occupancy_location([column, row]: [i64; 2]) -> ([i64; 2], u64) {
    ([row, column.div_euclid(64)], 1 << column.rem_euclid(64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_occupied_probe_batch_stops_after_64_cells() {
        let mut grid =
            Placement::new([2_000, 1], GridAutoFlow::default(), NodeKey::default(), 1).unwrap();
        for column in 0..2_000 {
            let (key, bit) = occupancy_location([column, 0]);
            *grid.occupied.entry(key).or_default() |= bit;
        }
        grid.group = 2;
        let item = Item {
            node: NodeKey::default(),
            definite: [None; 2],
            start: [0, 0],
            span: [1, 1],
        };
        let mut candidate = Candidate::new([0, 0]);
        for batch in 1..=16 {
            let Phase::Probe(next) = grid.probe(candidate, item).unwrap() else {
                panic!("the probe ran past the occupied tracks");
            };
            assert_eq!(next.start, [batch * 64, 0]);
            candidate = next;
        }
    }
}
