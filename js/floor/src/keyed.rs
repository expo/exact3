//! The notes the slow path leaves for the step's reads and stores by a
//! computed key: for a plain record and a key that names its atom, where
//! the key's data slot lies, or which property a store added.
use crate::heap::*;
use crate::value::*;

impl Vm {
    /// Notes, for a plain record and a key that names its atom, the data
    /// slot the key reads: the record's own, or a prototype's within the
    /// walk an instruction's unit covers, that one with the epoch, as a
    /// site's read through a prototype is noted.
    pub unsafe fn note_keyed(&mut self, o: V, k: V, atom: u32) {
        if !(is_kind(o, K_OBJ) && !self.is_proxy(o) && is_str(k) && *ptr(k) as u32 != 0) {
            return;
        }
        let shape = *ptr(o) as u32;
        if let Some((_, attrs, index)) = self.own(o, atom) {
            if attrs & A_ACCESSOR == 0 {
                let code = self.slot_code(ptr(o), index) as u32;
                self.probes[probe(shape, atom | KEYED)] = [shape, atom | KEYED, code, 0];
            }
            return;
        }
        let mut q = self.shapes[shape as usize].proto;
        let mut walked = 1;
        while is_obj(q) && walked < WALK_FREE {
            walked += 1;
            if let Some((slot, attrs, _)) = self.own(q, atom) {
                if attrs & A_ACCESSOR == 0 {
                    let key = shape as u64 | ((atom | KEYED) as u64) << 32;
                    self.far[far(shape, atom | KEYED)] = [key, slot as u64, self.epoch as u64];
                }
                return;
            }
            q = self.shapes[*ptr(q) as u32 as usize].proto;
        }
    }
    /// Before a store by a computed key to a plain record under a key that
    /// names its atom: notes an own writable slot, and answers the record's
    /// header so that a property the store adds can be noted after it.
    pub unsafe fn note_store(&mut self, o: V, k: V, atom: u32) -> Option<u64> {
        if !(is_kind(o, K_OBJ) && !self.is_proxy(o) && is_str(k) && *ptr(k) as u32 != 0) {
            return None;
        }
        let before = *ptr(o);
        if let Some((_, 0, index)) = self.own(o, atom) {
            let shape = before as u32;
            let key = atom | KEYED | STORES;
            let code = self.slot_code(ptr(o), index) as u32;
            self.probes[probe(shape, key)] = [shape, key, code, 0];
        }
        Some(before)
    }
    /// After the store, no collection having run: a property it added in an
    /// inline slot of a plain record is noted with the shape the record
    /// became, the epoch, the slot, and the prototypes the store walked,
    /// each of which the slow path charged.
    pub unsafe fn note_added(&mut self, o: V, atom: u32, before: u64) {
        if (before >> 32) as u16 != K_OBJ as u16 {
            return;
        }
        let (was, now) = (before as u32, *ptr(o) as u32);
        let s = &self.shapes[now as usize];
        let added = now != was && s.parent == was && s.key == atom && s.attrs == 0;
        let code = self.slot_code(ptr(o), self.shapes[was as usize].count);
        if added && code >= 0 {
            let (mut depth, mut q) = (0, self.shapes[was as usize].proto);
            while is_obj(q) {
                depth += 1;
                if self.own(q, atom).is_some() {
                    break;
                }
                q = self.shapes[*ptr(q) as u32 as usize].proto;
            }
            self.adds[far(was, atom)] = [was, atom, now, self.epoch, code as u32, depth];
        }
    }
}
