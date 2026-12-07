use super::*;
use alloc::{boxed::Box, collections::BTreeSet, vec::Vec};

/// A session's complete safe-area sample, and the boxes that read each physical edge
/// behind the link [`enable`] makes. A session whose plan reads no inset holds neither:
/// its seam and journal reach the reader sets only through this table of functions, so a
/// product that never enables the sample links none of them.
pub(super) struct Insets {
    pub values: [i32; 4],
    readers: Box<dyn Readers>,
}

/// The boxes subscribed to each physical edge. Only visible readers subscribe; a box
/// resolves the retained sample when shown.
trait Readers {
    /// Subscribe a box to the edges its new style reads and unsubscribe it from those it
    /// no longer reads, entered in the turn's journal first.
    fn mark(
        &mut self,
        id: SlotId,
        before: Option<&ComputedStyle>,
        after: Option<&ComputedStyle>,
        j: &mut TxnJournal,
    ) -> Result<(), CoreFault>;
    /// Move a box's subscriptions from the edges in `before` to those in `after`: a
    /// mark, or the undo of one.
    fn restore(&mut self, id: SlotId, before: u8, after: u8);
    /// The boxes that read any edge in `edges`, each once, in slot order.
    fn reading(&self, edges: u8) -> Result<Vec<SlotId>, CoreFault>;
}

#[derive(Default)]
struct Subscribed([BTreeSet<SlotId>; 4]);

impl Readers for Subscribed {
    fn mark(
        &mut self,
        id: SlotId,
        before: Option<&ComputedStyle>,
        after: Option<&ComputedStyle>,
        j: &mut TxnJournal,
    ) -> Result<(), CoreFault> {
        let before = before.map_or(0, ComputedStyle::inset_readers);
        let after = after.map_or(0, ComputedStyle::inset_readers);
        if before != after {
            j.before_inset_reader(id, after, before)?;
            self.restore(id, before, after);
        }
        Ok(())
    }

    fn restore(&mut self, id: SlotId, before: u8, after: u8) {
        for (edge, readers) in self.0.iter_mut().enumerate() {
            let bit = 1 << edge;
            match (before & bit != 0, after & bit != 0) {
                (false, true) => {
                    readers.insert(id);
                }
                (true, false) => {
                    readers.remove(&id);
                }
                _ => {}
            }
        }
    }

    fn reading(&self, edges: u8) -> Result<Vec<SlotId>, CoreFault> {
        let mut readers = BTreeSet::new();
        for (edge, held) in self.0.iter().enumerate() {
            if edges & (1 << edge) != 0 {
                readers.extend(held.iter().copied());
            }
        }
        let mut out = Vec::new();
        out.try_reserve(readers.len())?;
        out.extend(readers);
        Ok(out)
    }
}

impl Insets {
    /// The box's subscriptions for its style before and after a change, through the link.
    pub(super) fn mark(
        &mut self,
        id: SlotId,
        before: Option<&ComputedStyle>,
        after: Option<&ComputedStyle>,
        j: &mut TxnJournal,
    ) -> Result<(), CoreFault> {
        self.readers.mark(id, before, after, j)
    }
}

impl LayoutSeam {
    pub(super) fn set_insets(
        &mut self,
        values: [i32; 4],
        j: &mut TxnJournal,
        driver: &mut Option<Box<dyn LayoutDriver>>,
    ) -> Result<(), CoreFault> {
        let held = self.insets.as_deref_mut().ok_or(CoreFault::InvalidPlan)?;
        if values == held.values {
            return Ok(());
        }
        let changed = (0..4)
            .filter(|&edge| values[edge] != held.values[edge])
            .fold(0, |edges, edge| edges | 1 << edge);
        let readers = held.readers.reading(changed)?;
        j.before_insets(held.values)?;
        held.values = values;
        if let Some(driver) = driver.as_deref_mut() {
            driver.set_insets(values)?;
        }
        for id in readers {
            self.restyle(id, j, driver)?;
        }
        Ok(())
    }

    pub(crate) fn restore_insets(&mut self, values: [i32; 4]) {
        self.insets.as_mut().expect("linked safe-area state").values = values;
    }

    pub(crate) fn restore_inset_reader(&mut self, id: SlotId, before: u8, after: u8) {
        self.insets
            .as_mut()
            .expect("linked safe-area state")
            .readers
            .restore(id, before, after);
    }
}

pub fn enable(session: &mut crate::CoreSession, values: [i32; 4]) {
    session.layout.insets = Some(Box::new(Insets {
        values,
        readers: Box::new(Subscribed::default()),
    }));
    if let Some(driver) = session.layout_links.driver.as_deref_mut() {
        let _ = driver.set_insets(values);
    }
}

impl crate::Turn<'_> {
    pub fn set_safe_area(&mut self, values: [i32; 4]) -> Result<(), CoreFault> {
        self.stage(|s| {
            s.layout
                .set_insets(values, &mut s.scratch.journal, &mut s.layout_links.driver)
        })
    }
}
