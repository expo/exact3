//! Standalone `SubArenaId`-owned `WidgetCellGraph` (`LLP 1210.000` D3).
//!
//! Reclaimable wholesale on widget eviction without mutating `engine/core/src/demand.rs`.
//! Enforces strict ceilings: <= 32 scalar cells, <= 64 acyclic `FormulaExpr` nodes,
//! <= 16 expression depth, <= 4 static tables (<= 256 rows total), <= 4 `series`
//! generators (<= 120 points/series, <= 240 points total), <= 8 `count()` nodes,
//! forbidding `count()` inside `series`, <= 4 simultaneous pure assignments per event
//! with duplicate-target refusal, and <= 4,096 evaluated ops per turn.

use crate::codec::WireError;
use crate::format::{canonical_eq, canonical_f64, format_number, NumFmt};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

pub const MAX_CELLS: usize = 32;
pub const MAX_STRING_BYTES: usize = 1_024;
pub const MAX_CALCS: usize = 64;
pub const MAX_EXPR_DEPTH: usize = 16;
pub const MAX_TABLES: usize = 4;
pub const MAX_TABLE_ROWS_TOTAL: usize = 256;
pub const MAX_SERIES: usize = 4;
pub const MAX_SERIES_POINTS_PER: usize = 120;
pub const MAX_SERIES_POINTS_TOTAL: usize = 240;
pub const MAX_COUNT_NODES: usize = 8;
pub const MAX_INTERP_BYTES: usize = 256;
pub const MAX_ASSIGNMENTS_PER_EVENT: usize = 4;
pub const MAX_EVAL_OPS_PER_TURN: usize = 4_096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ScalarKind {
    Number = 0,
    Bool = 1,
    Str = 2,
}

impl ScalarKind {
    pub fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::Number),
            1 => Some(Self::Bool),
            2 => Some(Self::Str),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum ScalarValue {
    Number(f64),
    Bool(bool),
    Str(String),
}

impl PartialEq for ScalarValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => canonical_eq(*a, *b),
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Str(a), Self::Str(b)) => a == b,
            _ => false,
        }
    }
}

impl ScalarValue {
    pub fn kind(&self) -> ScalarKind {
        match self {
            Self::Number(_) => ScalarKind::Number,
            Self::Bool(_) => ScalarKind::Bool,
            Self::Str(_) => ScalarKind::Str,
        }
    }

    pub fn as_number(&self) -> f64 {
        match *self {
            Self::Number(v) => canonical_f64(v),
            Self::Bool(b) => {
                if b {
                    1.0
                } else {
                    0.0
                }
            }
            Self::Str(_) => f64::NAN,
        }
    }

