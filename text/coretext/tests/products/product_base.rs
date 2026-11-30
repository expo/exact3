//! A product with the same paragraph and no breaker: the bytes the other
//! products are measured from (tests/linked.rs).
mod common;

fn main() {
    println!(
        "{} bytes of text",
        common::TEXT.len() + common::settings().tab_size as usize
    );
}
