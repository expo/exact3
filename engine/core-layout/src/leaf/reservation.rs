use super::*;

impl crate::CoreLayoutDriver {
    pub(crate) fn clear_reservation(&mut self, id: SlotId) {
        if self.reservations.contains_key(&id) {
            if self.txn_active && self.reservations_before.is_none() {
                self.reservations_before = Some(self.reservations.clone());
            }
            self.reservations.remove(&id);
        }
    }

    pub(crate) fn set_leaf_reservation(
        &mut self,
        id: SlotId,
        reservation: Option<&str>,
    ) -> Result<(), CoreFault> {
        let Some(meta) = self.nodes.find(&crate::slot_key(id)) else {
            return Ok(());
        };
        let kind = meta.kind;
        let popup = cfg!(exact_select_control) && kind == LayoutKind::Select;
        let editor = matches!(kind, LayoutKind::TextArea | LayoutKind::Field)
            && meta.style.content_sized_field();
        if !popup && !editor && !matches!(kind, LayoutKind::Text | LayoutKind::AbsentText) {
            return Ok(());
        }
        if self.reservations.get(&id).map(|s| s.as_ref()) == reservation {
            return Ok(());
        }
        let key = meta.leaf_key()?;
        if self.txn_active && self.reservations_before.is_none() {
            self.reservations_before = Some(self.reservations.clone());
        }
        match reservation {
            Some(text) => {
                self.reservations.insert(id, Rc::from(text));
            }
            None => {
                self.reservations.remove(&id);
            }
        }
        if popup || (cfg!(exact_select_control) && meta.is_caption) {
            self.mark_button_dirty(id);
        } else if let Some(key) = key {
            if !self.is_tier2_text(kind, &meta.style) {
                self.refresh_leaf(id, key);
            }
        }
        Ok(())
    }
}
