//! A product that selects the platform's breaker. Its link map holds none of
//! the engine's line breaking (tests/linked.rs).
mod common;

#[cfg(target_vendor = "apple")]
fn main() {
    common::lay_out(&mut exact_text_coretext::CoreTextTypesetter::default());
}

#[cfg(not(target_vendor = "apple"))]
fn main() {}
