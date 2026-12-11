//! Disjoint `X3RS` (`FirstParty`) and `X3WD` (`Sandboxed`) binary codecs (`LLP 1210.000` D1, D2).

use crate::cells::{
    validate_expr, AssignOp, BinaryOp, CalcDef, CellDef, FormulaExpr, InterpPart, MathFn,
    ScalarValue, SeriesDef, StaticTable, UnaryOp, MAX_ASSIGNMENTS_PER_EVENT, MAX_CALCS, MAX_CELLS,
    MAX_SERIES, MAX_STRING_BYTES, MAX_TABLES, MAX_TABLE_ROWS_TOTAL,
};
use crate::format::{canonical_f64, NumFmt};
use crate::style_preset::{StylePresetTable, SPT1_MAGIC};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use exact_core::style_ir::StyleIr;
use exact_engine_wire::CumulativeBudget;

pub(crate) const SANDBOXED_MAX_STYLE_BYTES: usize = 16_384;

pub use crate::codec_encode::try_encode_frame;

pub const MAGIC_X3RS: [u8; 4] = *b"X3RS";
pub const MAGIC_X3WD: [u8; 4] = *b"X3WD";
pub const WIRE_VERSION: u8 = 1;
pub const MAX_DEPTH_FIRST_PARTY: usize = 32;
pub const MAX_DEPTH_SANDBOXED: usize = 16;
pub const MAX_EVENT_PAYLOAD_BYTES: usize = 4_096;
pub const MAX_SLOT_DELTA_PATCHES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    FirstParty,
    Sandboxed,
}

impl Profile {
    pub fn magic(self) -> [u8; 4] {
        match self {
            Self::FirstParty => MAGIC_X3RS,
            Self::Sandboxed => MAGIC_X3WD,
        }
    }
    pub fn max_depth(self) -> usize {
        match self {
            Self::FirstParty => MAX_DEPTH_FIRST_PARTY,
            Self::Sandboxed => MAX_DEPTH_SANDBOXED,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
    ProfileMismatch,
    BadVersion,
    Truncated,
    InvalidTag,
    BudgetExceeded,
    CyclicParent,
    DepthExceeded,
    CyclicFormula,
    DuplicateAssignTarget,
    NonTextStringSink,
    NestedTableScan,
    OpLimitExceeded,
    InvalidUtf8,
    TrailingBytes,
    InvalidStyleIr,
    UnsupportedNodeKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum NodeKind {
    Column = 0,
    Row = 1,
    Card = 2,
    Grid = 3,
    Text = 4,
    Kpi = 5,
    Button = 6,
    Slider = 7,
    Switch = 8,
    Input = 9,
    Select = 10,
    Tabs = 11,
    TableView = 12,
    Each = 13,
    Chart = 14,
    Math = 15,
    Diagram = 16,
    PreviewCard = 17,
    // FirstParty (`X3RS`) only:
    ComponentIsland = 128,
    DeferredSlot = 129,
}

impl NodeKind {
    pub fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::Column),
            1 => Some(Self::Row),
            2 => Some(Self::Card),
            3 => Some(Self::Grid),
            4 => Some(Self::Text),
            5 => Some(Self::Kpi),
            6 => Some(Self::Button),
            7 => Some(Self::Slider),
            8 => Some(Self::Switch),
            9 => Some(Self::Input),
            10 => Some(Self::Select),
            11 => Some(Self::Tabs),
            12 => Some(Self::TableView),
            13 => Some(Self::Each),
            14 => Some(Self::Chart),
            15 => Some(Self::Math),
            16 => Some(Self::Diagram),
            17 => Some(Self::PreviewCard),
            128 => Some(Self::ComponentIsland),
            129 => Some(Self::DeferredSlot),
            _ => None,
        }
    }

    pub fn is_first_party_only(self) -> bool {
        matches!(self, Self::ComponentIsland | Self::DeferredSlot)
    }

