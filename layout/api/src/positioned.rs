//! Relative offsets (CSS Position 3 §3.3). The resumable positioning step
//! lives with block layout, which holds absolute positioning.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::*;

type U = LayoutUnit;
const Z: U = U::ZERO;

/// CSS Position 3 §3.3 resolves over-constrained insets from the start edge.
/// A percentage on an indefinite axis has no used inset.
pub fn relative_offset(
    inset: [LengthValue; 4],
    basis: [Option<U>; 2],
    writing: Writing,
    calc: &CalcTable,
) -> Result<LayoutPoint, UnitDiagnostic> {
    let [width, height] = if writing.mode == WritingMode::HorizontalTb {
        basis
    } else {
        [basis[1], basis[0]]
    };
    let physical_basis = [height, width, height, width];
    let [top, right, bottom, left] = resolve_lengths(inset, physical_basis, calc)?;
    let reverse = writing.reversed_physical_axes();
    let shift = |reversed, near, far: Option<U>| {
        let far = far.map(|v| Z - v);
        if reversed { far.or(near) } else { near.or(far) }.unwrap_or(Z)
    };
    Ok(LayoutPoint {
        x: shift(reverse[0], left, right),
        y: shift(reverse[1], top, bottom),
    })
}
