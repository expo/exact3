//! Bounded layout candidates for independent scene readers. Expiry requires a fresh walk.
use super::*;

#[derive(Debug, Default)]
pub(super) struct Publication {
    serial: u64,
    pub(super) commit_floor: u64,
    layouts: VecDeque<(u64, Vec<NodeKey>)>,
}
impl Publication {
    pub(super) fn record(&mut self, receipt: &LayoutReceipt) {
        if receipt.updated.is_empty() && receipt.changed.is_empty() {
            return;
        }
        self.serial += 1;
        if self.layouts.len() == RECEIPT_RING {
            self.layouts.pop_front();
        }
        let mut keys = receipt.updated.clone();
        keys.extend(&receipt.changed);
        self.layouts.push_back((self.serial, keys));
    }
}
#[inline(never)]
fn visit_button_edits(
    arena: &crate::arena::NodeArena,
    receipts: &VecDeque<RetainedReceipt>,
    epoch: u64,
    visit: &mut dyn FnMut(u32) -> bool,
) -> bool {
    for r in receipts.iter().rev() {
        if r.epoch() <= epoch {
            break;
        }
        for key in r.receipt().touched {
            if let Some(slot) = arena.resolve(key) {
                if visit(slot) {
                    return true;
                }
            }
        }
    }
    false
}

impl Kernel {
    #[inline(never)]
    pub(super) fn queue_button_edits(&mut self) {
        let tree = engine(&mut self.layout);
        let Some(epoch) = tree.replace_button_epoch(self.epoch) else {
            return;
        };
        if epoch == self.epoch {
            return;
        }
        // Stale receipts can no longer prove which retained faces held.
        if epoch < self.publication.commit_floor {
            tree.invalidate_button_inputs();
            return;
        }
        visit_button_edits(&self.arena, &self.receipts, epoch, &mut |slot| {
            tree.observe_button_edit(&self.arena, slot);
            false
        });
    }

    /// Whether ordinary layout has unsettled inputs. This is conservative across roots
    /// and host blocks; paint-only exports do not dirty the layout projection.
    pub fn needs_layout(&self, root: ViewId, offer: Offer) -> Result<bool, KernelError> {
        let slot = self.layout_root_slot(root, offer)?;
        let Some(tree) = self.layout.as_deref().and_then(LayoutMirror::tree_ref) else {
            return Ok(true);
        };
        let Some(node) = self.arena.taffy(slot) else {
            return Ok(true);
        };
        Ok(!self.arena.layout_dirty.is_empty()
            || tree.button_measure_changed(node, &self.arena, self.measurer.as_ref())
            || self.button_edits_pending(tree)
            || self.block_layout_pending(tree)
            || self.symbols_pending()
            || tree.has_presented_height()
            || tree.last_offer(node) != Some(offer)
            || tree.is_dirty(node)
            || self.arena.env().with_viewport(offer) != *self.arena.env())
    }
    fn button_edits_pending(&self, tree: &LayoutTree) -> bool {
        let Some(epoch) = tree.button_epoch() else {
            return false;
        };
        epoch < self.publication.commit_floor
            || visit_button_edits(&self.arena, &self.receipts, epoch, &mut |slot| {
                tree.button_reads_edit(&self.arena, slot)
            })
    }

    fn block_layout_pending(&self, tree: &LayoutTree) -> bool {
        let arena = &self.arena;
        arena.blocks.roots().any(|slot| {
            (arena.blocks.implied(slot).is_some() && !arena.top_layer_slots.contains(slot))
                || arena.taffy(slot).is_some_and(|node| tree.is_dirty(node))
        }) || arena.top_layer_slots.iter().any(|slot| {
            !arena.blocks.holds(slot)
                && !arena.is_root(slot)
                && !arena.in_paragraph(slot)
                && arena.cover(slot) != Some(HostCover::Whole)
        })
    }
    /// Last retained layout publication. Unchanged layout passes do not advance it.
    pub fn publication_serial(&self) -> u64 {
        self.publication.serial
    }

    /// Attach producer-renewed keys (LLP 1078) to the retained receipt at `epoch`.
    pub fn record_renewed(&mut self, epoch: u64, renewed: &[NodeKey]) {
        if renewed.is_empty() {
            return;
        }
        if let Some(last) = self.receipts.iter_mut().rev().find(|r| r.epoch() == epoch) {
            last.set_renewed(renewed);
        }
    }

    /// Commit receipts newer than `epoch`, without decoding older receipts. `None`
    /// means coverage expired; rebuild from the settled kernel before advancing a reader.
    pub fn receipts_since(&self, epoch: u64) -> Option<impl Iterator<Item = CommitReceipt> + '_> {
        if epoch > self.epoch
            || epoch < self.publication.commit_floor
            || (epoch < self.epoch && self.receipts.is_empty())
        {
            return None;
        }
        Some(
            self.receipts
                .iter()
                .filter(move |r| r.epoch() > epoch)
                .map(RetainedReceipt::receipt),
        )
    }

    /// Layout candidates since a reader's serial. Several passes and roots accumulate;
    /// the keys remain generation checked. `None` requires a fresh walk.
    pub fn layouts_since(&self, serial: u64) -> Option<impl Iterator<Item = NodeKey> + '_> {
        if serial > self.publication.serial
            || self
                .publication
                .layouts
                .front()
                .is_some_and(|r| r.0 > serial + 1)
        {
            return None;
        }
        Some(
            self.publication
                .layouts
                .iter()
                .filter(move |r| r.0 > serial)
                .flat_map(|r| r.1.iter().copied()),
        )
    }
}
