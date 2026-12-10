//! `position-try-fallbacks` types re-exported from `exact-kernel-style`, plus
//! Taffy style reflection/rotation lowering.

pub use exact_kernel_style::position_try::*;

pub(crate) trait BlockTacticApply {
    fn apply(self, style: &mut crate::taffy::style::Style);
}

impl BlockTacticApply for BlockTactic {
    fn apply(self, style: &mut crate::taffy::style::Style) {
        let sides = self.sides();
        let m = style.margin;
        let margins = [m.top, m.right, m.bottom, m.left];
        [
            style.margin.top,
            style.margin.right,
            style.margin.bottom,
            style.margin.left,
        ] = sides.map(|side| margins[usize::from(side)]);
        if sides[0] % 2 == 1 {
            std::mem::swap(&mut style.size.width, &mut style.size.height);
            std::mem::swap(&mut style.min_size.width, &mut style.min_size.height);
            std::mem::swap(&mut style.max_size.width, &mut style.max_size.height);
        }
    }
}
