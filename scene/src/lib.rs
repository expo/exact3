//! The scene: one retained description of what is shown, published as typed revisions
//! (LLP 1172.023.000). The table owns the records and their readers.
#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]
extern crate alloc;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
pub(crate) mod no_std_prelude {
    pub use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}
use alloc::collections::BTreeMap;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use no_std_prelude::*;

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
#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
pub mod access;
#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
mod canonical;
#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
pub use canonical::CanonicalProducer;
#[cfg(test)]
#[path = "apply_work_tests.rs"]
mod apply_work;
#[cfg(all(not(exact_core_no_std), any(not(target_os = "ios"), exact_native)))]
mod entry_index;
#[cfg(all(
    feature = "kernel",
    not(exact_core_no_std),
    not(exact_scene_colours),
    not(exact_canvas_images)
))]
mod paint;
mod producer;
mod read;
#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
mod receipts;
pub mod reorder_payload;
pub use reorder_payload::{
    parse_reorder_drop_payload, ReorderDropPayload, REORDER_DROP_MAX_PAYLOAD_BYTES,
};
mod sides;
mod snapshot;
pub mod text;
#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
mod walk;
pub use exact_schema::DialogAction;
pub use producer::Producer;
pub use snapshot::Snapshot;
#[cfg(all(feature = "kernel", not(exact_core_no_std), debug_assertions))]
#[doc(hidden)]
pub use walk::InputSeed;
#[cfg(all(feature = "kernel", not(exact_core_no_std), exact_native))]
pub use walk::{read_dialog_popover, InputFlags};
#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
pub use walk::{walk, Access, Facts};
#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
use walk::{walk_into, Sink};

#[cfg(any(exact_core_no_std, not(feature = "kernel")))]
pub(crate) mod walk {
    use crate::*;

    #[derive(Default)]
    pub struct Facts<'a> {
        pub(crate) work: Option<&'a core::cell::Cell<[usize; 3]>>,
    }

    impl Facts<'_> {
        pub(crate) fn count_input(&self) {
            if let Some(work) = self.work {
                let mut counts = work.get();
                counts[2] += 1;
                work.set(counts);
            }
        }
    }

    pub(crate) trait Sink {
        #[allow(dead_code)]
        const TABLES: u64;
        fn roots(&mut self, roots: Vec<u32>) -> Refusal;
        fn item(&mut self, item: Item) -> Refusal;
        fn row<R: Side>(&mut self, row: R, text: String) -> Refusal;
    }
}
#[cfg(any(exact_core_no_std, not(feature = "kernel")))]
pub use walk::Facts;
#[cfg(any(exact_core_no_std, not(feature = "kernel")))]
use walk::Sink;

include!("revision.rs");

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

#[cfg(feature = "native_headers")]
pub const TIER2_HEADERS: [(&str, &str); 4] = [
    scene_header_pair!("-tier2"),
    scene_header_pair!("-typography-tier2"),
    scene_header_pair!("-native-tier2"),
    scene_header_pair!("-admission-tier2"),
];

#[cfg(exact_native)]
mod presented_stack;
#[cfg(exact_native)]
pub use presented_stack::PresentedStack;

#[cfg(all(
    feature = "kernel",
    not(exact_core_no_std),
    exact_scene_colours,
    not(exact_canvas_images)
))]
#[path = "paint.rs"]
mod native_paint;
#[cfg(all(feature = "kernel", not(exact_core_no_std), exact_scene_colours))]
#[path = "role_paint.rs"]
mod paint;

#[cfg(all(exact_canvas_images, not(exact_typography)))]
compile_error!("exact_canvas_images requires exact_typography");
#[cfg(all(exact_canvas_images, exact_typography))]
include!(concat!(env!("OUT_DIR"), "/scene-images-typography.rs"));
#[cfg(all(feature = "kernel", not(exact_core_no_std), exact_canvas_images))]
mod image;
#[cfg(all(feature = "kernel", not(exact_core_no_std), exact_canvas_images))]
mod native_paint {
    include!(concat!(env!("OUT_DIR"), "/paint-images.rs"));
}
#[cfg(all(
    feature = "kernel",
    not(exact_core_no_std),
    exact_canvas_images,
    not(exact_scene_colours)
))]
mod paint {
    pub(crate) use super::native_paint::order;
    pub(crate) fn record<S: crate::walk::Sink>(
        kernel: &exact_kernel::Kernel,
        node: &exact_kernel::NodeRef<'_>,
        sink: &mut S,
        colour: bool,
    ) -> crate::Refusal {
        super::native_paint::record(kernel, node, sink, colour)?;
        super::image::record(node, sink)
    }
}

#[cfg(all(feature = "kernel", not(exact_core_no_std), any(exact_apple_canvas, test)))]
pub mod canvas_colour;

#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
mod live_input;
#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
#[doc(hidden)]
pub use live_input::{live_guard_target, navigation_coverage};
#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
pub use live_input::{live_target, AdmissionCheck, InputBindings, LiveCoverage, LiveInput};

mod record_layout;
#[doc(hidden)]
pub use record_layout::{FieldLayout, RecordLayout};

#[cfg(target_os = "android")]
include!(concat!(env!("OUT_DIR"), "/scene-android.rs"));