    pub fn is_reserved_unrendered(self) -> bool {
        matches!(
            self,
            Self::Select | Self::Tabs | Self::TableView | Self::Each
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum NodeAction {
    None,
    Local {
        assignments: Vec<AssignOp>,
        emit: Option<(String, Vec<(String, FormulaExpr)>)>,
    },
    /// FirstParty (`X3RS`) only.
    ServerAction {
        action_name: String,
        envelope_digest: u64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum NodeAttr {
    /// Text-only sinks: `0=textContent, 1=label, 2=value, 3=placeholder, 4=aria-label, 5=title`.
    TextSink { sink: u8, expr: FormulaExpr },
    /// Numeric layout/control hints: `0=min, 1=max, 2=step, 3=columns, 4=gap, 5=maxHeight`.
    NumericProp { prop: u8, value: f64 },
    /// Bind interactive control value directly to scalar cell `cell_idx`.
    BindingCell(u16),
    /// Shared numeric formatting hint for KPI/slider/table display.
    FormatHint(NumFmt),
    /// Chart leaf specification (`mark`: 0=line, 1=bar, 2=area, 3=scatter, 4=pie, 5=sparkline).
    ChartSpec { mark: u8, series_idx: u16 },
    /// Bounded `each` repeater bound to static table `table_idx`.
    EachTable(u16),
    /// Conditional visibility expression (`when`).
    Visibility(FormulaExpr),
    /// FirstParty (`X3RS`) only: pre-compiled Client `ComponentDef` island reference.
    IslandRef {
        component_id: String,
        slot_name: String,
        fallback_node: Option<u16>,
    },
    /// Non-text string sink tag (always refused on decode with `NonTextStringSink`).
    ForbiddenStringSink(String),
    /// Pre-lowered structural math box AST bytes (`S3b`).
    MathAst(Vec<u8>),
    /// Pre-lowered diagram graph bytes (`S3b`).
    DiagramSpec(Vec<u8>),
    /// Runtime `VectorScene` binary payload (`S3a`).
    VectorScene(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct WireNode {
    /// Parent node index (`u16::MAX` = root). Must satisfy `parent < index` in a skeleton.
    pub parent: u16,
    pub kind: NodeKind,
    pub template_id: u32,
    pub style_rule: u16,
    pub attrs: Vec<NodeAttr>,
    pub action: NodeAction,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Frame {
    Init {
        id: String,
        title: String,
        envelope_digest: u64,
    },
    Skeleton {
        skeleton_id: u64,
        version: u32,
        cells: Vec<CellDef>,
        tables: Vec<StaticTable>,
        calcs: Vec<CalcDef>,
        series: Vec<SeriesDef>,
        nodes: Vec<WireNode>,
        style_ir: Vec<u8>,
    },
    SlotDelta {
        skeleton_id: u64,
        seq: u64,
        patches: Vec<(u16, ScalarValue)>,
    },
    AppendNode(WireNode),
    AppendRow {
        table_idx: u16,
        values: Vec<ScalarValue>,
    },
    WidgetEvent {
        action: String,
        payload_json: String,
    },
    Done {
        skeleton_id: u64,
    },
}

/// Deterministic 64-bit FNV-1a content address for sealing a widget/screen skeleton at `done`.
pub fn compute_skeleton_id(payload: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in payload {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Raw frame encoder retained for negative decoder tests that intentionally synthesize
/// over-limit frames. Production emitters must use [`try_encode_frame`].
pub fn encode_frame(profile: Profile, frame: &Frame) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&profile.magic());
    out.push(WIRE_VERSION);
    match frame {
        Frame::Init {
            id,
            title,
            envelope_digest,
        } => {
            out.push(1);
            put_str(&mut out, id);
            put_str(&mut out, title);
            out.extend_from_slice(&envelope_digest.to_le_bytes());
        }
        Frame::Skeleton {
            skeleton_id,
            version,
            cells,
            tables,
            calcs,
            series,
            nodes,
            style_ir,
        } => {
            out.push(2);
            out.extend_from_slice(&skeleton_id.to_le_bytes());
            out.extend_from_slice(&version.to_le_bytes());
            put_u16(&mut out, cells.len() as u16);
            for c in cells {
                put_str(&mut out, &c.name);
                put_scalar(&mut out, &c.init);
            }
            put_u16(&mut out, tables.len() as u16);
            for t in tables {
                put_str(&mut out, &t.name);
                put_u16(&mut out, t.cols.len() as u16);
                for col in &t.cols {
                    put_str(&mut out, col);
                }
                put_u16(&mut out, t.rows.len() as u16);
                for row in &t.rows {
                    for val in row {
                        put_scalar(&mut out, val);
                    }
                }
            }
            put_u16(&mut out, calcs.len() as u16);
            for c in calcs {
                put_str(&mut out, &c.name);
                put_expr(&mut out, &c.expr);
            }
            put_u16(&mut out, series.len() as u16);
            for s in series {
                put_str(&mut out, &s.name);
                put_expr(&mut out, &s.from);
                put_expr(&mut out, &s.to);
                put_u16(&mut out, s.max_points);
                put_expr(&mut out, &s.x_expr);
                put_expr(&mut out, &s.y_expr);
            }
            put_u16(&mut out, nodes.len() as u16);
            for n in nodes {
                put_node(&mut out, n);
            }
            put_bytes(&mut out, style_ir);
        }
        Frame::SlotDelta {
            skeleton_id,
            seq,
            patches,
        } => {
            out.push(3);
            out.extend_from_slice(&skeleton_id.to_le_bytes());
            out.extend_from_slice(&seq.to_le_bytes());
            put_u16(&mut out, patches.len() as u16);
            for (slot, val) in patches {
                put_u16(&mut out, *slot);
                put_scalar(&mut out, val);
            }
        }
        Frame::AppendNode(node) => {
            out.push(4);
            put_node(&mut out, node);
        }
        Frame::AppendRow { table_idx, values } => {
            out.push(5);
            put_u16(&mut out, *table_idx);
            put_u16(&mut out, values.len() as u16);
            for v in values {
                put_scalar(&mut out, v);
            }
        }
        Frame::WidgetEvent {
            action,
            payload_json,
        } => {
            out.push(6);
            put_str(&mut out, action);
            put_str(&mut out, payload_json);
        }
        Frame::Done { skeleton_id } => {
            out.push(7);
            out.extend_from_slice(&skeleton_id.to_le_bytes());
        }
    }
    out
}

/// Disjoint decoder for `FirstParty` (`X3RS`) frames. Refuses `X3WD` with `ProfileMismatch`.
pub fn decode_x3rs(bytes: &[u8], budget: &mut CumulativeBudget) -> Result<Frame, WireError> {
    decode_with_profile(Profile::FirstParty, bytes, budget)
}

/// Disjoint decoder for `Sandboxed` (`X3WD`) frames. Refuses `X3RS` with `ProfileMismatch`.
pub fn decode_x3wd(bytes: &[u8], budget: &mut CumulativeBudget) -> Result<Frame, WireError> {
    decode_with_profile(Profile::Sandboxed, bytes, budget)
}

fn decode_with_profile(
    profile: Profile,
    bytes: &[u8],
    budget: &mut CumulativeBudget,
) -> Result<Frame, WireError> {
    budget
        .charge_bytes(bytes.len())
        .map_err(|_| WireError::BudgetExceeded)?;
    if bytes.len() < 6 {
        return Err(WireError::Truncated);
    }
    let magic: [u8; 4] = bytes[0..4].try_into().unwrap();
    if magic != profile.magic() {
        return Err(WireError::ProfileMismatch);
    }
    if bytes[4] != WIRE_VERSION {
        return Err(WireError::BadVersion);
    }
    let tag = bytes[5];
    let mut r = Reader {
        bytes,
        at: 6,
        profile,
        budget,
    };
    let frame = match tag {
        1 => {
            let id = r.str(64)?;
            let title = r.str(256)?;
            let envelope_digest = r.u64()?;
            Frame::Init {
                id,
                title,
                envelope_digest,
            }
        }
        2 => {
            let skeleton_id = r.u64()?;
            let version = r.u32()?;
            let cell_count = usize::from(r.u16()?);
            if cell_count > MAX_CELLS {
                return Err(WireError::BudgetExceeded);
            }
            let mut cells = Vec::with_capacity(cell_count);
            for _ in 0..cell_count {
                r.item()?;
                let name = r.str(64)?;
                let init = r.scalar()?;
                cells.push(CellDef { name, init });
            }
            let table_count = usize::from(r.u16()?);
            if table_count > MAX_TABLES {
                return Err(WireError::BudgetExceeded);
            }
            let mut tables = Vec::with_capacity(table_count);
            let mut total_rows = 0usize;
            for _ in 0..table_count {
                let name = r.str(64)?;
                let col_count = usize::from(r.u16()?);
                if col_count == 0 || col_count > 8 {
                    return Err(WireError::BudgetExceeded);
                }
                let mut cols = Vec::with_capacity(col_count);
                for _ in 0..col_count {
                    cols.push(r.str(64)?);
                }
                let row_count = usize::from(r.u16()?);
                total_rows = total_rows.saturating_add(row_count);
                if total_rows > MAX_TABLE_ROWS_TOTAL {
                    return Err(WireError::BudgetExceeded);
                }
                let mut rows = Vec::with_capacity(row_count);
                for _ in 0..row_count {
                    r.item()?;
                    let mut row = Vec::with_capacity(col_count);
                    for _ in 0..col_count {
                        row.push(r.scalar()?);
                    }
                    rows.push(row);
                }
                tables.push(StaticTable { name, cols, rows });
            }
            let calc_count = usize::from(r.u16()?);
            if calc_count > MAX_CALCS {
                return Err(WireError::BudgetExceeded);
            }
            let mut calcs = Vec::with_capacity(calc_count);
            let mut count_nodes = 0usize;
            for idx in 0..calc_count {
                r.item()?;
                let name = r.str(64)?;
                let expr = r.expr(0)?;
                validate_expr(&expr, cells.len(), idx, &tables, false, 0, &mut count_nodes)?;
                calcs.push(CalcDef { name, expr });
            }
            let series_count = usize::from(r.u16()?);
            if series_count > MAX_SERIES {
                return Err(WireError::BudgetExceeded);
            }
            let mut series = Vec::with_capacity(series_count);
            for _ in 0..series_count {
                r.item()?;
                let name = r.str(64)?;
                let from = r.expr(0)?;
                let to = r.expr(0)?;
                let max_points = r.u16()?;
                let x_expr = r.expr(0)?;
                let y_expr = r.expr(0)?;
                for e in [&from, &to, &x_expr, &y_expr] {
                    validate_expr(
                        e,
                        cells.len(),
                        calcs.len(),
                        &tables,
                        true,
                        0,
                        &mut count_nodes,
                    )?;
                }
                series.push(SeriesDef {
                    name,
                    from,
                    to,
                    max_points,
                    x_expr,
                    y_expr,
                });
            }
            let node_count = usize::from(r.u16()?);
            let rem = r.remaining();
            r.budget
                .charge_items(node_count, rem)
                .map_err(|_| WireError::BudgetExceeded)?;
            let mut nodes = Vec::with_capacity(node_count);
            let mut depths = Vec::with_capacity(node_count);
            for i in 0..node_count {
                let node = r.node()?;
                let depth = if node.parent == u16::MAX {
                    0usize
                } else {
                    let p = usize::from(node.parent);
                    if p >= i {
                        return Err(WireError::CyclicParent);
                    }
                    depths[p] + 1
                };
                if depth > profile.max_depth() {
                    return Err(WireError::DepthExceeded);
                }
                depths.push(depth);
                validate_node(
                    &node,
                    profile,
                    cells.len(),
                    calcs.len(),
                    &tables,
                    series.len(),
                )?;
                nodes.push(node);
            }
            let style_ir = r.bytes_vec(if profile == Profile::Sandboxed {
                SANDBOXED_MAX_STYLE_BYTES
            } else {
                65_536
            })?;
            let spt1_count = if style_ir.is_empty() {
                0usize
            } else if style_ir.starts_with(&SPT1_MAGIC) {
                StylePresetTable::decode(&style_ir)?.len()
            } else if profile == Profile::Sandboxed {
                // LLP 1219.000 D1: ban raw SIR1 in X3WD (prevents POSITION/OVERFLOW escape).
                return Err(WireError::ProfileMismatch);
            } else {
                StyleIr::decode_bounded(&style_ir, style_ir.len(), 1_024)
                    .map_err(|_| WireError::InvalidStyleIr)?;
                usize::MAX
            };
            if spt1_count != usize::MAX {
                for node in &nodes {
                    if usize::from(node.style_rule) > spt1_count {
                        return Err(WireError::InvalidTag);
                    }
                }
            }
            Frame::Skeleton {
                skeleton_id,
                version,
                cells,
                tables,
                calcs,
                series,
                nodes,
                style_ir,
            }
        }
        3 => {
            let skeleton_id = r.u64()?;
            let seq = r.u64()?;
            let count = usize::from(r.u16()?);
            if count > MAX_SLOT_DELTA_PATCHES {
                return Err(WireError::BudgetExceeded);
            }
            let rem = r.remaining();
            r.budget
                .charge_items(count, rem)
                .map_err(|_| WireError::BudgetExceeded)?;
            let mut patches = Vec::with_capacity(count);
            for _ in 0..count {
                let slot = r.u16()?;
                let val = r.scalar()?;
                patches.push((slot, val));
            }
            Frame::SlotDelta {
                skeleton_id,
                seq,
                patches,
            }
        }
        4 => {
            r.item()?;
            let node = r.node()?;
            validate_node_stateless(&node, profile)?;
            Frame::AppendNode(node)
        }
        5 => {
            let table_idx = r.u16()?;
            let count = usize::from(r.u16()?);
            if count > 16 {
                return Err(WireError::BudgetExceeded);
            }
            let mut values = Vec::with_capacity(count);
            for _ in 0..count {
                values.push(r.scalar()?);
            }
            Frame::AppendRow { table_idx, values }
        }
        6 => {
            let action = r.str(64)?;
            let payload_json = r.str(MAX_EVENT_PAYLOAD_BYTES)?;
            Frame::WidgetEvent {
                action,
                payload_json,
            }
        }
        7 => Frame::Done {
            skeleton_id: r.u64()?,
        },
        _ => return Err(WireError::InvalidTag),
    };
    if r.at != bytes.len() {
        return Err(WireError::TrailingBytes);
    }
    Ok(frame)
}

fn validate_node_stateless(node: &WireNode, profile: Profile) -> Result<(), WireError> {
    if profile == Profile::Sandboxed && node.kind.is_first_party_only() {
        return Err(WireError::ProfileMismatch);
    }
    if node.kind.is_reserved_unrendered() {
        return Err(WireError::UnsupportedNodeKind);
    }
    for attr in &node.attrs {
        match attr {
            NodeAttr::ForbiddenStringSink(_) => return Err(WireError::NonTextStringSink),
            NodeAttr::IslandRef { .. } if profile == Profile::Sandboxed => {
                return Err(WireError::ProfileMismatch);
            }
            NodeAttr::TextSink { sink, .. } => {
                if *sink > 5 {
                    return Err(WireError::NonTextStringSink);
                }
            }
            NodeAttr::ChartSpec { mark, .. } => {
                if *mark > 5 {
                    return Err(WireError::InvalidTag);
                }
            }
            _ => {}
        }
    }
    match &node.action {
        NodeAction::None => {}
        NodeAction::ServerAction { .. } => {
            if profile == Profile::Sandboxed {
                return Err(WireError::ProfileMismatch);
            }
        }
        NodeAction::Local { assignments, .. } => {
            if assignments.len() > MAX_ASSIGNMENTS_PER_EVENT {
                return Err(WireError::BudgetExceeded);
            }
            let mut seen = Vec::with_capacity(assignments.len());
            for op in assignments {
                if seen.contains(&op.target_cell) {
                    return Err(WireError::DuplicateAssignTarget);
                }
                seen.push(op.target_cell);
            }
        }
    }
    Ok(())
}

fn validate_node(
    node: &WireNode,
    profile: Profile,
    cell_count: usize,
    calc_count: usize,
    tables: &[StaticTable],
    series_count: usize,
) -> Result<(), WireError> {
    validate_node_stateless(node, profile)?;
    let mut dummy = 0usize;
    for attr in &node.attrs {
        match attr {
            NodeAttr::TextSink { expr, .. } => {
                validate_expr(expr, cell_count, calc_count, tables, false, 0, &mut dummy)?;
            }
            NodeAttr::Visibility(expr) => {
                validate_expr(expr, cell_count, calc_count, tables, false, 0, &mut dummy)?;
            }
            NodeAttr::BindingCell(c) => {
                if usize::from(*c) >= cell_count {
                    return Err(WireError::InvalidTag);
                }
            }
            NodeAttr::ChartSpec { series_idx, .. } => {
                if usize::from(*series_idx) >= series_count {
                    return Err(WireError::InvalidTag);
                }
            }
            NodeAttr::EachTable(t) => {
                if usize::from(*t) >= tables.len() {
                    return Err(WireError::InvalidTag);
                }
            }
            _ => {}
        }
    }
    if let NodeAction::Local { assignments, emit } = &node.action {
        for op in assignments {
            if usize::from(op.target_cell) >= cell_count {
                return Err(WireError::InvalidTag);
            }
            validate_expr(
                &op.expr, cell_count, calc_count, tables, false, 0, &mut dummy,
            )?;
        }
        if let Some((_, fields)) = emit {
            for (_, expr) in fields {
                validate_expr(expr, cell_count, calc_count, tables, false, 0, &mut dummy)?;
            }
        }
    }
    Ok(())
}

// --- Binary helpers ---

pub(crate) fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_bytes(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_u16(out, s.len() as u16);
    out.extend_from_slice(s.as_bytes());
}

fn put_scalar(out: &mut Vec<u8>, v: &ScalarValue) {
    match v {
        ScalarValue::Number(n) => {
            out.push(0);
            out.extend_from_slice(&canonical_f64(*n).to_le_bytes());
        }
        ScalarValue::Bool(b) => {
            out.push(1);
            out.push(u8::from(*b));
        }
        ScalarValue::Str(s) => {
            out.push(2);
            put_str(out, s);
        }
    }
}

fn put_expr(out: &mut Vec<u8>, expr: &FormulaExpr) {
    match expr {
        FormulaExpr::Lit(v) => {
            out.push(0);
            put_scalar(out, v);
        }
        FormulaExpr::Cell(i) => {
            out.push(1);
            put_u16(out, *i);
        }
        FormulaExpr::Calc(i) => {
            out.push(2);
            put_u16(out, *i);
        }
        FormulaExpr::LoopVar => out.push(3),
        FormulaExpr::Unary(op, a) => {
            out.push(4);
            out.push(*op as u8);
            put_expr(out, a);
        }
        FormulaExpr::Binary(op, a, b) => {
            out.push(5);
            out.push(*op as u8);
            put_expr(out, a);
            put_expr(out, b);
        }
        FormulaExpr::Ternary(c, t, f) => {
            out.push(6);
            put_expr(out, c);
            put_expr(out, t);
            put_expr(out, f);
        }
        FormulaExpr::Math(func, args) => {
            out.push(7);
            out.push(*func as u8);
            out.push(args.len() as u8);
            for a in args {
                put_expr(out, a);
            }
        }
        FormulaExpr::Format(e, fmt) => {
            out.push(8);
            out.push(*fmt as u8);
            put_expr(out, e);
        }
        FormulaExpr::Interp(parts) => {
            out.push(9);
            out.push(parts.len() as u8);
            for p in parts {
                match p {
                    InterpPart::Literal(s) => {
                        out.push(0);
                        put_str(out, s);
                    }
                    InterpPart::Expr(e) => {
                        out.push(1);
                        put_expr(out, e);
                    }
                }
            }
        }
        FormulaExpr::TableLookup {
            table,
            row_idx,
            col,
        } => {
            out.push(10);
            put_u16(out, *table);
            put_u16(out, *col);
            put_expr(out, row_idx);
        }
        FormulaExpr::TableCount {
            table,
            col,
            op,
            rhs,
        } => {
            out.push(11);
            put_u16(out, *table);
            put_u16(out, *col);
            out.push(*op as u8);
            put_expr(out, rhs);
        }
    }
}

fn put_node(out: &mut Vec<u8>, n: &WireNode) {
    put_u16(out, n.parent);
    out.push(n.kind as u8);
    out.extend_from_slice(&n.template_id.to_le_bytes());
    put_u16(out, n.style_rule);
    out.push(n.attrs.len() as u8);
    for attr in &n.attrs {
        match attr {
            NodeAttr::TextSink { sink, expr } => {
                out.push(0);
                out.push(*sink);
                put_expr(out, expr);
            }
            NodeAttr::NumericProp { prop, value } => {
                out.push(1);
                out.push(*prop);
                out.extend_from_slice(&value.to_le_bytes());
            }
            NodeAttr::BindingCell(c) => {
                out.push(2);
                put_u16(out, *c);
            }
            NodeAttr::FormatHint(fmt) => {
                out.push(3);
                out.push(*fmt as u8);
            }
            NodeAttr::ChartSpec { mark, series_idx } => {
                out.push(4);
                out.push(*mark);
                put_u16(out, *series_idx);
            }
            NodeAttr::EachTable(t) => {
                out.push(5);
                put_u16(out, *t);
            }
            NodeAttr::Visibility(expr) => {
                out.push(6);
                put_expr(out, expr);
            }
            NodeAttr::IslandRef {
                component_id,
                slot_name,
                fallback_node,
            } => {
                out.push(7);
                put_str(out, component_id);
                put_str(out, slot_name);
                put_u16(out, fallback_node.unwrap_or(u16::MAX));
            }
            NodeAttr::ForbiddenStringSink(name) => {
                out.push(8);
                put_str(out, name);
            }
            NodeAttr::MathAst(bytes) => {
                out.push(9);
                put_bytes(out, bytes);
            }
            NodeAttr::DiagramSpec(bytes) => {
                out.push(10);
                put_bytes(out, bytes);
            }
            NodeAttr::VectorScene(bytes) => {
                out.push(11);
                put_bytes(out, bytes);
            }
        }
    }
    match &n.action {
        NodeAction::None => out.push(0),
        NodeAction::Local { assignments, emit } => {
            out.push(1);
            out.push(assignments.len() as u8);
            for op in assignments {
                put_u16(out, op.target_cell);
                put_expr(out, &op.expr);
            }
            match emit {
                None => out.push(0),
                Some((action, fields)) => {
                    out.push(1);
                    put_str(out, action);
                    out.push(fields.len() as u8);
                    for (k, e) in fields {
                        put_str(out, k);
                        put_expr(out, e);
                    }
                }
            }
        }
        NodeAction::ServerAction {
            action_name,
            envelope_digest,
        } => {
            out.push(2);
            put_str(out, action_name);
            out.extend_from_slice(&envelope_digest.to_le_bytes());
        }
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    profile: Profile,
    budget: &'a mut CumulativeBudget,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], WireError> {
        let end = self
            .at
            .checked_add(n)
            .filter(|&e| e <= self.bytes.len())
            .ok_or(WireError::Truncated)?;
        let s = &self.bytes[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.at)
    }
    fn item(&mut self) -> Result<(), WireError> {
        let rem = self.remaining();
        self.budget
            .charge_items(1, rem)
            .map_err(|_| WireError::BudgetExceeded)
    }
    fn u8(&mut self) -> Result<u8, WireError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, WireError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, WireError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, WireError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn f64(&mut self) -> Result<f64, WireError> {
        Ok(f64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn str(&mut self, max_len: usize) -> Result<String, WireError> {
        let len = usize::from(self.u16()?);
        if len > max_len {
            return Err(WireError::BudgetExceeded);
        }
        let rem = self.remaining();
        self.budget
            .charge_string(len, rem)
            .map_err(|_| WireError::BudgetExceeded)?;
        let raw = self.take(len)?;
        let s = core::str::from_utf8(raw).map_err(|_| WireError::InvalidUtf8)?;
        Ok(String::from(s))
    }
    fn bytes_vec(&mut self, max_len: usize) -> Result<Vec<u8>, WireError> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err(WireError::BudgetExceeded);
        }
        let rem = self.remaining();
        self.budget
            .charge_alloc(len, rem)
            .map_err(|_| WireError::BudgetExceeded)?;
        Ok(self.take(len)?.to_vec())
    }
    fn scalar(&mut self) -> Result<ScalarValue, WireError> {
        match self.u8()? {
            0 => Ok(ScalarValue::Number(canonical_f64(self.f64()?))),
            1 => Ok(ScalarValue::Bool(self.u8()? != 0)),
            2 => Ok(ScalarValue::Str(self.str(MAX_STRING_BYTES)?)),
            _ => Err(WireError::InvalidTag),
        }
    }
    fn expr(&mut self, depth: usize) -> Result<FormulaExpr, WireError> {
        if depth > crate::cells::MAX_EXPR_DEPTH {
            return Err(WireError::DepthExceeded);
        }
        match self.u8()? {
            0 => Ok(FormulaExpr::Lit(self.scalar()?)),
            1 => Ok(FormulaExpr::Cell(self.u16()?)),
            2 => Ok(FormulaExpr::Calc(self.u16()?)),
            3 => Ok(FormulaExpr::LoopVar),
            4 => {
                let op = UnaryOp::from_tag(self.u8()?).ok_or(WireError::InvalidTag)?;
                Ok(FormulaExpr::Unary(op, Box::new(self.expr(depth + 1)?)))
            }
            5 => {
                let op = BinaryOp::from_tag(self.u8()?).ok_or(WireError::InvalidTag)?;
                let a = self.expr(depth + 1)?;
                let b = self.expr(depth + 1)?;
                Ok(FormulaExpr::Binary(op, Box::new(a), Box::new(b)))
            }
            6 => {
                let c = self.expr(depth + 1)?;
                let t = self.expr(depth + 1)?;
                let f = self.expr(depth + 1)?;
                Ok(FormulaExpr::Ternary(Box::new(c), Box::new(t), Box::new(f)))
            }
            7 => {
                let func = MathFn::from_tag(self.u8()?).ok_or(WireError::InvalidTag)?;
                let argc = usize::from(self.u8()?);
                if argc > 3 {
                    return Err(WireError::InvalidTag);
                }
                let mut args = Vec::with_capacity(argc);
                for _ in 0..argc {
                    args.push(self.expr(depth + 1)?);
                }
                Ok(FormulaExpr::Math(func, args))
            }
            8 => {
                let fmt = NumFmt::from_tag(self.u8()?).ok_or(WireError::InvalidTag)?;
                Ok(FormulaExpr::Format(Box::new(self.expr(depth + 1)?), fmt))
            }
            9 => {
                let count = usize::from(self.u8()?);
                if count > 32 {
                    return Err(WireError::BudgetExceeded);
                }
                let mut parts = Vec::with_capacity(count);
                for _ in 0..count {
                    match self.u8()? {
                        0 => parts.push(InterpPart::Literal(self.str(256)?)),
                        1 => parts.push(InterpPart::Expr(self.expr(depth + 1)?)),
                        _ => return Err(WireError::InvalidTag),
                    }
                }
                Ok(FormulaExpr::Interp(parts))
            }
            10 => {
                let table = self.u16()?;
                let col = self.u16()?;
                let row_idx = self.expr(depth + 1)?;
                Ok(FormulaExpr::TableLookup {
                    table,
                    row_idx: Box::new(row_idx),
                    col,
                })
            }
            11 => {
                let table = self.u16()?;
                let col = self.u16()?;
                let op = BinaryOp::from_tag(self.u8()?).ok_or(WireError::InvalidTag)?;
                let rhs = self.expr(depth + 1)?;
                Ok(FormulaExpr::TableCount {
                    table,
                    col,
                    op,
                    rhs: Box::new(rhs),
                })
            }
            _ => Err(WireError::InvalidTag),
        }
    }
    fn node(&mut self) -> Result<WireNode, WireError> {
        let parent = self.u16()?;
        let kind = NodeKind::from_tag(self.u8()?).ok_or(WireError::UnsupportedNodeKind)?;
        if kind.is_reserved_unrendered() {
            return Err(WireError::UnsupportedNodeKind);
        }
        let template_id = self.u32()?;
        let style_rule = self.u16()?;
        let attr_count = usize::from(self.u8()?);
        if attr_count > 16 {
            return Err(WireError::BudgetExceeded);
        }
        let mut attrs = Vec::with_capacity(attr_count);
        for _ in 0..attr_count {
            let attr = match self.u8()? {
                0 => {
                    let sink = self.u8()?;
                    let expr = self.expr(0)?;
                    NodeAttr::TextSink { sink, expr }
                }
                1 => {
                    let prop = self.u8()?;
                    let value = self.f64()?;
                    if !value.is_finite() {
                        return Err(WireError::InvalidTag);
                    }
                    NodeAttr::NumericProp { prop, value }
                }
                2 => NodeAttr::BindingCell(self.u16()?),
                3 => {
                    NodeAttr::FormatHint(NumFmt::from_tag(self.u8()?).ok_or(WireError::InvalidTag)?)
                }
                4 => {
                    let mark = self.u8()?;
                    if mark > 5 {
                        return Err(WireError::InvalidTag);
                    }
                    NodeAttr::ChartSpec {
                        mark,
                        series_idx: self.u16()?,
                    }
                }
                5 => NodeAttr::EachTable(self.u16()?),
                6 => NodeAttr::Visibility(self.expr(0)?),
                7 => {
                    let component_id = self.str(64)?;
                    let slot_name = self.str(64)?;
                    let fb = self.u16()?;
                    NodeAttr::IslandRef {
                        component_id,
                        slot_name,
                        fallback_node: (fb != u16::MAX).then_some(fb),
                    }
                }
                8 => NodeAttr::ForbiddenStringSink(self.str(64)?),
                9 => NodeAttr::MathAst(self.bytes_vec(16_384)?),
                10 => NodeAttr::DiagramSpec(self.bytes_vec(16_384)?),
                11 => NodeAttr::VectorScene(self.bytes_vec(65_536)?),
                _ => return Err(WireError::InvalidTag),
            };
            attrs.push(attr);
        }
        let action = match self.u8()? {
            0 => NodeAction::None,
            1 => {
                let count = usize::from(self.u8()?);
                if count > MAX_ASSIGNMENTS_PER_EVENT {
                    return Err(WireError::BudgetExceeded);
                }
                let mut assignments = Vec::with_capacity(count);
                for _ in 0..count {
                    let target_cell = self.u16()?;
                    let expr = self.expr(0)?;
                    assignments.push(AssignOp { target_cell, expr });
                }
                let emit = if self.u8()? != 0 {
                    let action_name = self.str(64)?;
                    let field_count = usize::from(self.u8()?);
                    if field_count > 16 {
                        return Err(WireError::BudgetExceeded);
                    }
                    let mut fields = Vec::with_capacity(field_count);
                    for _ in 0..field_count {
                        let k = self.str(64)?;
                        if fields
                            .iter()
                            .any(|(prev, _): &(String, FormulaExpr)| prev == &k)
                        {
                            return Err(WireError::InvalidTag);
                        }
                        let e = self.expr(0)?;
                        fields.push((k, e));
                    }
                    Some((action_name, fields))
                } else {
                    None
                };
                NodeAction::Local { assignments, emit }
            }
            2 => {
                let action_name = self.str(64)?;
                let envelope_digest = self.u64()?;
                if self.profile == Profile::Sandboxed {
                    return Err(WireError::ProfileMismatch);
                }
                NodeAction::ServerAction {
                    action_name,
                    envelope_digest,
                }
            }
            _ => return Err(WireError::InvalidTag),
        };
        Ok(WireNode {
            parent,
            kind,
            template_id,
            style_rule,
            attrs,
            action,
        })
    }
}
