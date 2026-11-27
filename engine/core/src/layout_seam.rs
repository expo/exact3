//! Candidate layout in slot pages. Geometry is relative to the parent content
//! node's border-box origin. Each root has independent available space.
mod session;
use crate::{
    journal::TxnJournal, scene_delta::Text, slot::PagedColumn, style_ir::*, CoreFault, SlotId,
};
use alloc::vec::Vec;
/// Number of layout levels, including the root, supported by the solver.
pub const MAX_LAYOUT_DEPTH: u16 = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Constraints {
    pub width: i32,
    pub height: i32,
}
impl Constraints {
    pub const fn new(width: i32, height: i32) -> Self {
        Self { width, height }
    }
    fn validate(self) -> Result<Self, CoreFault> {
        if self.width < 0 || self.height < 0 {
            return Err(CoreFault::OutOfBounds);
        }
        Ok(self)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Measurement {
    pub width: i32,
    pub height: i32,
    pub baseline: i32,
}
pub trait TextMeasurer {
    /// Width, font size, result and baseline all use 1/64 px.
    fn measure(&self, text: &str, font_size: i32, width: i32) -> Result<Measurement, CoreFault>;
}
pub struct Monospace;
impl TextMeasurer for Monospace {
    fn measure(&self, text: &str, font_size: i32, width: i32) -> Result<Measurement, CoreFault> {
        let advance = (font_size / 2).max(1);
        let wrap = (width / advance).max(1) as usize;
        let mut widest = 0;
        let mut lines = 0usize;
        for line in text.split('\n') {
            let n = line.chars().count();
            widest = widest.max(n.min(wrap));
            lines = lines
                .checked_add(n.max(1).div_ceil(wrap))
                .ok_or(CoreFault::IntegerOverflow)?;
        }
        Ok(Measurement {
            width: mul(usize_i32(widest)?, advance)?.min(width),
            height: mul(usize_i32(lines)?, font_size)?,
            baseline: font_size - font_size / 4,
        })
    }
}
fn usize_i32(n: usize) -> Result<i32, CoreFault> {
    i32::try_from(n).map_err(|_| CoreFault::IntegerOverflow)
}
fn add(a: i32, b: i32) -> Result<i32, CoreFault> {
    a.checked_add(b).ok_or(CoreFault::IntegerOverflow)
}
fn mul(a: i32, b: i32) -> Result<i32, CoreFault> {
    a.checked_mul(b).ok_or(CoreFault::IntegerOverflow)
}
fn inset(n: i32, pad: i32) -> i32 {
    n.saturating_sub(pad).max(0)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutKind {
    Container,
    Text,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutCounters {
    pub nodes_measured: u64,
    pub containers_laid_out: u64,
    pub boundary_short_circuits: u64,
    pub rollback_records_replayed: u64,
    pub child_visits: u64,
    pub restyle_visits: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutOutput {
    pub parent: Option<SlotId>,
    pub rect: Rect,
    pub baseline: i32,
    pub color: u32,
    pub font_size: i32,
    pub direction: Direction,
    pub display: Display,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Available {
    space: Constraints,
    fill_width: bool,
    fill_height: bool,
}
impl Available {
    fn root(space: Constraints) -> Self {
        Self {
            space,
            fill_width: true,
            fill_height: false,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LayoutRow {
    kind: LayoutKind,
    text: Text,
    site: StyleSite,
    state: SelectorState,
    style: ComputedStyle,
    inline: InlineStyle,
    parent: Option<SlotId>,
    first: Option<SlotId>,
    last: Option<SlotId>,
    prev: Option<SlotId>,
    next: Option<SlotId>,
    // Each inherited input has its own list of direct consumers.
    subscribers: [Option<SlotId>; 4],
    inherit_prev: [Option<SlotId>; 4],
    inherit_next: [Option<SlotId>; 4],
    available: Available,
    measured: Measurement,
    rect: Rect,
    baseline: i32,
    dirty: bool,
    participates: bool,
}
impl LayoutRow {
    pub(crate) fn try_copy(&self) -> Result<Self, CoreFault> {
        Ok(Self {
            text: self.text.clone(),
            site: self.site.clone(),
            state: self.state.try_copy()?,
            style: self.style.try_copy()?,
            inline: self.inline.try_copy()?,
            ..*self
        })
    }
    fn output(&self) -> LayoutOutput {
        LayoutOutput {
            parent: self.parent,
            rect: self.rect,
            baseline: self.baseline,
            color: self.style.color,
            font_size: self.style.font_size,
            direction: self.style.direction,
            display: self.style.display,
        }
    }
    fn outer(&self) -> Measurement {
        Measurement {
            width: self.rect.width,
            height: self.rect.height,
            baseline: self.baseline,
        }
    }
}
#[derive(Default)]
pub struct LayoutSeam {
    pub(crate) rows: PagedColumn<LayoutRow>,
    dirty: Vec<SlotId>,
    pub(crate) touched: Vec<SlotId>,
    #[cfg(debug_assertions)]
    counters: LayoutCounters,
}
impl LayoutSeam {
    pub(crate) fn begin(&mut self) {
        #[cfg(debug_assertions)]
        {
            self.counters = LayoutCounters::default();
        }
        debug_assert!(self.dirty.is_empty() && self.touched.is_empty());
    }
    pub(crate) fn commit(&mut self) {
        self.dirty.clear();
        self.touched.clear();
    }
    pub(crate) fn rollback_row(
        &mut self,
        slot: u32,
        old: Option<(u32, LayoutRow)>,
    ) -> Result<(), CoreFault> {
        *self.rows.rows.get_mut(slot).ok_or(CoreFault::OutOfBounds)? = old;
        #[cfg(debug_assertions)]
        {
            self.counters.rollback_records_replayed += 1;
        }
        Ok(())
    }
    pub(crate) fn rollback_page(&mut self, slot: u32) -> Result<(), CoreFault> {
        self.rows.rows.discard_page(slot)?;
        #[cfg(debug_assertions)]
        {
            self.counters.rollback_records_replayed += 1;
        }
        Ok(())
    }
    pub fn counters(&self) -> LayoutCounters {
        #[cfg(debug_assertions)]
        {
            self.counters
        }
        #[cfg(not(debug_assertions))]
        {
            Default::default()
        }
    }
    pub fn output(&self, id: SlotId) -> Option<LayoutOutput> {
        self.rows.get(id).map(LayoutRow::output)
    }
    pub fn style(&self, id: SlotId) -> Option<&ComputedStyle> {
        self.rows.get(id).map(|r| &r.style)
    }
    pub(crate) fn require_container(&self, id: SlotId) -> Result<(), CoreFault> {
        if self.row(id)?.kind != LayoutKind::Container {
            return Err(CoreFault::TypeMismatch);
        }
        Ok(())
    }
    fn row(&self, id: SlotId) -> Result<&LayoutRow, CoreFault> {
        self.rows.get(id).ok_or(CoreFault::StaleSlot)
    }
    fn log(&mut self, id: SlotId, j: &mut TxnJournal) -> Result<(), CoreFault> {
        if j.before_layout(id.slot, &mut self.rows)? {
            self.touched.try_reserve(1)?;
            self.touched.push(id);
        }
        Ok(())
    }
    fn edit(&mut self, id: SlotId, j: &mut TxnJournal) -> Result<&mut LayoutRow, CoreFault> {
        self.log(id, j)?;
        self.rows
            .rows
            .get_mut(id.slot)
            .and_then(Option::as_mut)
            .filter(|(g, _)| *g == id.generation)
            .map(|(_, r)| r)
            .ok_or(CoreFault::StaleSlot)
    }
    fn invalidate(&mut self, id: SlotId, j: &mut TxnJournal) -> Result<(), CoreFault> {
        if !self.row(id)?.dirty {
            self.dirty.try_reserve(1)?;
            self.edit(id, j)?.dirty = true;
            self.dirty.push(id);
        }
        Ok(())
    }
    fn mount(
        &mut self,
        id: SlotId,
        mut row: LayoutRow,
        j: &mut TxnJournal,
    ) -> Result<(), CoreFault> {
        if let Some(p) = row.parent {
            let parent = self.row(p)?;
            if parent.kind != LayoutKind::Container {
                return Err(CoreFault::TypeMismatch);
            }
            row.prev = parent.last;
            if let Some(prev) = row.prev {
                self.edit(prev, j)?.next = Some(id);
                self.last(prev, false, j)?;
            }
            let parent = self.edit(p, j)?;
            parent.first = parent.first.or(Some(id));
            parent.last = Some(id);
            self.invalidate(p, j)?;
            row.site.last(&mut row.state, true)?;
        }
        #[cfg(debug_assertions)]
        {
            self.counters.restyle_visits += 1;
        }
        row.style = row.site.compute(
            &row.state,
            &row.inline,
            row.parent.and_then(|p| self.style(p)),
        )?;
        self.log(id, j)?;
        let inherits = row.style.inherits;
        self.rows.insert(id, row)?;
        self.subscribe(id, 0, inherits, j)?;
        self.invalidate(id, j)
    }
    pub(crate) fn place_before(
        &mut self,
        id: SlotId,
        parent: SlotId,
        before: Option<SlotId>,
        forward: Option<bool>,
        j: &mut TxnJournal,
    ) -> Result<(), CoreFault> {
        let row = self.row(id)?;
        if row.parent != Some(parent) || before == Some(id) {
            return Err(CoreFault::StaleBase);
        }
        let (prev, next) = (row.prev, row.next);
        if next == before {
            return Ok(());
        }
        if let Some(b) = before {
            if self.row(b)?.parent != Some(parent) {
                return Err(CoreFault::StaleBase);
            }
        }
        // In a settled vertical flow a permutation preserves the total extent.
        // Reposition only the intersected rows. A changed first baseline, an
        // unsettled extent or a horizontal flow goes through the regular solver.
        let container = self.row(parent)?;
        let patch = if let Some(forward) = forward.filter(|_| {
            !container.dirty
                && row.participates
                && container.participates
                && !(container.style.display == Display::Flex
                    && container.style.flex_direction == FlexDirection::Row)
        }) {
            let basis = container.available.space.width;
            let edge = add(
                dimension(container.style.padding, basis)?,
                dimension(container.style.border, basis)?,
            )?;
            let begin = if forward { Some(id) } else { before };
            begin
                .and_then(|h| self.rows.get(h))
                .filter(|r| r.participates && r.rect.y > edge)
                .map(|r| {
                    (
                        if forward { next } else { Some(id) },
                        if forward { before } else { next },
                        r.rect.y,
                        container.style.gap,
                        basis,
                    )
                })
        } else {
            None
        };
        let was_last = container.last;
        if let Some(prev) = prev {
            self.edit(prev, j)?.next = next
        } else {
            self.edit(parent, j)?.first = next
        }
        if let Some(next) = next {
            self.edit(next, j)?.prev = prev
        } else {
            self.edit(parent, j)?.last = prev
        }
        let left = if let Some(b) = before {
            self.row(b)?.prev
        } else {
            self.row(parent)?.last
        };
        if let Some(l) = left {
            self.edit(l, j)?.next = Some(id)
        } else {
            self.edit(parent, j)?.first = Some(id)
        }
        if let Some(b) = before {
            self.edit(b, j)?.prev = Some(id)
        } else {
            self.edit(parent, j)?.last = Some(id)
        }
        let r = self.edit(id, j)?;
        r.prev = left;
        r.next = before;
        let last = self.row(parent)?.last;
        if was_last != last {
            if let Some(l) = was_last {
                self.last(l, false, j)?
            }
            if let Some(l) = last {
                self.last(l, true, j)?
            }
        }
        if let Some((mut cursor, stop, mut y, gap, basis)) = patch {
            let gap = dimension(gap, basis)?;
            while cursor != stop {
                let h = cursor.ok_or(CoreFault::StaleBase)?;
                #[cfg(debug_assertions)]
                {
                    self.counters.child_visits += 1;
                }
                let row = self.row(h)?;
                cursor = row.next;
                if row.participates {
                    let height = row.rect.height;
                    if row.rect.y != y {
                        self.edit(h, j)?.rect.y = y;
                    }
                    if cursor != stop {
                        y = add(add(y, height)?, gap)?;
                    }
                }
            }
            Ok(())
        } else {
            self.invalidate(parent, j)
        }
    }
    pub(crate) fn unmount(&mut self, id: SlotId, j: &mut TxnJournal) -> Result<(), CoreFault> {
        let Some(row) = self.rows.get(id) else {
            return Ok(());
        };
        let (parent, prev, next, mut child) = (row.parent, row.prev, row.next, row.first);
        self.subscribe(id, row.style.inherits, 0, j)?;
        if let Some(p) = parent {
            if let Some(prev) = prev {
                self.edit(prev, j)?.next = next;
            } else {
                self.edit(p, j)?.first = next;
            }
            if let Some(next) = next {
                self.edit(next, j)?.prev = prev;
            } else {
                self.edit(p, j)?.last = prev;
                if let Some(prev) = prev {
                    self.last(prev, true, j)?;
                }
            }
            self.invalidate(p, j)?;
        }
        while let Some(c) = child {
            let row = self.edit(c, j)?;
            row.inherit_next = [None; 4];
            row.inherit_prev = [None; 4];
            child = row.next;
            row.parent = None;
            row.prev = None;
            row.next = None;
            row.available = Available::root(row.available.space);
            row.site.last(&mut row.state, false)?;
            self.restyle(c, j)?;
            self.invalidate(c, j)?;
        }
        self.log(id, j)?;
        self.rows.remove(id);
        Ok(())
    }
    pub(crate) fn set_text(
        &mut self,
        id: SlotId,
        text: &Text,
        j: &mut TxnJournal,
    ) -> Result<(), CoreFault> {
        if self
            .rows
            .get(id)
            .is_some_and(|r| r.kind == LayoutKind::Text && r.text != *text)
        {
            self.edit(id, j)?.text = text.clone();
            self.invalidate(id, j)?;
        }
        Ok(())
    }
    fn last(&mut self, id: SlotId, on: bool, j: &mut TxnJournal) -> Result<(), CoreFault> {
        let row = self.edit(id, j)?;
        if row.site.last(&mut row.state, on)? {
            self.restyle(id, j)?;
        }
        Ok(())
    }
    fn subscribe(
        &mut self,
        id: SlotId,
        old: u8,
        new: u8,
        j: &mut TxnJournal,
    ) -> Result<(), CoreFault> {
        if old == new {
            return Ok(());
        }
        let Some(parent) = self.row(id)?.parent else {
            return Ok(());
        };
        for port in 0..4 {
            let bit = 1 << port;
            if (old ^ new) & bit == 0 {
                continue;
            }
            if new & bit != 0 {
                let head = self.row(parent)?.subscribers[port];
                if let Some(next) = head {
                    self.edit(next, j)?.inherit_prev[port] = Some(id);
                }
                self.edit(parent, j)?.subscribers[port] = Some(id);
                self.edit(id, j)?.inherit_next[port] = head;
            } else {
                let row = self.row(id)?;
                let (prev, next) = (row.inherit_prev[port], row.inherit_next[port]);
                if let Some(prev) = prev {
                    self.edit(prev, j)?.inherit_next[port] = next;
                } else {
                    self.edit(parent, j)?.subscribers[port] = next;
                }
                if let Some(next) = next {
                    self.edit(next, j)?.inherit_prev[port] = prev;
                }
                let row = self.edit(id, j)?;
                row.inherit_prev[port] = None;
                row.inherit_next[port] = None;
            }
        }
        Ok(())
    }
    fn restyle(&mut self, id: SlotId, j: &mut TxnJournal) -> Result<(), CoreFault> {
        let mut todo = Vec::new();
        todo.try_reserve(1)?;
        todo.push(id);
        while let Some(id) = todo.pop() {
            #[cfg(debug_assertions)]
            {
                self.counters.restyle_visits += 1;
            }
            let row = self.row(id)?;
            let new = row.site.compute(
                &row.state,
                &row.inline,
                row.parent.and_then(|p| self.style(p)),
            )?;
            if new == row.style {
                continue;
            }
            let changes = new.inherited_changes(&row.style);
            for (port, head) in row.subscribers.iter().enumerate() {
                let bit = 1 << port;
                if changes & bit == 0 {
                    continue;
                }
                let mut child = *head;
                while let Some(c) = child {
                    let consumer = self.row(c)?;
                    // Union of changed input lists, visiting the cascade once per consumer.
                    if consumer.style.inherits & changes & (bit - 1) == 0 {
                        todo.try_reserve(1)?;
                        todo.push(c);
                    }
                    child = consumer.inherit_next[port];
                }
            }
            self.subscribe(id, row.style.inherits, new.inherits, j)?;
            let relayout = !new.layout_equal(&self.row(id)?.style);
            self.edit(id, j)?.style = new;
            if relayout {
                self.invalidate(id, j)?;
            }
        }
        Ok(())
    }
    pub(crate) fn flush(
        &mut self,
        j: &mut TxnJournal,
        measurer: &dyn TextMeasurer,
    ) -> Result<(), CoreFault> {
        self.flush_boundaries(j, measurer, |before, after| before == after)
    }
    fn flush_boundaries(
        &mut self,
        j: &mut TxnJournal,
        measurer: &dyn TextMeasurer,
        same: impl Fn(Measurement, Measurement) -> bool,
    ) -> Result<(), CoreFault> {
        let mut cursor = 0;
        while let Some(&id) = self.dirty.get(cursor) {
            cursor += 1;
            let Some(row) = self.rows.get(id).filter(|r| r.dirty) else {
                continue;
            };
            let (parent, before, available) = (row.parent, row.outer(), row.available);
            let was_visible = row.participates;
            let after = self.solve(id, available, j, measurer, 0)?;
            if let Some(p) = parent {
                if was_visible == self.row(id)?.participates && same(before, after) {
                    #[cfg(debug_assertions)]
                    {
                        self.counters.boundary_short_circuits += 1;
                    }
                } else {
                    self.invalidate(p, j)?;
                }
            }
        }
        self.dirty.clear();
        Ok(())
    }
    fn solve(
        &mut self,
        id: SlotId,
        available: Available,
        j: &mut TxnJournal,
        measurer: &dyn TextMeasurer,
        depth: u16,
    ) -> Result<Measurement, CoreFault> {
        let row = self.row(id)?;
        if !row.dirty && row.available == available {
            return Ok(row.outer());
        }
        if depth >= MAX_LAYOUT_DEPTH {
            return Err(CoreFault::DepthBudgetExceeded);
        }
        #[cfg(debug_assertions)]
        {
            self.counters.nodes_measured += 1;
        }
        let row = self.row(id)?;
        let style = &row.style;
        let space = available.space;
        let width = style
            .width
            .length(space.width)?
            .map(|v| v.max(0))
            .or(available.fill_width.then_some(space.width));
        let height = style
            .height
            .length(space.height)?
            .map(|v| v.max(0))
            .or(available.fill_height.then_some(space.height));
        let edge = add(
            dimension(style.padding, space.width)?,
            dimension(style.border, space.width)?,
        )?;
        let edges = mul(edge, 2)?;
        let content = Constraints::new(
            inset(width.unwrap_or(space.width), edges),
            inset(height.unwrap_or(space.height), edges),
        );
        let hidden = style.display == Display::None;
        let measured = if hidden {
            Measurement::default()
        } else if row.kind == LayoutKind::Text {
            let text = row.text.try_string()?;
            let result = measurer.measure(&text, style.font_size, content.width)?;
            if result.width < 0
                || result.height < 0
                || !(0..=result.height).contains(&result.baseline)
            {
                return Err(CoreFault::OutOfBounds);
            }
            result
        } else {
            let flow = Flow {
                row: style.display == Display::Flex && style.flex_direction == FlexDirection::Row,
                align: if style.display == Display::Block {
                    Align::Stretch
                } else {
                    style.align
                },
                rtl: style.direction == Direction::Rtl,
                gap: if style.display == Display::Flex {
                    dimension(style.gap, space.width)?
                } else {
                    0
                },
                edge,
                content,
                definite_height: height.is_some(),
            };
            self.flow(row.first, flow, j, measurer, depth + 1)?
        };
        let row = self.edit(id, j)?;
        row.measured = measured;
        row.rect.width = if hidden {
            0
        } else {
            match width {
                Some(width) => width,
                None => add(measured.width, edges)?,
            }
        };
        row.rect.height = if hidden {
            0
        } else {
            match height {
                Some(height) => height,
                None => add(measured.height, edges)?,
            }
        };
        row.baseline = if hidden {
            0
        } else {
            add(edge, measured.baseline)?.min(row.rect.height)
        };
        row.available = available;
        row.dirty = false;
        row.participates = !hidden;
        Ok(row.outer())
    }
    fn flow(
        &mut self,
        first: Option<SlotId>,
        flow: Flow,
        j: &mut TxnJournal,
        measurer: &dyn TextMeasurer,
        depth: u16,
    ) -> Result<Measurement, CoreFault> {
        #[cfg(debug_assertions)]
        {
            self.counters.containers_laid_out += 1;
        }
        let mut cursor = 0;
        let mut cross = 0;
        let mut baseline = 0;
        let mut occupied = false;
        let mut child = first;
        while let Some(id) = child {
            #[cfg(debug_assertions)]
            {
                self.counters.child_visits += 1;
            }
            let size = self.solve(
                id,
                Available {
                    space: flow.content,
                    fill_width: !flow.row && flow.align == Align::Stretch,
                    fill_height: flow.row && flow.align == Align::Stretch && flow.definite_height,
                },
                j,
                measurer,
                depth,
            )?;
            let row = self.row(id)?;
            child = row.next;
            if row.style.display == Display::None {
                continue;
            }
            if occupied {
                cursor = add(cursor, flow.gap)?;
            }
            let (main_size, cross_size, cross_space) = if flow.row {
                (size.width, size.height, flow.content.height)
            } else {
                (size.height, size.width, flow.content.width)
            };
            let free = cross_space
                .checked_sub(cross_size)
                .ok_or(CoreFault::IntegerOverflow)?;
            let offset = match flow.align {
                Align::Center if !flow.row || flow.definite_height => free / 2,
                Align::End if !flow.row || flow.definite_height => free,
                _ => 0,
            };
            let (x, y) = if flow.row {
                (cursor, offset)
            } else {
                (offset, cursor)
            };
            let x = if flow.rtl {
                flow.content
                    .width
                    .checked_sub(add(x, size.width)?)
                    .ok_or(CoreFault::IntegerOverflow)?
            } else {
                x
            };
            let (x, y) = (add(flow.edge, x)?, add(flow.edge, y)?);
            if (row.rect.x, row.rect.y) != (x, y) {
                let r = self.edit(id, j)?;
                r.rect.x = x;
                r.rect.y = y;
            }
            if !occupied {
                baseline = add(y - flow.edge, size.baseline)?;
            }
            occupied = true;
            cursor = add(cursor, main_size)?;
            cross = cross.max(cross_size);
        }
        let (width, height) = if flow.row {
            (cursor, cross)
        } else {
            (cross, cursor)
        };
        Ok(Measurement {
            width,
            height,
            baseline,
        })
    }
}
fn dimension(v: StyleValue, basis: i32) -> Result<i32, CoreFault> {
    Ok(v.length(basis)?.unwrap_or(0).max(0))
}
struct Flow {
    row: bool,
    align: Align,
    rtl: bool,
    gap: i32,
    edge: i32,
    content: Constraints,
    definite_height: bool,
}

#[cfg(test)]
use crate as engine;
#[cfg(test)]
#[path = "../tests/layout_seam/seeds.rs"]
mod seeds;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::CoreSession;

    #[cfg(debug_assertions)]
    #[test]
    fn boundary_observer_rejects_unconditional_parent_invalidation() {
        let c = seeds::edit_list(|t| {
            let s = &mut t.session;
            s.layout
                .flush_boundaries(&mut s.scratch.journal, &Monospace, |_, _| false)
        });
        assert!(!seeds::isolated(c));
        assert_eq!((c.containers_laid_out, c.child_visits), (1, 10_000));
    }

    #[test]
    fn refusal_observer_rejects_skipped_layout_replay() {
        for skip in [false, true] {
            let mut s = CoreSession::new(4);
            let (root, children) = seeds::list(&mut s, 4);
            let image = |s: &CoreSession| {
                core::iter::once(root)
                    .chain(children.iter().copied())
                    .map(|id| s.layout.row(id).unwrap().clone())
                    .collect::<Vec<_>>()
            };
            let before = image(&s);
            seeds::refuse(&mut s, children[1], |q| {
                if skip {
                    q.turn.session.scratch.journal.drop_layout_records();
                }
            });
            assert_eq!(image(&s) == before, !skip);
            let next = s.turn(|t| t.into_view(|q| q.layout(children[1]))).unwrap();
            assert_eq!(next == before[2].output(), !skip);
        }
    }
}
