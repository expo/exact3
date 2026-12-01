//! Canvas 2D recorder lists drawn by the GPU painter (LLP 1187 D5).
//!
//! A [`Context`] lives as long as one canvas generation. Each callback's
//! lists are translated against it into one `PaintList`; the context's
//! state, saved states, clips, current path and gradients change only when
//! the whole callback is accepted.
#![forbid(unsafe_code)]
pub mod dashes;
mod gradient;
mod image;
mod records;
mod shapes;
mod strokes;
mod translate;

pub use image::{IMAGE_BYTES, Image};
pub use translate::{CanvasError, Context, RECORDING_POINTS};

/// Translate the lists of a canvas generation's first callback, without the
/// dash unit.
pub fn canvas_list(
    lists: &[&[u8]],
    size: [u32; 2],
) -> Result<exact_gpu_painter::PaintList, CanvasError> {
    Context::new(size)?.translate(lists)
}

#[cfg(test)]
mod dash_double;
#[cfg(test)]
#[path = "canvas_tests.rs"]
mod tests;
