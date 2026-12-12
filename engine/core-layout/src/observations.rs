//! Local safe-area lengths settle against the same frames the host receives (LLP 1245.000 S3).
use super::*;
use exact_core::layout_seam::OwnerBlock;

#[derive(Clone, Default)]
pub(super) struct Observations {
    pub(super) owners: BTreeMap<SlotId, OwnerBlock>,
    pub(super) readers: BTreeMap<SlotId, [i32; 5]>,
}

impl CoreLayoutDriver {
    pub(super) fn observe_reader(&mut self, slot: SlotId) {
        let state = self.observations.get_or_insert_with(Default::default);
        if !state.readers.contains_key(&slot) {
            Rc::make_mut(state).readers.insert(slot, [0; 5]);
        }
    }

    pub(super) fn forget_observations(&mut self, slot: SlotId) {
        if let Some(state) = self.observations.as_mut() {
            if state.readers.contains_key(&slot) || state.owners.contains_key(&slot) {
                let state = Rc::make_mut(state);
                state.owners.remove(&slot);
                state.readers.remove(&slot);
            }
        }
    }

    fn depth_at(&self, observations: &Observations, slot: SlotId) -> Option<[i32; 5]> {
        let node = self.nodes.find(&slot_key(slot))?;
        if !node.participates {
            return None;
        }
        let w = i64::from(node.size.width.raw());
        let h = i64::from(node.size.height.raw());
        let depths = |owner: OwnerBlock, x: i64, y: i64| {
            let [top, right, bottom, left] = owner.overlap(x, y, w, h);
            let gap = (i64::from(owner.size.height) - y - h).max(0);
            let keyboard = self
                .env
                .as_ref()
                .map_or(0., |env| (env.keyboard_height - env.keyboard_gap).max(0.));
            let reach = (i64::from((f64::from(keyboard) * 64. + 0.5) as i32) - gap).max(0) as i32;
            [top, right, bottom, left, reach]
        };
        let (mut x, mut y) = (0i64, 0i64);
        let mut id = slot;
        loop {
            let meta = self.nodes.find(&slot_key(id))?;
            if id != slot && matches!(meta.interior.as_deref(), Some(LayoutInterior::Scroll(_))) {
                return Some([0; 5]);
            }
            let offset = self.dom_offset(id);
            x += i64::from(offset.x.raw());
            y += i64::from(offset.y.raw());
            if let Some(owner) = observations.owners.get(&id) {
                return Some(depths(*owner, x, y));
            }
            let Some(parent) = meta.parent else {
                let document = OwnerBlock {
                    size: self.viewport_space,
                    band: self.safe_area,
                    cover: true,
                };
                return Some(depths(document, x, y));
            };
            id = parent;
        }
    }

    pub(super) async fn refresh_observations(
        &mut self,
        slices: &LayoutCheckpoints,
    ) -> Result<bool, CoreFault> {
        let Some(state) = self.observations.as_ref() else {
            return Ok(false);
        };
        let mut changed = Vec::new();
        for (&id, &previous) in &state.readers {
            slices.charge().await;
            if let Some(depth) = self.depth_at(state, id) {
                if previous != depth {
                    changed.push((id, depth));
                }
            }
        }
        let mut dirty = false;
        for (id, depth) in changed {
            let Some(meta) = self.nodes.find(&slot_key(id)) else {
                continue;
            };
            let Some(key) = meta.key else {
                continue;
            };
            let (kind, style) = (meta.kind, meta.style.clone());
            Rc::make_mut(self.observations.as_mut().unwrap())
                .readers
                .insert(id, depth);
            let (_, next) = self.styled_for(id, kind, &style)?;
            if self.job.tree().style(key) != &*next {
                self.job.txn_set_shared_style(key, next);
                dirty = true;
            }
        }
        Ok(dirty)
    }
}
