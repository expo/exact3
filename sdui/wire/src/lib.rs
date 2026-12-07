//! Disjoint `X3RS` (`FirstParty`) and `X3WD` (`Sandboxed`) reactive-document wire codec,
//! standalone `SubArenaId`-owned `WidgetCellGraph`, and explicit shared numeric formatting table
//! (`LLP 1210.000` D1, D2, D3, S2).
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod cells;
pub mod codec;
pub mod format;
pub mod math_layout;

pub use cells::{
    AssignOp, BinaryOp, CalcDef, CellDef, FormulaExpr, InterpPart, MathFn, ScalarKind, ScalarValue,
    SeriesDef, SeriesPoint, StaticTable, UnaryOp, WidgetCellGraph, MAX_ASSIGNMENTS_PER_EVENT,
    MAX_CALCS, MAX_CELLS, MAX_COUNT_NODES, MAX_EVAL_OPS_PER_TURN, MAX_EXPR_DEPTH, MAX_INTERP_BYTES,
    MAX_SERIES, MAX_SERIES_POINTS_PER, MAX_SERIES_POINTS_TOTAL, MAX_STRING_BYTES, MAX_TABLES,
    MAX_TABLE_ROWS_TOTAL,
};
pub use codec::{
    compute_skeleton_id, decode_x3rs, decode_x3wd, encode_frame, Frame, NodeAction, NodeAttr,
    NodeKind, Profile, WireError, WireNode, MAGIC_X3RS, MAGIC_X3WD, MAX_DEPTH_FIRST_PARTY,
    MAX_DEPTH_SANDBOXED, MAX_EVENT_PAYLOAD_BYTES, WIRE_VERSION,
};
pub use format::{format_number, NumFmt};
