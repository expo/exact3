//! Explicit chunk-context interface, sibling closure hoisting threshold,
//! per-chunk body-span ratchet, and cross-browser strict CSP builder (LLP 1191 D1.3, D2.3).
//!
//! A split route template and the continuation are ES modules whose default export is a
//! closed function of one context argument, loaded by `import()` with integrity from the
//! document's import map or the shared URL module's template manifest.
#[path = "chunk_closure.rs"]
mod closure;
#[path = "chunk_policy.rs"]
mod policy;
#[cfg(test)]
#[path = "chunk_api_tests.rs"]
mod tests;

pub use closure::{close_templates, missing_session_helpers, session_names};
pub use policy::{
    build_document_csp, build_document_csp_v2, build_document_csp_with_connect, digest,
    inline_digest, ChunkCapabilities, CspError, DocumentCspPolicy,
};
pub(crate) use policy::{policies, ImportMap};

/// The one context argument of a closed chunk.
pub const CONTEXT: &str = "$c";

/// Raw emitted UTF-8 JS byte threshold above which route arms, `for` bodies,
/// and component mount factories must emit as sibling top-level functions.
pub const HOIST_THRESHOLD_BYTES: usize = 4_096;

/// Maximum ratio of `sum(nested_function_body_spans) / chunk_utf8_bytes`
/// expressed in integer hundredths (`225 / 100 = 2.25`).
pub const MAX_BODY_SPAN_RATIO_PERCENT: usize = 225;

/// Small literal specialization ceiling per deduplicated `(component_id, prop_tuple)`.
pub const MAX_SPECIALIZED_BODY_BYTES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FunctionSpan {
    pub nested: bool,
    pub bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkRatchetError {
    UnHoistedNestedClosure {
        bytes: usize,
        limit: usize,
    },
    BodySpanRatioExceeded {
        nested_bytes: usize,
        chunk_bytes: usize,
        limit_percent: usize,
    },
}

/// Checks both structural hoisting invariants on an emitted JS chunk using
/// exact integer arithmetic:
/// 1. Zero nested closures >= 4,096 raw UTF-8 JS bytes.
/// 2. `sum(nested_body_spans) * 100 <= chunk_utf8_bytes * 225`.
pub fn check_chunk_ratchets(
    chunk_utf8_bytes: usize,
    spans: &[FunctionSpan],
) -> Result<usize, ChunkRatchetError> {
    let mut nested_total = 0u128;
    for span in spans {
        if span.nested {
            if span.bytes >= HOIST_THRESHOLD_BYTES {
                return Err(ChunkRatchetError::UnHoistedNestedClosure {
                    bytes: span.bytes,
                    limit: HOIST_THRESHOLD_BYTES,
                });
            }
            nested_total = nested_total.checked_add(span.bytes as u128).ok_or(
                ChunkRatchetError::BodySpanRatioExceeded {
                    nested_bytes: usize::MAX,
                    chunk_bytes: chunk_utf8_bytes,
                    limit_percent: MAX_BODY_SPAN_RATIO_PERCENT,
                },
            )?;
        }
    }
    let denom = (chunk_utf8_bytes.max(1)) as u128;
    let lhs = nested_total.checked_mul(100);
    let rhs = denom.checked_mul(MAX_BODY_SPAN_RATIO_PERCENT as u128);
    let (Some(lhs), Some(rhs)) = (lhs, rhs) else {
        return Err(ChunkRatchetError::BodySpanRatioExceeded {
            nested_bytes: usize::try_from(nested_total).unwrap_or(usize::MAX),
            chunk_bytes: chunk_utf8_bytes,
            limit_percent: MAX_BODY_SPAN_RATIO_PERCENT,
        });
    };
    if lhs > rhs {
        return Err(ChunkRatchetError::BodySpanRatioExceeded {
            nested_bytes: usize::try_from(nested_total).unwrap_or(usize::MAX),
            chunk_bytes: chunk_utf8_bytes,
            limit_percent: MAX_BODY_SPAN_RATIO_PERCENT,
        });
    }
    Ok(usize::try_from(lhs / denom).unwrap_or(usize::MAX))
}