    pub fn as_bool(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Number(v) => v.is_finite() && *v != 0.0,
            Self::Str(s) => !s.is_empty(),
        }
    }

    pub fn to_display(&self) -> String {
        match self {
            Self::Number(v) => format_number(*v, NumFmt::Plain),
            Self::Bool(b) => String::from(if *b { "true" } else { "false" }),
            Self::Str(s) => s.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum UnaryOp {
    Neg = 0,
    Not = 1,
}

impl UnaryOp {
    pub fn from_tag(t: u8) -> Option<Self> {
        match t {
            0 => Some(Self::Neg),
            1 => Some(Self::Not),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum BinaryOp {
    Add = 0,
    Sub = 1,
    Mul = 2,
    Div = 3,
    Eq = 4,
    Ne = 5,
    Lt = 6,
    Le = 7,
    Gt = 8,
    Ge = 9,
    And = 10,
    Or = 11,
}

impl BinaryOp {
    pub fn from_tag(t: u8) -> Option<Self> {
        match t {
            0 => Some(Self::Add),
            1 => Some(Self::Sub),
            2 => Some(Self::Mul),
            3 => Some(Self::Div),
            4 => Some(Self::Eq),
            5 => Some(Self::Ne),
            6 => Some(Self::Lt),
            7 => Some(Self::Le),
            8 => Some(Self::Gt),
            9 => Some(Self::Ge),
            10 => Some(Self::And),
            11 => Some(Self::Or),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MathFn {
    Abs = 0,
    Min = 1,
    Max = 2,
    Clamp = 3,
    Floor = 4,
    Ceil = 5,
    Round = 6,
    Pow = 7,
    Sqrt = 8,
    Log = 9,
    Exp = 10,
    Mod = 11,
}

impl MathFn {
    pub fn from_tag(t: u8) -> Option<Self> {
        match t {
            0 => Some(Self::Abs),
            1 => Some(Self::Min),
            2 => Some(Self::Max),
            3 => Some(Self::Clamp),
            4 => Some(Self::Floor),
            5 => Some(Self::Ceil),
            6 => Some(Self::Round),
            7 => Some(Self::Pow),
            8 => Some(Self::Sqrt),
            9 => Some(Self::Log),
            10 => Some(Self::Exp),
            11 => Some(Self::Mod),
            _ => None,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "abs" => Some(Self::Abs),
            "min" => Some(Self::Min),
            "max" => Some(Self::Max),
            "clamp" => Some(Self::Clamp),
            "floor" => Some(Self::Floor),
            "ceil" => Some(Self::Ceil),
            "round" => Some(Self::Round),
            "pow" => Some(Self::Pow),
            "sqrt" => Some(Self::Sqrt),
            "log" => Some(Self::Log),
            "exp" => Some(Self::Exp),
            "mod" => Some(Self::Mod),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum InterpPart {
    Literal(String),
    Expr(FormulaExpr),
}

#[derive(Clone, Debug, PartialEq)]
pub enum FormulaExpr {
    Lit(ScalarValue),
    Cell(u16),
    Calc(u16),
    LoopVar,
    Unary(UnaryOp, Box<FormulaExpr>),
    Binary(BinaryOp, Box<FormulaExpr>, Box<FormulaExpr>),
    Ternary(Box<FormulaExpr>, Box<FormulaExpr>, Box<FormulaExpr>),
    Math(MathFn, Vec<FormulaExpr>),
    Format(Box<FormulaExpr>, NumFmt),
    Interp(Vec<InterpPart>),
    TableLookup {
        table: u16,
        row_idx: Box<FormulaExpr>,
        col: u16,
    },
    TableCount {
        table: u16,
        col: u16,
        op: BinaryOp,
        rhs: Box<FormulaExpr>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct CellDef {
    pub name: String,
    pub init: ScalarValue,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StaticTable {
    pub name: String,
    pub cols: Vec<String>,
    pub rows: Vec<Vec<ScalarValue>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CalcDef {
    pub name: String,
    pub expr: FormulaExpr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SeriesDef {
    pub name: String,
    pub from: FormulaExpr,
    pub to: FormulaExpr,
    pub max_points: u16,
    pub x_expr: FormulaExpr,
    pub y_expr: FormulaExpr,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeriesPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AssignOp {
    pub target_cell: u16,
    pub expr: FormulaExpr,
}

/// Reclaimable per-widget reactive state cell, formula DAG, table, and series engine.
#[derive(Clone, Debug, Default)]
pub struct WidgetCellGraph {
    pub cells: Vec<CellDef>,
    values: Vec<ScalarValue>,
    pub tables: Vec<StaticTable>,
    pub calcs: Vec<CalcDef>,
    calc_values: Vec<ScalarValue>,
    pub series: Vec<SeriesDef>,
    series_values: Vec<Vec<SeriesPoint>>,
    pub last_turn_ops: usize,
}

/// Compact mutable snapshot of a [`WidgetCellGraph`] (excludes immutable `tables` and
/// expressions so staging/rollback is O(cells + calcs + series) instead of cloning tables).
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetGraphMutableState {
    values: Vec<ScalarValue>,
    calc_values: Vec<ScalarValue>,
    series_values: Vec<Vec<SeriesPoint>>,
    last_turn_ops: usize,
}

impl WidgetGraphMutableState {
    pub fn cell_values(&self) -> &[ScalarValue] {
        &self.values
    }
}

impl WidgetCellGraph {
    pub fn cell_values(&self) -> &[ScalarValue] {
        &self.values
    }

    /// Construct and validate a `WidgetCellGraph` against all `LLP 1210.000` D3 ceilings
    /// (acyclicity, depth, table/series caps, count-in-series refusal, op budget).
    pub fn build(
        cells: Vec<CellDef>,
        tables: Vec<StaticTable>,
        calcs: Vec<CalcDef>,
        series: Vec<SeriesDef>,
    ) -> Result<Self, WireError> {
        if cells.len() > MAX_CELLS || calcs.len() > MAX_CALCS {
            return Err(WireError::BudgetExceeded);
        }
        for c in &cells {
            if let ScalarValue::Str(s) = &c.init {
                if s.len() > MAX_STRING_BYTES {
                    return Err(WireError::BudgetExceeded);
                }
            }
        }
        if tables.len() > MAX_TABLES || series.len() > MAX_SERIES {
            return Err(WireError::BudgetExceeded);
        }
        let total_rows: usize = tables.iter().map(|t| t.rows.len()).sum();
        if total_rows > MAX_TABLE_ROWS_TOTAL {
            return Err(WireError::BudgetExceeded);
        }
        for t in &tables {
            for row in &t.rows {
                if row.len() != t.cols.len() {
                    return Err(WireError::InvalidTag);
                }
            }
        }
        let mut count_nodes = 0usize;
        for (idx, calc) in calcs.iter().enumerate() {
            validate_expr(
                &calc.expr,
                cells.len(),
                idx,
                &tables,
                false,
                0,
                &mut count_nodes,
            )?;
        }
        let mut max_pts_total = 0usize;
        for s in &series {
            if usize::from(s.max_points) > MAX_SERIES_POINTS_PER {
                return Err(WireError::BudgetExceeded);
            }
            max_pts_total = max_pts_total.saturating_add(usize::from(s.max_points));
            if max_pts_total > MAX_SERIES_POINTS_TOTAL {
                return Err(WireError::BudgetExceeded);
            }
            validate_expr(
                &s.from,
                cells.len(),
                calcs.len(),
                &tables,
                true,
                0,
                &mut count_nodes,
            )?;
            validate_expr(
                &s.to,
                cells.len(),
                calcs.len(),
                &tables,
                true,
                0,
                &mut count_nodes,
            )?;
            validate_expr(
                &s.x_expr,
                cells.len(),
                calcs.len(),
                &tables,
                true,
                0,
                &mut count_nodes,
            )?;
            validate_expr(
                &s.y_expr,
                cells.len(),
                calcs.len(),
                &tables,
                true,
                0,
                &mut count_nodes,
            )?;
        }
        if count_nodes > MAX_COUNT_NODES {
            return Err(WireError::BudgetExceeded);
        }
        let values = cells.iter().map(|c| c.init.clone()).collect();
        let mut graph = Self {
            cells,
            values,
            tables,
            calcs,
            calc_values: Vec::new(),
            series,
            series_values: Vec::new(),
            last_turn_ops: 0,
        };
        graph.recompute()?;
        Ok(graph)
    }

    pub fn cell_value(&self, idx: u16) -> Option<&ScalarValue> {
        self.values.get(usize::from(idx))
    }

    pub fn calc_value(&self, idx: u16) -> Option<&ScalarValue> {
        self.calc_values.get(usize::from(idx))
    }

    pub fn series_points(&self, idx: u16) -> Option<&[SeriesPoint]> {
        self.series_values.get(usize::from(idx)).map(Vec::as_slice)
    }

    pub fn series_name(&self, idx: u16) -> Option<&str> {
        self.series.get(usize::from(idx)).map(|s| s.name.as_str())
    }

    /// Snapshot only mutable evaluation state for fast atomic rollback (`LLP 1222.000` D2).
    pub fn snapshot_mutable_state(&self) -> WidgetGraphMutableState {
        WidgetGraphMutableState {
            values: self.values.clone(),
            calc_values: self.calc_values.clone(),
            series_values: self.series_values.clone(),
            last_turn_ops: self.last_turn_ops,
        }
    }

    /// Restore mutable evaluation state from a snapshot taken before a refused turn.
    pub fn restore_mutable_state(&mut self, snap: WidgetGraphMutableState) {
        self.values = snap.values;
        self.calc_values = snap.calc_values;
        self.series_values = snap.series_values;
        self.last_turn_ops = snap.last_turn_ops;
    }

    /// Tiny scalar snapshot (~100 B) for persisting across chat-list eviction and relaunch.
    pub fn snapshot(&self) -> Vec<(String, ScalarValue)> {
        self.cells
            .iter()
            .zip(self.values.iter())
            .map(|(c, v)| (c.name.clone(), v.clone()))
            .collect()
    }

    /// Restore or migrate matching `(name, kind)` State Cells from a prior revision/snapshot.
    pub fn migrate_from(&mut self, saved: &[(String, ScalarValue)]) -> Result<(), WireError> {
        let prev = self.snapshot_mutable_state();
        for (i, def) in self.cells.iter().enumerate() {
            if let Some((_, val)) = saved
                .iter()
                .find(|(n, v)| n == &def.name && v.kind() == def.init.kind())
            {
                if let ScalarValue::Str(s) = val {
                    if s.len() > MAX_STRING_BYTES {
                        self.restore_mutable_state(prev);
                        return Err(WireError::BudgetExceeded);
                    }
                }
                self.values[i] = match val {
                    ScalarValue::Number(n) => ScalarValue::Number(canonical_f64(*n)),
                    other => other.clone(),
                };
            }
        }
        if let Err(e) = self.recompute() {
            self.restore_mutable_state(prev);
            return Err(e);
        }
        Ok(())
    }

    /// Write a single scalar control value directly (e.g. slider/input/switch) and recompute.
    /// Returns `Ok(false)` on a canonical no-op (`P1`), and rolls back state atomically on error (`P13`).
    pub fn set_cell(&mut self, cell_idx: u16, value: ScalarValue) -> Result<bool, WireError> {
        let i = usize::from(cell_idx);
        let cur = self.values.get(i).ok_or(WireError::InvalidTag)?;
        if cur.kind() != value.kind() {
            return Err(WireError::InvalidTag);
        }
        if let ScalarValue::Str(s) = &value {
            if s.len() > MAX_STRING_BYTES {
                return Err(WireError::BudgetExceeded);
            }
        }
        let next = match value {
            ScalarValue::Number(n) => ScalarValue::Number(canonical_f64(n)),
            other => other,
        };
        if self.values[i] == next {
            self.last_turn_ops = 0;
            return Ok(false);
        }
        let prev = self.snapshot_mutable_state();
        self.values[i] = next;
        match self.recompute() {
            Ok(()) => Ok(true),
            Err(e) => {
                self.restore_mutable_state(prev);
                Err(e)
            }
        }
    }

    /// Execute <= 4 simultaneous pure assignments against the pre-event snapshot (`P13`).
    /// Duplicate `target_cell` indices are refused before any mutation.
    pub fn apply_assignments(&mut self, ops: &[AssignOp]) -> Result<(), WireError> {
        if ops.len() > MAX_ASSIGNMENTS_PER_EVENT {
            return Err(WireError::BudgetExceeded);
        }
        let mut seen = Vec::with_capacity(ops.len());
        let mut dummy_counts = 0usize;
        for op in ops {
            if usize::from(op.target_cell) >= self.values.len() {
                return Err(WireError::InvalidTag);
            }
            if seen.contains(&op.target_cell) {
                return Err(WireError::DuplicateAssignTarget);
            }
            seen.push(op.target_cell);
            validate_expr(
                &op.expr,
                self.values.len(),
                self.calcs.len(),
                &self.tables,
                false,
                0,
                &mut dummy_counts,
            )?;
        }
        let mut budget = MAX_EVAL_OPS_PER_TURN;
        let mut staged = Vec::with_capacity(ops.len());
        for op in ops {
            let val = eval_expr(
                &op.expr,
                &self.values,
                &self.calc_values,
                &self.tables,
                None,
                &mut budget,
            )?;
            let target_kind = self.values[usize::from(op.target_cell)].kind();
            let coerced = match (target_kind, val) {
                (ScalarKind::Number, v) => ScalarValue::Number(v.as_number()),
                (ScalarKind::Bool, v) => ScalarValue::Bool(v.as_bool()),
                (ScalarKind::Str, ScalarValue::Str(s)) => {
                    if s.len() > MAX_STRING_BYTES {
                        return Err(WireError::BudgetExceeded);
                    }
                    ScalarValue::Str(s)
                }
                (ScalarKind::Str, v) => {
                    let s = v.to_display();
                    if s.len() > MAX_STRING_BYTES {
                        return Err(WireError::BudgetExceeded);
                    }
                    ScalarValue::Str(s)
                }
            };
            staged.push((usize::from(op.target_cell), coerced));
        }
        let prev = self.snapshot_mutable_state();
        for (idx, val) in staged {
            self.values[idx] = val;
        }
        match self.recompute_with_budget(&mut budget) {
            Ok(()) => {
                self.last_turn_ops = MAX_EVAL_OPS_PER_TURN - budget;
                Ok(())
            }
            Err(e) => {
                self.restore_mutable_state(prev);
                Err(e)
            }
        }
    }

    /// Evaluate an arbitrary read-only expression (e.g. `when` visibility or `emit` payload).
    pub fn eval(&self, expr: &FormulaExpr) -> Result<ScalarValue, WireError> {
        let mut budget = MAX_EVAL_OPS_PER_TURN;
        eval_expr(
            expr,
            &self.values,
            &self.calc_values,
            &self.tables,
            None,
            &mut budget,
        )
    }

    pub fn recompute(&mut self) -> Result<(), WireError> {
        let mut budget = MAX_EVAL_OPS_PER_TURN;
        self.recompute_with_budget(&mut budget)?;
        self.last_turn_ops = MAX_EVAL_OPS_PER_TURN - budget;
        Ok(())
    }

    fn recompute_with_budget(&mut self, budget: &mut usize) -> Result<(), WireError> {
        let mut next_calcs = Vec::with_capacity(self.calcs.len());
        for calc in &self.calcs {
            let v = eval_expr(
                &calc.expr,
                &self.values,
                &next_calcs,
                &self.tables,
                None,
                budget,
            )?;
            next_calcs.push(v);
        }
        let mut next_series = Vec::with_capacity(self.series.len());
        let mut total_points = 0usize;
        for s in &self.series {
            let start = eval_expr(
                &s.from,
                &self.values,
                &next_calcs,
                &self.tables,
                None,
                budget,
            )?
            .as_number();
            let end = eval_expr(&s.to, &self.values, &next_calcs, &self.tables, None, budget)?
                .as_number();
            let mut pts = Vec::new();
            if start.is_finite() && end.is_finite() && end >= start {
                let cap = usize::from(s.max_points).min(MAX_SERIES_POINTS_PER);
                let span = libm::floor(end - start);
                let count = if !span.is_finite() || span >= (cap as f64) {
                    cap
                } else {
                    (span as usize).saturating_add(1).min(cap)
                };
                for k in 0..count {
                    total_points += 1;
                    if total_points > MAX_SERIES_POINTS_TOTAL {
                        return Err(WireError::BudgetExceeded);
                    }
                    let var = start + (k as f64);
                    let x = eval_expr(
                        &s.x_expr,
                        &self.values,
                        &next_calcs,
                        &self.tables,
                        Some(var),
                        budget,
                    )?
                    .as_number();
                    let y = eval_expr(
                        &s.y_expr,
                        &self.values,
                        &next_calcs,
                        &self.tables,
                        Some(var),
                        budget,
                    )?
                    .as_number();
                    pts.push(SeriesPoint {
                        x: canonical_f64(x),
                        y: canonical_f64(y),
                    });
                }
            }
            next_series.push(pts);
        }
        self.calc_values = next_calcs;
        self.series_values = next_series;
        Ok(())
    }
}

pub fn validate_expr(
    expr: &FormulaExpr,
    cell_count: usize,
    max_calc_exclusive: usize,
    tables: &[StaticTable],
    in_series: bool,
    depth: usize,
    count_nodes: &mut usize,
) -> Result<(), WireError> {
    if depth > MAX_EXPR_DEPTH {
        return Err(WireError::DepthExceeded);
    }
    match expr {
        FormulaExpr::Lit(ScalarValue::Str(s)) if s.len() > MAX_STRING_BYTES => {
            Err(WireError::BudgetExceeded)
        }
        FormulaExpr::Lit(_) => Ok(()),
        FormulaExpr::Cell(id) => {
            if usize::from(*id) < cell_count {
                Ok(())
            } else {
                Err(WireError::InvalidTag)
            }
        }
        FormulaExpr::Calc(id) => {
            if usize::from(*id) < max_calc_exclusive {
                Ok(())
            } else {
                Err(WireError::CyclicFormula)
            }
        }
        FormulaExpr::LoopVar => {
            if in_series {
                Ok(())
            } else {
                Err(WireError::InvalidTag)
            }
        }
        FormulaExpr::Unary(_, a) => validate_expr(
            a,
            cell_count,
            max_calc_exclusive,
            tables,
            in_series,
            depth + 1,
            count_nodes,
        ),
        FormulaExpr::Binary(_, a, b) => {
            validate_expr(
                a,
                cell_count,
                max_calc_exclusive,
                tables,
                in_series,
                depth + 1,
                count_nodes,
            )?;
            validate_expr(
                b,
                cell_count,
                max_calc_exclusive,
                tables,
                in_series,
                depth + 1,
                count_nodes,
            )
        }
        FormulaExpr::Ternary(c, t, f) => {
            validate_expr(
                c,
                cell_count,
                max_calc_exclusive,
                tables,
                in_series,
                depth + 1,
                count_nodes,
            )?;
            validate_expr(
                t,
                cell_count,
                max_calc_exclusive,
                tables,
                in_series,
                depth + 1,
                count_nodes,
            )?;
            validate_expr(
                f,
                cell_count,
                max_calc_exclusive,
                tables,
                in_series,
                depth + 1,
                count_nodes,
            )
        }
        FormulaExpr::Math(f, args) => {
            let expected = match f {
                MathFn::Abs
                | MathFn::Floor
                | MathFn::Ceil
                | MathFn::Round
                | MathFn::Sqrt
                | MathFn::Log
                | MathFn::Exp => 1,
                MathFn::Min | MathFn::Max | MathFn::Pow | MathFn::Mod => 2,
                MathFn::Clamp => 3,
            };
            if args.len() != expected {
                return Err(WireError::InvalidTag);
            }
            for a in args {
                validate_expr(
                    a,
                    cell_count,
                    max_calc_exclusive,
                    tables,
                    in_series,
                    depth + 1,
                    count_nodes,
                )?;
            }
            Ok(())
        }
        FormulaExpr::Format(e, _) => validate_expr(
            e,
            cell_count,
            max_calc_exclusive,
            tables,
            in_series,
            depth + 1,
            count_nodes,
        ),
        FormulaExpr::Interp(parts) => {
            if parts.len() > 32 {
                return Err(WireError::BudgetExceeded);
            }
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    validate_expr(
                        e,
                        cell_count,
                        max_calc_exclusive,
                        tables,
                        in_series,
                        depth + 1,
                        count_nodes,
                    )?;
                }
            }
            Ok(())
        }
        FormulaExpr::TableLookup {
            table,
            row_idx,
            col,
        } => {
            let tbl = tables
                .get(usize::from(*table))
                .ok_or(WireError::InvalidTag)?;
            if usize::from(*col) >= tbl.cols.len() {
                return Err(WireError::InvalidTag);
            }
            validate_expr(
                row_idx,
                cell_count,
                max_calc_exclusive,
                tables,
                in_series,
                depth + 1,
                count_nodes,
            )
        }
        FormulaExpr::TableCount {
            table,
            col,
            op: _,
            rhs,
        } => {
            if in_series {
                return Err(WireError::NestedTableScan);
            }
            *count_nodes += 1;
            if *count_nodes > MAX_COUNT_NODES {
                return Err(WireError::BudgetExceeded);
            }
            let tbl = tables
                .get(usize::from(*table))
                .ok_or(WireError::InvalidTag)?;
            if usize::from(*col) >= tbl.cols.len() {
                return Err(WireError::InvalidTag);
            }
            validate_expr(
                rhs,
                cell_count,
                max_calc_exclusive,
                tables,
                in_series,
                depth + 1,
                count_nodes,
            )
        }
    }
}

fn spend(budget: &mut usize, ops: usize) -> Result<(), WireError> {
    *budget = budget.checked_sub(ops).ok_or(WireError::OpLimitExceeded)?;
    Ok(())
}

fn eval_expr(
    expr: &FormulaExpr,
    cells: &[ScalarValue],
    calcs: &[ScalarValue],
    tables: &[StaticTable],
    loop_var: Option<f64>,
    budget: &mut usize,
) -> Result<ScalarValue, WireError> {
    spend(budget, 1)?;
    match expr {
        FormulaExpr::Lit(v) => Ok(v.clone()),
        FormulaExpr::Cell(i) => cells
            .get(usize::from(*i))
            .cloned()
            .ok_or(WireError::InvalidTag),
        FormulaExpr::Calc(i) => calcs
            .get(usize::from(*i))
            .cloned()
            .ok_or(WireError::InvalidTag),
        FormulaExpr::LoopVar => Ok(ScalarValue::Number(canonical_f64(
            loop_var.ok_or(WireError::InvalidTag)?,
        ))),
        FormulaExpr::Unary(op, inner) => {
            let v = eval_expr(inner, cells, calcs, tables, loop_var, budget)?;
            Ok(match op {
                UnaryOp::Neg => ScalarValue::Number(canonical_f64(-v.as_number())),
                UnaryOp::Not => ScalarValue::Bool(!v.as_bool()),
            })
        }
        FormulaExpr::Binary(op, lhs, rhs) => {
            let a = eval_expr(lhs, cells, calcs, tables, loop_var, budget)?;
            match op {
                BinaryOp::And => {
                    if !a.as_bool() {
                        return Ok(ScalarValue::Bool(false));
                    }
                    let b = eval_expr(rhs, cells, calcs, tables, loop_var, budget)?;
                    return Ok(ScalarValue::Bool(b.as_bool()));
                }
                BinaryOp::Or => {
                    if a.as_bool() {
                        return Ok(ScalarValue::Bool(true));
                    }
                    let b = eval_expr(rhs, cells, calcs, tables, loop_var, budget)?;
                    return Ok(ScalarValue::Bool(b.as_bool()));
                }
                _ => {}
            }
            let b = eval_expr(rhs, cells, calcs, tables, loop_var, budget)?;
            Ok(eval_binary(*op, a, b))
        }
        FormulaExpr::Ternary(cond, t, f) => {
            let c = eval_expr(cond, cells, calcs, tables, loop_var, budget)?;
            if c.as_bool() {
                eval_expr(t, cells, calcs, tables, loop_var, budget)
            } else {
                eval_expr(f, cells, calcs, tables, loop_var, budget)
            }
        }
        FormulaExpr::Math(func, args) => {
            let mut vals = Vec::with_capacity(args.len());
            for a in args {
                vals.push(eval_expr(a, cells, calcs, tables, loop_var, budget)?.as_number());
            }
            let out = match func {
                MathFn::Abs => libm::fabs(vals[0]),
                MathFn::Floor => libm::floor(vals[0]),
                MathFn::Ceil => libm::ceil(vals[0]),
                MathFn::Round => {
                    if vals[0].is_finite() {
                        libm::floor(vals[0] + 0.5)
                    } else {
                        f64::NAN
                    }
                }
                MathFn::Sqrt => {
                    if vals[0] >= 0.0 {
                        libm::sqrt(vals[0])
                    } else {
                        f64::NAN
                    }
                }
                MathFn::Log => {
                    if vals[0] > 0.0 {
                        libm::log(vals[0])
                    } else {
                        f64::NAN
                    }
                }
                MathFn::Exp => libm::exp(vals[0]),
                MathFn::Min => {
                    if vals[0].is_nan() || vals[1].is_nan() {
                        f64::NAN
                    } else if vals[0] <= vals[1] {
                        vals[0]
                    } else {
                        vals[1]
                    }
                }
                MathFn::Max => {
                    if vals[0].is_nan() || vals[1].is_nan() {
                        f64::NAN
                    } else if vals[0] >= vals[1] {
                        vals[0]
                    } else {
                        vals[1]
                    }
                }
                MathFn::Pow => libm::pow(vals[0], vals[1]),
                MathFn::Mod => {
                    if vals[1] == 0.0 || !vals[0].is_finite() || !vals[1].is_finite() {
                        f64::NAN
                    } else {
                        libm::fmod(vals[0], vals[1])
                    }
                }
                MathFn::Clamp => {
                    let (v, lo, hi) = (vals[0], vals[1], vals[2]);
                    if v.is_nan() || lo.is_nan() || hi.is_nan() || lo > hi {
                        f64::NAN
                    } else if v < lo {
                        lo
                    } else if v > hi {
                        hi
                    } else {
                        v
                    }
                }
            };
            let out = if out.is_finite() {
                canonical_f64(out)
            } else {
                f64::NAN
            };
            Ok(ScalarValue::Number(out))
        }
        FormulaExpr::Format(inner, fmt) => {
            let v = eval_expr(inner, cells, calcs, tables, loop_var, budget)?;
            Ok(ScalarValue::Str(format_number(v.as_number(), *fmt)))
        }
        FormulaExpr::Interp(parts) => {
            let mut out = String::new();
            for part in parts {
                let piece = match part {
                    InterpPart::Literal(s) => s.clone(),
                    InterpPart::Expr(e) => {
                        eval_expr(e, cells, calcs, tables, loop_var, budget)?.to_display()
                    }
                };
                if out.len().saturating_add(piece.len()) > MAX_INTERP_BYTES {
                    return Err(WireError::BudgetExceeded);
                }
                out.push_str(&piece);
            }
            Ok(ScalarValue::Str(out))
        }
        FormulaExpr::TableLookup {
            table,
            row_idx,
            col,
        } => {
            let tbl = tables
                .get(usize::from(*table))
                .ok_or(WireError::InvalidTag)?;
            if tbl.rows.is_empty() {
                return Ok(ScalarValue::Str(String::from("—")));
            }
            let raw = eval_expr(row_idx, cells, calcs, tables, loop_var, budget)?.as_number();
            let idx = if raw.is_nan() || raw < 0.0 {
                0usize
            } else {
                (libm::floor(raw) as usize).min(tbl.rows.len() - 1)
            };
            tbl.rows[idx]
                .get(usize::from(*col))
                .cloned()
                .ok_or(WireError::InvalidTag)
        }
        FormulaExpr::TableCount {
            table,
            col,
            op,
            rhs,
        } => {
            let tbl = tables
                .get(usize::from(*table))
                .ok_or(WireError::InvalidTag)?;
            let target = eval_expr(rhs, cells, calcs, tables, loop_var, budget)?;
            let mut count = 0u64;
            for row in &tbl.rows {
                spend(budget, 1)?;
                let cell = row.get(usize::from(*col)).ok_or(WireError::InvalidTag)?;
                if eval_binary(*op, cell.clone(), target.clone()).as_bool() {
                    count += 1;
                }
            }
            Ok(ScalarValue::Number(count as f64))
        }
    }
}

fn eval_binary(op: BinaryOp, a: ScalarValue, b: ScalarValue) -> ScalarValue {
    match op {
        BinaryOp::Eq => ScalarValue::Bool(a == b),
        BinaryOp::Ne => ScalarValue::Bool(a != b),
        BinaryOp::Add => {
            let r = a.as_number() + b.as_number();
            ScalarValue::Number(if r.is_finite() {
                canonical_f64(r)
            } else {
                f64::NAN
            })
        }
        BinaryOp::Sub => {
            let r = a.as_number() - b.as_number();
            ScalarValue::Number(if r.is_finite() {
                canonical_f64(r)
            } else {
                f64::NAN
            })
        }
        BinaryOp::Mul => {
            let r = a.as_number() * b.as_number();
            ScalarValue::Number(if r.is_finite() {
                canonical_f64(r)
            } else {
                f64::NAN
            })
        }
        BinaryOp::Div => {
            let den = b.as_number();
            if den == 0.0 || !den.is_finite() {
                ScalarValue::Number(f64::NAN)
            } else {
                let r = a.as_number() / den;
                ScalarValue::Number(if r.is_finite() {
                    canonical_f64(r)
                } else {
                    f64::NAN
                })
            }
        }
        BinaryOp::Lt => ScalarValue::Bool(a.as_number() < b.as_number()),
        BinaryOp::Le => ScalarValue::Bool(a.as_number() <= b.as_number()),
        BinaryOp::Gt => ScalarValue::Bool(a.as_number() > b.as_number()),
        BinaryOp::Ge => ScalarValue::Bool(a.as_number() >= b.as_number()),
        BinaryOp::And => ScalarValue::Bool(a.as_bool() && b.as_bool()),
        BinaryOp::Or => ScalarValue::Bool(a.as_bool() || b.as_bool()),
    }
}
