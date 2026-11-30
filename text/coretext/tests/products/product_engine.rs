//! A product that selects the engine as the breaker: over Core Text's shaper
//! on an Apple platform, where its link map holds none of the typesetter
//! adapter, and over a shaper of its own elsewhere, where its link map holds
//! nothing of this package (tests/linked.rs).
mod common;

#[cfg(target_vendor = "apple")]
fn main() {
    let shaper = exact_text_coretext::CoreTextShaper::default();
    common::lay_out(&mut exact_text_typeset::EngineTypesetter::new(shaper));
}

#[cfg(not(target_vendor = "apple"))]
fn main() {
    let shaper = exact_layout::DeterministicShaper::default();
    common::lay_out(&mut exact_text_typeset::EngineTypesetter::new(shaper));
}
