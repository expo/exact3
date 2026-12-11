//! Operand readers and the framing check that runs before a list is decoded.
use crate::translate::CanvasError;
use exact_canvas::list::{HEADER, Op, Record};

pub(crate) fn malformed(op: Op, reason: &str) -> CanvasError {
    CanvasError::Malformed(format!("{}: {reason}", op.name()))
}

/// Each record's operand count fits the bytes after its header. Checked
/// before the count is multiplied, so no count can wrap a 32-bit `usize`.
pub(crate) fn framed(bytes: &[u8]) -> Result<(), CanvasError> {
    let mut at = HEADER;
    while let Some(head) = bytes.get(at..).and_then(|rest| rest.get(..8)) {
        let n = u32::from_le_bytes(head[4..8].try_into().expect("four bytes"));
        let left = (bytes.len() - at - 8) / 8;
        if usize::try_from(n).map_or(true, |n| n > left) {
            return Err(CanvasError::Malformed(format!(
                "record at byte {at} counts {n} operands; {left} remain"
            )));
        }
        at += 8 + n as usize * 8;
    }
    Ok(())
}

pub(crate) fn choice_at(r: Record<'_>, i: usize, bound: usize) -> Result<usize, CanvasError> {
    let x = r.at(i);
    if x >= 0. && x < bound as f64 && x.fract() == 0. {
        Ok(x as usize)
    } else {
        Err(malformed(r.op, "unknown enum operand"))
    }
}

pub(crate) fn choice(r: Record<'_>, bound: usize) -> Result<usize, CanvasError> {
    choice_at(r, 0, bound)
}

pub(crate) fn f32_at(r: Record<'_>, i: usize) -> Result<f32, CanvasError> {
    finite(r.op, r.at(i))
}

pub(crate) fn finite(op: Op, x: f64) -> Result<f32, CanvasError> {
    let x = x as f32;
    if x.is_finite() {
        Ok(x)
    } else {
        Err(malformed(op, "operand exceeds the painter's finite range"))
    }
}

pub(crate) fn positive(r: Record<'_>) -> Result<f32, CanvasError> {
    let value = f32_at(r, 0)?;
    if value > 0. {
        Ok(value)
    } else {
        Err(malformed(r.op, "expected a positive length"))
    }
}

pub(crate) fn color(r: Record<'_>, start: usize) -> Result<[f32; 4], CanvasError> {
    let [x, y, z, a] = [0, 1, 2, 3].map(|i| r.at(start + i));
    if !(0. ..=1.).contains(&a) || [x, y, z].iter().any(|c| !(0. ..=255.).contains(c)) {
        return Err(malformed(r.op, "colour operands outside their range"));
    }
    Ok([
        (x / 255.) as f32,
        (y / 255.) as f32,
        (z / 255.) as f32,
        a as f32,
    ])
}

pub(crate) fn object_id(r: Record<'_>) -> Result<u32, CanvasError> {
    let id = if r.is_empty() { -1. } else { r.at(0) };
    if id == f64::from(id as u32) {
        Ok(id as u32)
    } else {
        Err(malformed(r.op, "invalid object id"))
    }
}
