//! The scene: one retained description of what is shown, published as typed revisions
//! (LLP 1172.023.000). The table owns the records and their readers.
#![forbid(unsafe_code)]
use std::collections::BTreeMap;

#[cfg(all(not(exact_typography), not(exact_canvas_images)))]
include!(concat!(env!("OUT_DIR"), "/scene.rs"));
#[cfg(all(exact_typography, not(exact_canvas_images)))]
include!(concat!(env!("OUT_DIR"), "/scene-typography.rs"));
include!("headers.rs");
scene_headers!(TYPOGRAPHY_C_HEADER, TYPOGRAPHY_SWIFT, "-typography");
scene_headers!(C_HEADER, SWIFT, "");
/// The UIKit presentation of the accessibility roles and states, compiled into an app that
/// uses one.
pub const ACCESSIBILITY_SWIFT: &str =
    include_str!(concat!(env!("OUT_DIR"), "/SceneAccessibility.swift"));
pub mod access;
mod canonical;
pub use canonical::CanonicalProducer;
#[cfg(test)]
#[path = "apply_work_tests.rs"]
mod apply_work;
pub mod dom;
#[cfg(any(not(target_os = "ios"), exact_native))]
mod entry_index;
#[cfg(all(not(exact_scene_colours), not(exact_canvas_images)))]
mod paint;
mod producer;
mod read;
mod receipts;
mod sides;
mod snapshot;
pub mod text;
mod walk;
pub use dom::DialogAction;
pub use exact_scene_schema::*;
pub use producer::Producer;
pub use snapshot::Snapshot;
#[cfg(debug_assertions)]
#[doc(hidden)]
pub use walk::InputSeed;
#[cfg(exact_native)]
pub use walk::{read_dialog_popover, DialogPopoverReader, InputFlags};
pub use walk::{walk, Access, Facts};
use walk::{walk_into, Sink};

include!("revision.rs");

#[cfg(test)]
mod test_dom;
#[cfg(test)]
mod tests;

#[cfg(all(test, exact_canvas_images))]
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

#[cfg(all(test, not(exact_canvas_images)))]
pub(crate) fn populate_images(_sides: &mut Sides, _node: u32) {}

#[cfg(any(exact_native, feature = "native_headers"))]
scene_headers!(NATIVE_C_HEADER, NATIVE_SWIFT, "-native");
#[cfg(any(exact_native, feature = "native_headers"))]
scene_headers!(NATIVE_IMAGES_C_HEADER, NATIVE_IMAGES_SWIFT, "-images-native");

#[cfg(feature = "native_headers")]
pub const ADMISSION_HEADERS: [(&str, &str); 2] =
    [scene_header_pair!("-admission"), scene_header_pair!("-images-admission")];

#[cfg(exact_native)]
mod presented_stack;
#[cfg(exact_native)]
pub use presented_stack::PresentedStack;

#[cfg(all(exact_scene_colours, not(exact_canvas_images)))]
#[path = "paint.rs"]
mod native_paint;
#[cfg(exact_scene_colours)]
#[path = "role_paint.rs"]
mod paint;

#[cfg(exact_canvas_images)]
include!(concat!(env!("OUT_DIR"), "/scene-images-typography.rs"));
#[cfg(exact_canvas_images)]
mod image;
#[cfg(exact_canvas_images)]
mod native_paint {
    include!(concat!(env!("OUT_DIR"), "/paint-images.rs"));
}
#[cfg(all(exact_canvas_images, not(exact_scene_colours)))]
mod paint {
    pub(crate) use super::native_paint::order;
    pub(crate) fn record<S: crate::walk::Sink>(
        dom: &dyn crate::dom::SceneDom,
        node: &crate::dom::SceneNode<'_>,
        sink: &mut S,
        colour: bool,
    ) -> crate::Refusal {
        super::native_paint::record(dom, node, sink, colour)?;
        super::image::record(node, sink)
    }
}

#[cfg(any(exact_apple_canvas, test))]
pub mod canvas_colour;

mod live_input;
#[doc(hidden)]
pub use live_input::{live_guard_target, navigation_coverage};
pub use live_input::{live_target, AdmissionCheck, InputBindings, LiveCoverage, LiveInput};
