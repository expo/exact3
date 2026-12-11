//! Core Text behind the text boundaries (LLP 1186 §5.4, §5.7): a `Shaper`
//! for the engine's lines and a `Typesetter` for the platform's. Public
//! Core Text and Core Foundation interface only. Nothing here exists on a
//! platform that is not Apple's.
#![cfg(target_vendor = "apple")]
#![deny(unsafe_code)]
#[allow(unsafe_code)]
pub mod ffi;

mod certify;
mod fonts;
mod shaper;
mod typesetter;
pub use fonts::{BundledFaceSpec, Fonts, StackMember};
pub use shaper::CoreTextShaper;
pub use typesetter::CoreTextTypesetter;
