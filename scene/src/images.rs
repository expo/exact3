//! Image-capable tables, selected only by image hosts; the algorithms are shared with core.
extern crate alloc;
#[cfg(not(exact_typography))]
include!(concat!(env!("OUT_DIR"), "/scene-images.rs"));
#[cfg(exact_typography)]
include!(concat!(env!("OUT_DIR"), "/scene-images-typography.rs"));
include!("headers.rs");
scene_headers!(TYPOGRAPHY_C_HEADER, TYPOGRAPHY_SWIFT, "-images-typography");
scene_headers!(C_HEADER, SWIFT, "-images");
pub const ACCESSIBILITY_SWIFT: &str =
    include_str!(concat!(env!("OUT_DIR"), "/SceneAccessibility-images.swift"));
use std::collections::BTreeMap;
#[cfg(feature = "kernel")]
#[path = "access.rs"]
pub mod access;
#[cfg(all(feature = "kernel", any(not(exact_vectors), exact_vector_images)))]
#[path = "image.rs"]
mod image;
#[cfg(feature = "kernel")]
mod native_paint {
    include!(concat!(env!("OUT_DIR"), "/paint-images.rs"));
}
#[cfg(test)]
#[path = "apply_work_tests.rs"]
mod apply_work;
#[cfg(any(not(target_os = "ios"), exact_native))]
mod entry_index;
#[path = "producer.rs"]
mod producer;
#[path = "read.rs"]
mod read;
#[cfg(feature = "kernel")]
#[path = "receipts.rs"]
mod receipts;
#[path = "sides.rs"]
mod sides;
#[path = "snapshot.rs"]
mod snapshot;
#[cfg(feature = "kernel")]
#[path = "walk.rs"]
mod walk;
pub use producer::Producer;
pub use snapshot::Snapshot;
#[cfg(all(feature = "kernel", exact_native))]
pub use walk::{read_dialog_popover, InputFlags};
#[cfg(feature = "kernel")]
pub use walk::{walk, Access, Facts};
#[cfg(feature = "kernel")]
use walk::{walk_into, Sink};
#[cfg(not(feature = "kernel"))]
#[path = "walk_stub.rs"]
pub(crate) mod walk;
#[cfg(not(feature = "kernel"))]
pub use walk::Facts;
#[cfg(not(feature = "kernel"))]
use walk::Sink;
include!(concat!(env!("OUT_DIR"), "/body-images.rs"));
#[cfg(all(feature = "kernel", not(exact_scene_colours)))]
mod paint {
    pub(crate) use super::native_paint::order;
    pub(crate) fn record<S: super::Sink>(
        kernel: &exact_kernel::Kernel,
        node: &exact_kernel::NodeRef<'_>,
        sink: &mut S,
        colour: bool,
    ) -> super::Refusal {
        super::native_paint::record(kernel, node, sink, colour)?;
        #[cfg(any(not(exact_vectors), exact_vector_images))]
        {
            super::image::record(node, sink)
        }
        #[cfg(all(exact_vectors, not(exact_vector_images)))]
        {
            if node.node_type == exact_kernel::NodeType::Image {
                Err("image needs the combined image and vector catalogue; rebuild the app".into())
            } else {
                Ok(())
            }
        }
    }
}

scene_headers!(VECTORS_C_HEADER, VECTORS_SWIFT, "-images-vectors");

scene_headers!(VECTORS_TYPOGRAPHY_C_HEADER, VECTORS_TYPOGRAPHY_SWIFT, "-images-vectors-typography");
scene_headers!(VECTORS_NATIVE_C_HEADER, VECTORS_NATIVE_SWIFT, "-images-vectors-native");

pub const VECTORS_ADMISSION_HEADERS: (&str, &str) = scene_header_pair!("-images-vectors-admission");

#[cfg(feature = "native_headers")]
pub const TIER2_IMAGES_HEADERS: [(&str, &str); 4] = [
    scene_header_pair!("-images-tier2"),
    scene_header_pair!("-images-typography-tier2"),
    scene_header_pair!("-images-native-tier2"),
    scene_header_pair!("-images-admission-tier2"),
];

#[cfg(feature = "native_headers")]
pub const TIER2_VECTORS_HEADERS: [(&str, &str); 4] = [
    scene_header_pair!("-images-vectors-tier2"),
    scene_header_pair!("-images-vectors-typography-tier2"),
    scene_header_pair!("-images-vectors-native-tier2"),
    scene_header_pair!("-images-vectors-admission-tier2"),
];

#[cfg(exact_native)]
#[path = "presented_stack.rs"]
mod presented_stack;
#[cfg(exact_native)]
pub use presented_stack::PresentedStack;

#[cfg(all(feature = "kernel", exact_scene_colours))]
#[path = "role_paint.rs"]
mod paint;

#[cfg(all(feature = "kernel", any(exact_apple_canvas, test)))]
pub mod canvas_colour;

#[cfg(test)]
pub(crate) fn populate_images(sides: &mut Sides, node: u32) {
    let key = u64::from(node);
    sides.images.insert(
        key,
        (ImageSource { node, kind: 0, ..ImageSource::default() }, format!("img-{node}")),
    );
    sides
        .imagery
        .insert(key, (ImageStyle { node, fit: 1, tint: 0, light: 0, dark: 0 }, String::new()));
}

mod record_layout;
#[doc(hidden)]
pub use record_layout::{FieldLayout, RecordLayout};
