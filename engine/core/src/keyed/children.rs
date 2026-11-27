//! Each layout parent owns one mixed child order. A zero-width marker names
//! the end of the repeated site even when it is empty or has a trailing sibling.
use super::*;
impl Collections {
    pub(crate) fn children(&mut self, p: SlotId) -> &mut CountedOrderTree {
        if self.parents.get(p.bits()).is_none() {
            self.parents.put(p.bits(), Default::default())
        }
        self.parents.get_mut(p.bits()).unwrap()
    }
}
impl CoreSession {
    fn stage_children(
        &mut self,
        p: SlotId,
        edits: impl IntoIterator<Item = SpliceEdit>,
    ) -> Result<(), CoreFault> {
        if self.scratch.splices.last().is_none_or(|b| b.parent != p) {
            self.scratch.splices.try_reserve(1)?;
            self.scratch.splices.push(SpliceBatch {
                base: self.scene_base(),
                parent: p,
                edits: Vec::new(),
            });
        }
        let batch = self.scratch.splices.last_mut().unwrap();
        for edit in edits {
            batch.edits.try_reserve(1)?;
            batch.edits.push(edit);
        }
        Ok(())
    }
    pub(crate) fn append_child(&mut self, p: SlotId, id: SlotId) -> Result<(), CoreFault> {
        self.scratch.journal.before_keyed(&self.keyed)?;
        let order = self.keyed.children(p);
        let edit = order.insert_contribution(order.len(), id, vec![id])?;
        self.stage_children(p, edit)
    }
    pub(crate) fn place_child(
        &mut self,
        p: SlotId,
        id: SlotId,
        anchor: SlotId,
        forward: Option<bool>,
    ) -> Result<(), CoreFault> {
        let order = self.keyed.children(p);
        let old = order.rank_logical(id)?;
        let target = order.rank_logical(anchor)?;
        let to = target - u32::from(old < target);
        if old == to {
            return Ok(());
        }
        let before = order
            .select_rendered(order.rank_rendered(anchor)?)
            .ok()
            .map(|v| v.0);
        let (from, dest, width) = order.move_to_post_removal(id, to)?;
        if from == dest {
            return Ok(());
        }
        self.layout
            .place_before(id, p, before, forward, &mut self.scratch.journal)?;
        self.stage_children(
            p,
            [
                SpliceEdit::Require {
                    index: from,
                    handle: id,
                },
                SpliceEdit::Move {
                    index: from,
                    count: width,
                    dest_after_removal: dest,
                },
            ],
        )
    }
    pub(crate) fn detach_order(&mut self, id: SlotId) -> Result<(), CoreFault> {
        let parent = self.layout.output(id).and_then(|r| r.parent);
        if parent.is_none()
            && self.keyed.parents.get(id.bits()).is_none()
            && self.window(id).is_none()
        {
            return Ok(());
        }
        self.scratch.journal.before_keyed(&self.keyed)?;
        self.keyed.windows.remove(id.bits());
        if let Some(p) = parent {
            let order = self.keyed.children(p);
            let (index, remove) = order.remove(id)?;
            self.stage_children(
                p,
                [
                    SpliceEdit::Require { index, handle: id },
                    SpliceEdit::Replace {
                        index,
                        remove,
                        insert: Vec::new(),
                    },
                ],
            )?;
        }
        if let Some(order) = self.keyed.parents.get(id.bits()) {
            let remove = order.rendered_len();
            if remove > 0 {
                self.stage_children(
                    id,
                    [SpliceEdit::Replace {
                        index: 0,
                        remove,
                        insert: Vec::new(),
                    }],
                )?
            }
            self.keyed.parents.remove(id.bits());
            self.keyed.items.remove(id.bits());
        }
        Ok(())
    }
}
