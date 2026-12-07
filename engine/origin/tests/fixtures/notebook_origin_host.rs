//! Notebook over its origin collection with the typed registry and an unstyled measurer,
//! the sibling measured with the styled host (`engine/interim/tests/linking/origin_styled.rs`).
include!("notebook_origin_unstyled.rs");

fn main() {
    run(include!("notebook_origin.expr"));
}
