//! A selected list is shared by all mounts of the declaring node. The host
//! borrows the ordered layers from the choice selected by the committed row.
use super::PaintInputs;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowColour {
    Fixed(u32),
    Pair([u32; 2]),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShadowLayer {
    /// Binary32 points, in x, y, blur, spread order.
    pub geometry: [u32; 4],
    pub colour: ShadowColour,
    pub inset: bool,
}
#[derive(Clone, Debug)]
pub struct ShadowList {
    layers: Box<[ShadowLayer]>,
    pub(super) read: for<'a> fn(&'a ShadowList, &mut PaintInputs<'a>),
}
impl PartialEq for ShadowList {
    fn eq(&self, other: &Self) -> bool {
        self.layers == other.layers
    }
}
impl Eq for ShadowList {}
impl ShadowList {
    pub fn new(layers: Box<[ShadowLayer]>) -> Self {
        Self {
            layers,
            read: shadow_layers,
        }
    }
    pub fn layers(&self) -> &[ShadowLayer] {
        &self.layers
    }
}
fn shadow_layers<'a>(list: &'a ShadowList, out: &mut PaintInputs<'a>) {
    out.shadows = &list.layers;
}
