//! A child subscribes once, under the exact set of inputs it inherits. Every
//! member of a selected list consumes the change, even if several inputs changed.
use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Subscribers(Vec<(u16, SlotId)>);
impl Subscribers {
    pub(super) fn try_copy(&self) -> Result<Self, CoreFault> {
        let mut heads = Vec::new();
        heads.try_reserve_exact(self.0.len())?;
        heads.extend_from_slice(&self.0);
        Ok(Self(heads))
    }
    fn head(&self, mask: u16) -> Option<SlotId> {
        self.0
            .binary_search_by_key(&mask, |r| r.0)
            .ok()
            .map(|i| self.0[i].1)
    }
    fn set(&mut self, mask: u16, head: Option<SlotId>) -> Result<(), CoreFault> {
        match (self.0.binary_search_by_key(&mask, |r| r.0), head) {
            (Ok(i), Some(id)) => self.0[i].1 = id,
            (Ok(i), None) => {
                self.0.remove(i);
            }
            (Err(i), Some(id)) => {
                self.0.try_reserve(1)?;
                self.0.insert(i, (mask, id));
            }
            (Err(_), None) => {}
        }
        Ok(())
    }
}
impl LayoutSeam {
    pub(super) fn subscribe(
        &mut self,
        id: SlotId,
        old: u16,
        new: u16,
        j: &mut TxnJournal,
    ) -> Result<(), CoreFault> {
        if old == new {
            return Ok(());
        }
        let Some(parent) = self.row(id)?.parent else {
            return Ok(());
        };
        if old != 0 {
            let row = self.row(id)?;
            let (prev, next) = (row.inherit_prev, row.inherit_next);
            if let Some(prev) = prev {
                self.edit(prev, j)?.inherit_next = next;
            } else {
                self.edit(parent, j)?.subscribers.set(old, next)?;
            }
            if let Some(next) = next {
                self.edit(next, j)?.inherit_prev = prev;
            }
        }
        let head = if new == 0 {
            None
        } else {
            let head = self.row(parent)?.subscribers.head(new);
            if let Some(next) = head {
                self.edit(next, j)?.inherit_prev = Some(id);
            }
            self.edit(parent, j)?.subscribers.set(new, Some(id))?;
            head
        };
        let row = self.edit(id, j)?;
        row.inherit_prev = None;
        row.inherit_next = head;
        Ok(())
    }

    pub(super) fn enqueue_readers(
        &self,
        heads: &Subscribers,
        changes: u16,
        todo: &mut Vec<SlotId>,
    ) -> Result<(), CoreFault> {
        if changes == 0 {
            return Ok(());
        }
        for &(mask, head) in &heads.0 {
            if mask & changes == 0 {
                continue;
            }
            let mut child = Some(head);
            while let Some(id) = child {
                todo.try_reserve(1)?;
                todo.push(id);
                child = self.row(id)?.inherit_next;
            }
        }
        Ok(())
    }
}
