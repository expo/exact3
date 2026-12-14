//! CSS linear gradient geometry shared by style resolution and compiled paint.

/// The line through the centre whose perpendiculars touch the extreme corners.
/// A corner direction carries two signs. Its normal passes through the other
/// two corners, so the direction scales with the opposite box dimensions.
pub fn line([w, h]: [f32; 2], [x, y]: [f32; 2], corner: bool) -> [(f32, f32); 2] {
    let (cx, cy) = (w / 2., h / 2.);
    let (dx, dy) = if corner {
        let norm = w * w + h * h;
        let scale = if norm == 0. { 0. } else { w * h / norm };
        (x * h * scale, y * w * scale)
    } else {
        let half = (w * x.abs() + h * y.abs()) / 2.;
        (x * half, y * half)
    };
    [(cx - dx, cy - dy), (cx + dx, cy + dy)]
}
