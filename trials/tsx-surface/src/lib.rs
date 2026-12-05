//! Bounded-TSX trial authoring frontend for LLP 1210.001 D1.
//!
//! Parses a strictly closed, statically analyzable TSX-like syntax directly into
//! `contract_syntax::File` and compiles through Exact's real `contract_types`,
//! `contract_analyze` (including `analyze-read-after-assign` Q9 parity), and
//! `contract_lower` passes into `1210.002` Phase 1's shared `exact_plan::Plan` IR.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod compile;
pub mod error;
pub mod lexer;
pub mod parser;

pub use compile::{
    canonical_plan_bytes, compile_tsx, compile_tsx_with_meta, compile_tsx_with_sites, parse_tsx,
    CompiledTsx, ParsedTsx, RouteMeta, RoutePresentation,
};
pub use error::{CompileError, TsxError};
