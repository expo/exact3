//! Server-only Exact SDUI authoring SDK: flat JSONL + infix-formula lowering into
//! parserless binary `X3WD` streams, bounded TeX math & diagram lowering, and
//! `FirstParty` `X3RS` `ScreenBuilder` + TypeScript SDK codegen (`LLP 1210.000` D3–D6).
//!
//! Client apps never link this crate (`P9`); they link only `exact-sdui-wire` + `exact-sdui-host`.
#![forbid(unsafe_code)]

pub mod demo;
pub mod diagram;
pub mod expr_parser;
pub mod jsonl;
pub mod math;
pub mod sdk;

pub use diagram::{
    layout_diagram, DiagramEdge, DiagramKind, DiagramLowering, DiagramNode, DiagramSpec,
    DiagramTextLabel, MAX_DIAGRAM_EDGES, MAX_DIAGRAM_NODES,
};
pub use expr_parser::{parse_formula, ParseCtx, ParseError};
pub use jsonl::{JsonlCompiler, StreamFrame};
pub use math::{
    compile_tex_to_wire, lower_math_rules_to_vector, parse_tex_to_math_ast, MAX_TEX_INPUT_BYTES,
};
pub use sdk::{validate_first_party_url, ComponentSignature, EnvelopeManifest, ScreenBuilder};
