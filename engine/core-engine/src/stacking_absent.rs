//! A product without the standard library links no stacking rules: `Sites::new` refuses
//! one whose selection asks for paint order, so nothing here is reached.
use exact_core::scene_delta::TextNode;
use exact_core_plan::{paint::Reader, Site};
use exact_scene::Tables;

pub(super) fn can_change(_: &exact_plan::Plan, _: Site) -> bool {
    false
}

#[derive(Default)]
pub(super) struct Stacking;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Inputs;

impl Inputs {
    pub fn has_effect(self) -> bool {
        false
    }

    pub fn read(_: &Reader<'_>, _: &TextNode, _: Site, _: bool) -> Self {
        Self
    }
}

impl Stacking {
    pub fn visit(&mut self, _: u32, _: Inputs) {}

    pub fn publish(self, _: &mut Tables, _: &Reader<'_>) {}
}

pub(super) type Written = ();

#[derive(Clone, PartialEq)]
pub(super) struct Retained;

impl Retained {
    pub fn new(_: &Written) -> Self {
        Self
    }

    pub fn insert(&mut self, _: exact_core::SlotId, _: Inputs) {}

    pub fn remove(&mut self, _: &exact_core::SlotId) {}

    pub fn get(&self, _: &exact_core::SlotId) -> Option<&Inputs> {
        None
    }

    pub fn is_empty(&self) -> bool {
        true
    }
}
