//! Image-capable tables, selected only by image hosts; the algorithms are shared with core.
#[cfg(not(exact_typography))]
include!(concat!(env!("OUT_DIR"), "/scene-images.rs"));
#[cfg(exact_typography)]
include!(concat!(env!("OUT_DIR"), "/scene-images-typography.rs"));
include!("headers.rs");
scene_headers!(TYPOGRAPHY_C_HEADER, TYPOGRAPHY_SWIFT, "-images-typography");
scene_headers!(C_HEADER, SWIFT, "-images");
pub const ACCESSIBILITY_SWIFT: &str =
    include_str!(concat!(env!("OUT_DIR"), "/SceneAccessibility-images.swift"));
pub use exact_scene::{dom, text};
use std::collections::BTreeMap;
#[path = "access.rs"]
pub mod access;
#[cfg(any(not(exact_vectors), exact_vector_images))]
#[path = "image.rs"]
mod image;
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
#[path = "receipts.rs"]
mod receipts;
#[path = "sides.rs"]
mod sides;
#[path = "snapshot.rs"]
mod snapshot;
#[path = "walk.rs"]
mod walk;
pub use producer::Producer;
pub use snapshot::Snapshot;
#[cfg(exact_native)]
pub use walk::{read_dialog_popover, DialogPopoverReader, InputFlags};
pub use walk::{walk, Access, Facts};
use walk::{walk_into, Sink};
include!(concat!(env!("OUT_DIR"), "/body-images.rs"));
#[cfg(not(exact_scene_colours))]
mod paint {
    pub(crate) use super::native_paint::order;
    pub(crate) fn record<S: super::Sink>(
        dom: &dyn crate::dom::SceneDom,
        node: &crate::dom::SceneNode<'_>,
        sink: &mut S,
        colour: bool,
    ) -> super::Refusal {
        super::native_paint::record(dom, node, sink, colour)?;
        #[cfg(any(not(exact_vectors), exact_vector_images))]
        {
            super::image::record(node, sink)
        }
        #[cfg(all(exact_vectors, not(exact_vector_images)))]
        {
            if node.node_type == exact_scene_schema::NodeType::Image {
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

#[cfg(exact_native)]
#[path = "presented_stack.rs"]
mod presented_stack;
#[cfg(exact_native)]
pub use presented_stack::PresentedStack;

#[cfg(exact_scene_colours)]
#[path = "role_paint.rs"]
mod paint;

#[cfg(any(exact_apple_canvas, test))]
pub mod canvas_colour;

#[cfg(test)]
mod test_dom {
    pub(crate) use exact_engine_api::host_seams::web_runtime::WebDom as TestDom;
}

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
