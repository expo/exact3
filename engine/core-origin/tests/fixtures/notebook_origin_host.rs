//! Notebook over its origin collection through `Collecting::new_selected`, the unstyled sibling the
//! styled host is measured against (`engine/interim/tests/linking/origin_styled.rs`).
include!("notebook_origin_unstyled.rs");

fn main() {
    run(include!("notebook_origin.expr"));
}
