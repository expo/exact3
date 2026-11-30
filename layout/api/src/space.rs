use crate::types::*;
use exact_layout_unit::*;
use std::{collections::HashMap, hash::Hash, rc::Rc};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ConstraintSpace {
    pub available: [Available; 2],
    pub fixed: [Option<(LayoutUnit, Definite)>; 2],
    pub percent_basis: [Option<LayoutUnit>; 2],
    pub ignore_own_size: [bool; 2],
    pub ignore_own_bounds: [bool; 2],
    /// Assigned by the job before interning the root layout question.
    pub layout_root: bool,
    pub new_formatting_context: bool,
    pub margin_strut: MarginStrut,
    pub bfc_offset: Option<LayoutPoint>,
    /// The cleared block edge in the shared formatting context.
    pub clearance_floor: Option<LayoutUnit>,
    pub exclusions: Option<ExclusionSpaceId>,
    pub fragmentainer: Option<Fragmentainer>,
    pub incoming_break: Option<BreakTokenId>,
    pub writing: Writing,
    pub env: EnvRevision,
}
impl ConstraintSpace {
    pub fn normalize(&self, deps: &SubtreeDeps) -> Self {
        let mut key = self.clone();
        for axis in 0..2 {
            if deps.percentage[axis] == 0 && deps.calc[axis] == 0 {
                key.percent_basis[axis] = None
            }
        }
        if deps.available_block == 0 {
            key.available[1] = Available::MaxContent
        }
        if key.exclusions.is_none() && key.clearance_floor.is_none() && deps.clearance == 0 {
            key.bfc_offset = None
        }
        key
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExclusionRect {
    pub rect: LayoutRect,
    pub side: crate::style::FloatSide,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ExclusionSpace {
    pub rects: Box<[ExclusionRect]>,
}

pub(crate) struct Interner<T> {
    next: u32,
    by_value: HashMap<Rc<T>, u32>,
    values: HashMap<u32, (Rc<T>, usize)>,
}
impl<T> Default for Interner<T> {
    fn default() -> Self {
        Self {
            next: 0,
            by_value: HashMap::new(),
            values: HashMap::new(),
        }
    }
}
impl<T: Eq + Hash> Interner<T> {
    pub fn intern(&mut self, value: T) -> u32 {
        if let Some(&id) = self.by_value.get(&value) {
            self.retain(id);
            return id;
        }
        let id = self.next;
        self.next = id.checked_add(1).expect("interner exhausted");
        let value = Rc::new(value);
        self.by_value.insert(value.clone(), id);
        self.values.insert(id, (value, 1));
        id
    }
    pub fn shared(&self, id: u32) -> Option<Rc<T>> {
        self.values.get(&id).map(|(value, _)| value.clone())
    }
    pub fn get(&self, id: u32) -> Option<&T> {
        self.values.get(&id).map(|(v, _)| v.as_ref())
    }
    pub fn retain(&mut self, id: u32) {
        self.values.get_mut(&id).expect("unknown interned value").1 += 1
    }
    pub fn release(&mut self, id: u32) -> bool {
        let (_, refs) = self.values.get_mut(&id).expect("unknown interned value");
        *refs -= 1;
        if *refs > 0 {
            return false;
        }
        let (value, _) = self.values.remove(&id).unwrap();
        self.by_value.remove(&value);
        true
    }
}
#[derive(Default)]
pub struct SpaceInterner(Interner<ConstraintSpace>);
impl SpaceInterner {
    pub fn intern(&mut self, value: &ConstraintSpace, deps: &SubtreeDeps) -> SpaceId {
        SpaceId(self.0.intern(value.normalize(deps)))
    }
    pub fn get(&self, id: SpaceId) -> Option<&ConstraintSpace> {
        self.0.get(id.0)
    }
    pub fn retain(&mut self, id: SpaceId) {
        self.0.retain(id.0)
    }
    pub fn release(&mut self, id: SpaceId) -> bool {
        self.0.release(id.0)
    }
}
#[derive(Default)]
pub struct ExclusionSpaceInterner(Interner<ExclusionSpace>);
impl ExclusionSpaceInterner {
    pub fn intern(&mut self, value: ExclusionSpace) -> Option<ExclusionSpaceId> {
        (!value.rects.is_empty()).then(|| ExclusionSpaceId(self.0.intern(value)))
    }
    pub fn get(&self, id: ExclusionSpaceId) -> Option<&ExclusionSpace> {
        self.0.get(id.0)
    }
    pub fn retain(&mut self, id: ExclusionSpaceId) {
        self.0.retain(id.0)
    }
    pub fn release(&mut self, id: ExclusionSpaceId) -> bool {
        self.0.release(id.0)
    }
}
