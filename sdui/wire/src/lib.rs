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
pub mod stream;
pub mod style_preset;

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
    MAX_DEPTH_SANDBOXED, MAX_EVENT_PAYLOAD_BYTES, MAX_SLOT_DELTA_PATCHES, WIRE_VERSION,
};
pub use format::{format_number, NumFmt};
pub use stream::{
    encode_stream, encode_stream_frame, PushEvent, PushStreamDecoder, StreamDecoder,
    KEEPALIVE_PING, MAX_FIRST_PARTY_FRAME_BYTES, MAX_FIRST_PARTY_STREAM_BYTES,
    MAX_SANDBOXED_FRAME_BYTES, MAX_SANDBOXED_STREAM_BYTES, MAX_STREAM_FRAMES,
};
pub use style_preset::{
    StylePreset, StylePresetTable, ALIGN_NAMES, EMPHASIS_NAMES, MAX_STYLE_PRESETS, SPACING_NAMES,
    SPT1_MAGIC, STYLE_FIELD_NAMES, SURFACE_NAMES, TONE_NAMES,
};
