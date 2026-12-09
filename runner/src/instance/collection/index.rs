//! Private collection geometry; no host/layout types or row instances.
//!
//! Integration: construct with a positive normal-row estimate, then `replace_keys`
//! only on membership/order changes. Capture an anchor before mutating heights or
//! keys, restore it afterwards, and query `window` using the actual scrollport.
//! Materialize the returned segments and use `prefix` for the intervening spacers.
//! Keep at most the current anchor: it shares the old key order without copying it.
//!
//! Before content changes or a row is remounted, call `invalidate_row`; before a
//! width/typography change, call `invalidate_all`. Both retain provisional heights.
//! Feedback must carry the token from when the row was laid out, plus the caller's
//! collection identity. Tokens are local to this index; fetching a fresh token when
//! old feedback arrives defeats stale-report detection. An accepted measurement
//! does not itself advance a generation; the caller orders reports within a layout.

#![forbid(unsafe_code)]

include!("../../../../engine/core-plan/src/lists/index/geometry.rs");
mod gaps;

#[cfg(test)]
#[path = "index_tests.rs"]
mod tests;

#[cfg(test)]
include!("../../../tests/txn_refusal/collection_index.rs");
