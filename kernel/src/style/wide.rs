//! Re-exported from `exact-style-api` (LLP 1210.000 D1), with kernel-local mark/settle traversal.
pub use exact_style_api::css::wide::*;
pub use marks::{coloured, Colors, Settle};

mod marks;
