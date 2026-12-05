//! Two-axis virtualized window (`LLP 1172.002` E1/E3/E6, `LLP 1209.010` D2).
//!
//! Realizes strictly `O(viewport)` cells over `(sticky_rows ∪ visible_rows) ×
//! (sticky_cols ∪ visible_cols)` with zero engine wake on quiet scroll frames
//! (E1) and proportional-to-change arrival/departure deltas (E3).

use crate::CoreFault;
use alloc::{collections::BTreeMap, vec::Vec};
use core::ops::Range;

/// Logical `(row, col)` cell coordinate in a 2D virtualized grid or table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CellCoord {
    pub row: u32,
    pub col: u32,
}

/// Stable realization identity assigned to a mounted 2D viewport cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CellId(pub u64);

/// Delta produced by one 2D viewport step (`LLP 1172.002` E1, E3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window2DDelta {
    /// False on a quiet scroll frame: no engine wake and no batch sent (E1).
    pub woke_engine: bool,
    /// Newly realized cells strictly proportional to entered perimeter (E3).
    pub entered: Vec<(CellCoord, CellId)>,
    /// Unmounted cells strictly proportional to exited perimeter (E3).
    pub left: Vec<(CellCoord, CellId)>,
}

impl Window2DDelta {
    fn quiet() -> Self {
        Self {
            woke_engine: false,
            entered: Vec::new(),
            left: Vec::new(),
        }
    }
}

/// Two-axis viewport window supporting sticky header rows and sticky leading
/// columns with `O(viewport)` realization (`LLP 1172.002` E6).
#[derive(Clone, Debug)]
pub struct Window2D {
    total_rows: u32,
    total_cols: u32,
    sticky_rows: u32,
    sticky_cols: u32,
    visible_rows: Range<u32>,
    visible_cols: Range<u32>,
    version: u64,
    next_id: u64,
    realized: BTreeMap<CellCoord, CellId>,
}

impl Window2D {
    /// Create a 2D virtualized window over `total_rows × total_cols` with
    /// pinned `sticky_rows` and `sticky_cols`.
    pub fn new(
        total_rows: u32,
        total_cols: u32,
        sticky_rows: u32,
        sticky_cols: u32,
    ) -> Result<Self, CoreFault> {
        if sticky_rows > total_rows || sticky_cols > total_cols {
            return Err(CoreFault::OutOfBounds);
        }
        Ok(Self {
            total_rows,
            total_cols,
            sticky_rows,
            sticky_cols,
            visible_rows: 0..0,
            visible_cols: 0..0,
            version: 0,
            next_id: 1,
            realized: BTreeMap::new(),
        })
    }

    pub fn visible_rows(&self) -> Range<u32> {
        self.visible_rows.clone()
    }

    pub fn visible_cols(&self) -> Range<u32> {
        self.visible_cols.clone()
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn realized_count(&self) -> usize {
        self.realized.len()
    }

    pub fn cell_id(&self, coord: CellCoord) -> Option<CellId> {
        self.realized.get(&coord).copied()
    }

    fn in_active_window(
        sticky_rows: u32,
        sticky_cols: u32,
        rows: &Range<u32>,
        cols: &Range<u32>,
        coord: CellCoord,
    ) -> bool {
        let row_active = coord.row < sticky_rows || rows.contains(&coord.row);
        let col_active = coord.col < sticky_cols || cols.contains(&coord.col);
        row_active && col_active
    }

    /// Advance the viewport to `next_rows × next_cols`.
    ///
    /// - Returns a quiet delta (`woke_engine: false`) if the active window is
    ///   unchanged (`LLP 1172.002` E1).
    /// - Retains the `CellId` of every cell in the intersection and touches
    ///   strictly arrived/departed cells (`LLP 1172.002` E3, E6).
    pub fn scroll_step(
        &mut self,
        next_rows: Range<u32>,
        next_cols: Range<u32>,
    ) -> Result<Window2DDelta, CoreFault> {
        if next_rows.start > next_rows.end
            || next_rows.end > self.total_rows
            || next_cols.start > next_cols.end
            || next_cols.end > self.total_cols
        {
            return Err(CoreFault::OutOfBounds);
        }
        if next_rows == self.visible_rows && next_cols == self.visible_cols {
            return Ok(Window2DDelta::quiet());
        }

        let mut left = Vec::new();
        for (&coord, &id) in &self.realized {
            if !Self::in_active_window(
                self.sticky_rows,
                self.sticky_cols,
                &next_rows,
                &next_cols,
                coord,
            ) {
                left.push((coord, id));
            }
        }
        for &(coord, _) in &left {
            self.realized.remove(&coord);
        }

        let mut entered = Vec::new();
        let active_rows =
            (0..self.sticky_rows).chain(next_rows.start.max(self.sticky_rows)..next_rows.end);
        for row in active_rows {
            let active_cols =
                (0..self.sticky_cols).chain(next_cols.start.max(self.sticky_cols)..next_cols.end);
            for col in active_cols {
                let coord = CellCoord { row, col };
                if !self.realized.contains_key(&coord) {
                    let id = CellId(self.next_id);
                    self.next_id = self
                        .next_id
                        .checked_add(1)
                        .ok_or(CoreFault::ResourceExhausted)?;
                    self.realized.insert(coord, id);
                    entered.push((coord, id));
                }
            }
        }

        self.visible_rows = next_rows;
        self.visible_cols = next_cols;
        self.version = self
            .version
            .checked_add(1)
            .ok_or(CoreFault::ResourceExhausted)?;

        Ok(Window2DDelta {
            woke_engine: !entered.is_empty() || !left.is_empty(),
            entered,
            left,
        })
    }
}
