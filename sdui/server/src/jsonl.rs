//! Streaming flat JSONL → parserless binary `X3WD` compiler (`LLP 1210.000` D4.2,
//! `LLP 1219.000` D1, D4).
//!
//! Lowered line-by-line (< 1 ms/line):
//! - `init`, `cell`, `table`, `row`, `calc`, `series`, `node`, `patch`, `done`
//! - Fail-soft calc degradation during initial streaming: a malformed `calc` degrades that
//!   calc cell to literal `"—"` rather than aborting the widget stream.
//! - Actionable `JsonlDiagnostic { line, op, field, code, message, fix }` with 1-edit repair hints.
//! - Text-sink guardrail runs BEFORE `UNKNOWN_FIELD`: `href`, `src`, `class`, `d`, `points`,
//!   `component`, `serverAction`, and non-object string `"style"` always fail closed with
//!   `NON_TEXT_SINK` (`WireError::NonTextStringSink`).
//! - Semantic `"style": { surface?, tone?, emphasis?, padding?, gap?, align? }` lowers into
//!   a closed binary `SPT1` `StylePresetTable` (`<= 64` presets).
//! - Copy-on-write post-`done` `"patch"` op mutates existing `cells`/`calcs`/`nodes`, re-validates
//!   via `decode_x3wd` + `WidgetCellGraph::build()`, and emits a newly sealed `Skeleton` (`version += 1`).

use crate::diagnostics::{
    check_allowed_fields, check_forbidden_sinks, diag_to_wire_error, format_did_you_mean,
    json_to_expr, json_to_scalar, parse_and_intern_style, parse_num_fmt, replace_or_push_text_sink,
    require_str, suggest_closest, JsonlDiagnostic, CANONICAL_CELL_KINDS, CANONICAL_CHART_MARKS,
    CANONICAL_NODE_KINDS, CANONICAL_OPS,
};
use crate::diagram::{layout_diagram, DiagramEdge, DiagramKind, DiagramNode, DiagramSpec};
use crate::expr_parser::{parse_formula, parse_interp, ParseCtx};
use crate::math::compile_tex_to_wire;
use exact_engine_wire::DecodeBudget;
use exact_sdui_wire::{
    compute_skeleton_id, decode_x3wd, is_reserved_unrendered_kind_name,
    node_kind_from_rendered_name, try_encode_frame, AssignOp, CalcDef, CellDef, FormulaExpr, Frame,
    NodeAction, NodeAttr, NodeKind, Profile, ScalarValue, SeriesDef, StaticTable, StylePresetTable,
    WidgetCellGraph, WireError, WireNode, MAX_CALCS, MAX_CELLS, MAX_SERIES, MAX_TABLES,
    MAX_TABLE_ROWS_TOTAL,
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

const MAX_SANDBOXED_NODES: usize = 512;
const MAX_TABLE_COLS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct StreamFrame {
    pub bytes: Vec<u8>,
    pub degraded_calcs: usize,
}

#[derive(Clone)]
pub struct JsonlCompiler {
    id: String,
    title: String,
    cells: Vec<CellDef>,
    cell_index: BTreeMap<String, u16>,
    tables: Vec<StaticTable>,
    table_index: BTreeMap<String, u16>,
    calcs: Vec<CalcDef>,
    calc_index: BTreeMap<String, u16>,
    series: Vec<SeriesDef>,
    series_index: BTreeMap<String, u16>,
    nodes: Vec<WireNode>,
    node_index: BTreeMap<String, u16>,
    style_presets: StylePresetTable,
    degraded_calcs: usize,
    line_no: usize,
    version: u32,
    done: bool,
}

impl Default for JsonlCompiler {
    fn default() -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            cells: Vec::new(),
            cell_index: BTreeMap::new(),
            tables: Vec::new(),
            table_index: BTreeMap::new(),
            calcs: Vec::new(),
            calc_index: BTreeMap::new(),
            series: Vec::new(),
            series_index: BTreeMap::new(),
            nodes: Vec::new(),
            node_index: BTreeMap::new(),
            style_presets: StylePresetTable::new(),
            degraded_calcs: 0,
            line_no: 0,
            version: 1,
            done: false,
        }
    }
}

impl JsonlCompiler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn degraded_calcs(&self) -> usize {
        self.degraded_calcs
    }

    pub fn line_no(&self) -> usize {
        self.line_no
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    /// Feed one JSONL line and return either streamable binary `X3WD` frames or a coarse `WireError`.
    pub fn feed_line(&mut self, line: &str) -> Result<Vec<StreamFrame>, WireError> {
        self.feed_line_checked(line).map_err(diag_to_wire_error)
    }

    /// Feed one JSONL line with full structured `JsonlDiagnostic` reporting (`LLP 1219.000` D4).
    pub fn feed_line_checked(&mut self, line: &str) -> Result<Vec<StreamFrame>, JsonlDiagnostic> {
        self.line_no += 1;
        let line_no = self.line_no;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let v: Value = serde_json::from_str(trimmed).map_err(|e| {
            JsonlDiagnostic::new(
                line_no,
                "",
                "",
                "JSON_SYNTAX",
                format!("invalid JSON object: {e}"),
                Some("emit one valid JSON object per line".into()),
            )
        })?;
        let Some(obj) = v.as_object() else {
            return Err(JsonlDiagnostic::new(
                line_no,
                "",
                "",
                "JSON_SYNTAX",
                "JSONL line must be a JSON object",
                Some("wrap fields in { ... }".into()),
            ));
        };
        let Some(op) = obj.get("op").and_then(Value::as_str) else {
            return Err(JsonlDiagnostic::new(
                line_no,
                "",
                "op",
                "MISSING_FIELD",
                "missing required string field 'op'",
                Some(format!("use one of: {}", CANONICAL_OPS.join(", "))),
            ));
        };

        // Preserve backwards-compatible post-done no-op for non-patch ops, while allowing `"patch"` after `"done"`.
        if self.done && op != "patch" {
            return Ok(Vec::new());
        }

        if !CANONICAL_OPS.contains(&op) {
            return Err(JsonlDiagnostic::new(
                line_no,
                op,
                "op",
                "UNKNOWN_OP",
                format!("unknown op '{op}'"),
                format_did_you_mean(suggest_closest(op, CANONICAL_OPS.iter().copied())),
            ));
        }

        // Guardrail precedence: check NON_TEXT_SINK BEFORE UNKNOWN_FIELD!
        if op == "node" {
            check_forbidden_sinks(line_no, op, obj)?;
        }
        check_allowed_fields(line_no, op, obj)?;

        match op {
            "init" => {
                self.id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("w")
                    .to_owned();
                self.title = obj
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let bytes = try_encode_frame(
                    Profile::Sandboxed,
                    &Frame::Init {
                        id: self.id.clone(),
                        title: self.title.clone(),
                        envelope_digest: 0,
                    },
                )
                .map_err(|e| {
                    JsonlDiagnostic::new(
                        line_no,
                        op,
                        "title",
                        "BUDGET_EXCEEDED",
                        format!("init frame exceeded wire limits: {e:?}"),
                        Some("keep id <= 64 B and title <= 256 B UTF-8".into()),
                    )
                })?;
                Ok(vec![StreamFrame {
                    bytes,
                    degraded_calcs: self.degraded_calcs,
                }])
            }
            "cell" => {
                if self.cells.len() >= MAX_CELLS {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        op,
                        "id",
                        "BUDGET_EXCEEDED",
                        format!("cell count exceeds MAX_CELLS ({MAX_CELLS})"),
                        Some(format!("keep at most {MAX_CELLS} scalar cells")),
                    ));
                }
                let name = require_str(line_no, op, obj, "id")?;
                let kind = obj.get("kind").and_then(Value::as_str).unwrap_or("number");
                let init = match kind {
                    "number" => {
                        ScalarValue::Number(obj.get("value").and_then(Value::as_f64).unwrap_or(0.0))
                    }
                    "bool" | "boolean" => ScalarValue::Bool(
                        obj.get("value").and_then(Value::as_bool).unwrap_or(false),
                    ),
                    "string" => ScalarValue::Str(
                        obj.get("value")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                    ),
                    other => {
                        return Err(JsonlDiagnostic::new(
                            line_no,
                            op,
                            "kind",
                            "UNKNOWN_KIND",
                            format!("unknown cell kind '{other}'"),
                            format_did_you_mean(suggest_closest(
                                other,
                                CANONICAL_CELL_KINDS.iter().copied(),
                            )),
                        ));
                    }
                };
                let idx = self.cells.len() as u16;
                self.cells.push(CellDef {
                    name: name.to_owned(),
                    init,
                });
                self.cell_index.insert(name.to_owned(), idx);
                Ok(Vec::new())
            }
            "table" => {
                if self.tables.len() >= MAX_TABLES {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        op,
                        "id",
                        "BUDGET_EXCEEDED",
                        format!("table count exceeds MAX_TABLES ({MAX_TABLES})"),
                        Some(format!("keep at most {MAX_TABLES} static tables")),
                    ));
                }
                let name = require_str(line_no, op, obj, "id")?;
                let cols_val = obj.get("cols").and_then(Value::as_array).ok_or_else(|| {
                    JsonlDiagnostic::new(
                        line_no,
                        op,
                        "cols",
                        "MISSING_FIELD",
                        "table requires array field 'cols'",
                        Some("add \"cols\": [\"col1\", \"col2\"]".into()),
                    )
                })?;
                if cols_val.is_empty() || cols_val.len() > MAX_TABLE_COLS {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        op,
                        "cols",
                        "BUDGET_EXCEEDED",
                        format!("table 'cols' must have between 1 and {MAX_TABLE_COLS} columns"),
                        Some(format!("use 1..={MAX_TABLE_COLS} column names")),
                    ));
                }
                let cols: Vec<String> = cols_val
                    .iter()
                    .map(|c| {
                        c.as_str().map(str::to_owned).ok_or_else(|| {
                            JsonlDiagnostic::new(
                                line_no,
                                op,
                                "cols",
                                "KIND_MISMATCH",
                                "every column name in 'cols' must be a string",
                                None,
                            )
                        })
                    })
                    .collect::<Result<_, _>>()?;
                let idx = self.tables.len() as u16;
                self.tables.push(StaticTable {
                    name: name.to_owned(),
                    cols,
                    rows: Vec::new(),
                });
                self.table_index.insert(name.to_owned(), idx);
                Ok(Vec::new())
            }
            "row" => {
                let total_rows: usize = self.tables.iter().map(|t| t.rows.len()).sum();
                if total_rows >= MAX_TABLE_ROWS_TOTAL {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        op,
                        "table",
                        "BUDGET_EXCEEDED",
                        format!(
                            "total table rows exceed MAX_TABLE_ROWS_TOTAL ({MAX_TABLE_ROWS_TOTAL})"
                        ),
                        Some(format!(
                            "keep at most {MAX_TABLE_ROWS_TOTAL} rows across all tables"
                        )),
                    ));
                }
                let tbl_name = require_str(line_no, op, obj, "table")?;
                let Some(&tbl_idx) = self.table_index.get(tbl_name) else {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        op,
                        "table",
                        "UNKNOWN_REF",
                        format!("unknown table '{tbl_name}'"),
                        format_did_you_mean(suggest_closest(
                            tbl_name,
                            self.table_index.keys().map(String::as_str),
                        )),
                    ));
                };
                let vals = obj.get("vals").and_then(Value::as_array).ok_or_else(|| {
                    JsonlDiagnostic::new(
                        line_no,
                        op,
                        "vals",
                        "MISSING_FIELD",
                        "row requires array field 'vals'",
                        None,
                    )
                })?;
                let row: Vec<ScalarValue> = vals.iter().map(json_to_scalar).collect();
                let bytes = try_encode_frame(
                    Profile::Sandboxed,
                    &Frame::AppendRow {
                        table_idx: tbl_idx,
                        values: row.clone(),
                    },
                )
                .map_err(|e| {
                    JsonlDiagnostic::new(
                        line_no,
                        op,
                        "vals",
                        "BUDGET_EXCEEDED",
                        format!("row exceeded wire limits: {e:?}"),
                        Some("keep <= 16 values and each string <= 1,024 B UTF-8".into()),
                    )
                })?;
                self.tables[usize::from(tbl_idx)].rows.push(row);
                Ok(vec![StreamFrame {
                    bytes,
                    degraded_calcs: self.degraded_calcs,
                }])
            }
            "calc" => {
                if self.calcs.len() >= MAX_CALCS {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        op,
                        "id",
                        "BUDGET_EXCEEDED",
                        format!("calc count exceeds MAX_CALCS ({MAX_CALCS})"),
                        Some(format!("keep at most {MAX_CALCS} calc formulas")),
                    ));
                }
                let name = require_str(line_no, op, obj, "id")?;
                let expr_str = obj.get("expr").and_then(Value::as_str).unwrap_or("");
                let ctx = ParseCtx {
                    cells: &self.cell_index,
                    calcs: &self.calc_index,
                    tables: &self.tables,
                    loop_var: None,
                };
                // Fail-soft cell degradation (D4.2): a malformed calc degrades to "—"
                // instead of aborting the widget stream.
                let expr = match parse_formula(expr_str, &ctx) {
                    Ok(e) => e,
                    Err(_) => {
                        self.degraded_calcs += 1;
                        FormulaExpr::Lit(ScalarValue::Str(String::from("—")))
                    }
                };
                let idx = self.calcs.len() as u16;
                self.calcs.push(CalcDef {
                    name: name.to_owned(),
                    expr,
                });
                self.calc_index.insert(name.to_owned(), idx);
                Ok(Vec::new())
            }
            "series" => {
                if self.series.len() >= MAX_SERIES {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        op,
                        "id",
                        "BUDGET_EXCEEDED",
                        format!("series count exceeds MAX_SERIES ({MAX_SERIES})"),
                        Some(format!("keep at most {MAX_SERIES} series generators")),
                    ));
                }
                let name = require_str(line_no, op, obj, "id")?;
                let var = obj.get("var").and_then(Value::as_str).unwrap_or("i");
                let ctx = ParseCtx {
                    cells: &self.cell_index,
                    calcs: &self.calc_index,
                    tables: &self.tables,
                    loop_var: Some(var),
                };
                let from = json_to_expr(line_no, op, "from", obj.get("from"), &ctx)?;
                let to = json_to_expr(line_no, op, "to", obj.get("to"), &ctx)?;
                let max_raw = match obj.get("max") {
                    None => 60u64,
                    Some(v) => v.as_u64().ok_or_else(|| {
                        JsonlDiagnostic::new(
                            line_no,
                            op,
                            "max",
                            "TYPE_MISMATCH",
                            "series 'max' must be a positive integer",
                            Some("set \"max\" to an integer between 1 and 256".into()),
                        )
                    })?,
                };
                if max_raw == 0 || max_raw > exact_sdui_wire::MAX_SERIES_POINTS_PER as u64 {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        op,
                        "max",
                        "BUDGET_EXCEEDED",
                        format!(
                            "series 'max' must be between 1 and {}, got {max_raw}",
                            exact_sdui_wire::MAX_SERIES_POINTS_PER
                        ),
                        Some(format!(
                            "set \"max\" to an integer <= {}",
                            exact_sdui_wire::MAX_SERIES_POINTS_PER
                        )),
                    ));
                }
                let max_points = max_raw as u16;
                let x_expr = json_to_expr(line_no, op, "x", obj.get("x"), &ctx)?;
                let y_expr = json_to_expr(line_no, op, "y", obj.get("y"), &ctx)?;
                let idx = self.series.len() as u16;
                self.series.push(SeriesDef {
                    name: name.to_owned(),
                    from,
                    to,
                    max_points,
                    x_expr,
                    y_expr,
                });
                self.series_index.insert(name.to_owned(), idx);
                Ok(Vec::new())
            }
            "node" => {
                if self.nodes.len() >= MAX_SANDBOXED_NODES {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        op,
                        "id",
                        "BUDGET_EXCEEDED",
                        format!("node count exceeds sandboxed ceiling ({MAX_SANDBOXED_NODES})"),
                        Some(format!("keep at most {MAX_SANDBOXED_NODES} widget nodes")),
                    ));
                }
                let node = self.compile_node(line_no, obj)?;
                let bytes = try_encode_frame(Profile::Sandboxed, &Frame::AppendNode(node.clone()))
                    .map_err(|e| {
                        JsonlDiagnostic::new(
                            line_no,
                            op,
                            "",
                            "BUDGET_EXCEEDED",
                            format!("node exceeded wire limits: {e:?}"),
                            None,
                        )
                    })?;
                let node_id = obj.get("id").and_then(Value::as_str).unwrap_or("");
                let idx = self.nodes.len() as u16;
                if !node_id.is_empty() {
                    self.node_index.insert(node_id.to_owned(), idx);
                }
                self.nodes.push(node);
                Ok(vec![StreamFrame {
                    bytes,
                    degraded_calcs: self.degraded_calcs,
                }])
            }
            "patch" => self.apply_patch(line_no, obj),
            "done" => {
                if self.id.is_empty() {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        op,
                        "op",
                        "MISSING_INIT",
                        "cannot finalize widget before an 'init' op",
                        Some("emit {\"op\":\"init\",\"id\":\"...\",\"title\":\"...\"} before \"done\"".into()),
                    ));
                }
                let (skel_bytes, done_bytes) = self.seal_and_validate_skeleton(line_no, "done")?;
                // Latch `self.done = true` ONLY after decode_x3wd + WidgetCellGraph::build succeed (`P13`).
                self.done = true;
                Ok(vec![
                    StreamFrame {
                        bytes: skel_bytes,
                        degraded_calcs: self.degraded_calcs,
                    },
                    StreamFrame {
                        bytes: done_bytes,
                        degraded_calcs: self.degraded_calcs,
                    },
                ])
            }
            _ => unreachable!("op already validated against CANONICAL_OPS"),
        }
    }

    /// Convenience helper: compile an entire multi-line JSONL document into binary `X3WD` frames.
    pub fn compile_document(jsonl: &str) -> Result<(Vec<StreamFrame>, usize), WireError> {
        let mut compiler = Self::new();
        let mut frames = Vec::new();
        for line in jsonl.lines() {
            frames.extend(compiler.feed_line(line)?);
        }
        Ok((frames, compiler.degraded_calcs()))
    }

    fn seal_and_validate_skeleton(
        &self,
        line_no: usize,
        op: &'static str,
    ) -> Result<(Vec<u8>, Vec<u8>), JsonlDiagnostic> {
        WidgetCellGraph::build(
            self.cells.clone(),
            self.tables.clone(),
            self.calcs.clone(),
            self.series.clone(),
        )
        .map_err(|e| match e {
            WireError::CyclicFormula => JsonlDiagnostic::new(
                line_no,
                op,
                "calcs",
                "CYCLE_DETECTED",
                format!("{op} introduced a cyclic or forward calc dependency"),
                Some("ensure each calc only references earlier calcs or cells".into()),
            ),
            WireError::BudgetExceeded | WireError::NestedTableScan => JsonlDiagnostic::new(
                line_no,
                op,
                "",
                "BUDGET_EXCEEDED",
                format!("{op} exceeded widget cell graph budget: {e:?}"),
                None,
            ),
            other => JsonlDiagnostic::new(
                line_no,
                op,
                "",
                "GRAPH_INVALID",
                format!("{op} failed WidgetCellGraph validation: {other:?}"),
                None,
            ),
        })?;

        let style_ir = self.style_presets.encode();
        let provisional = Frame::Skeleton {
            skeleton_id: 0,
            version: self.version,
            cells: self.cells.clone(),
            tables: self.tables.clone(),
            calcs: self.calcs.clone(),
            series: self.series.clone(),
            nodes: self.nodes.clone(),
            style_ir: style_ir.clone(),
        };
        let map_enc = |e: WireError| {
            let code = match e {
                WireError::BudgetExceeded => "BUDGET_EXCEEDED",
                WireError::NonTextStringSink => "NON_TEXT_SINK",
                _ => "WIRE_ENCODE",
            };
            JsonlDiagnostic::new(
                line_no,
                op,
                "",
                code,
                format!("failed checked X3WD encoding: {e:?}"),
                None,
            )
        };
        let raw = try_encode_frame(Profile::Sandboxed, &provisional).map_err(map_enc)?;
        let skeleton_id = compute_skeleton_id(&raw);
        let sealed = Frame::Skeleton {
            skeleton_id,
            version: self.version,
            cells: self.cells.clone(),
            tables: self.tables.clone(),
            calcs: self.calcs.clone(),
            series: self.series.clone(),
            nodes: self.nodes.clone(),
            style_ir: style_ir.clone(),
        };
        let skel_bytes = try_encode_frame(Profile::Sandboxed, &sealed).map_err(map_enc)?;
        let done_bytes =
            try_encode_frame(Profile::Sandboxed, &Frame::Done { skeleton_id }).map_err(map_enc)?;
        let mut budget = DecodeBudget::sandboxed_widget().track();
        decode_x3wd(&skel_bytes, &mut budget).map_err(|e| {
            let code = match e {
                WireError::BudgetExceeded => "BUDGET_EXCEEDED",
                WireError::NonTextStringSink => "NON_TEXT_SINK",
                _ => "WIRE_DECODE",
            };
            JsonlDiagnostic::new(
                line_no,
                op,
                "",
                code,
                format!("sealed skeleton failed decode_x3wd: {e:?}"),
                None,
            )
        })?;
        StylePresetTable::decode(&style_ir).map_err(|e| {
            JsonlDiagnostic::new(
                line_no,
                op,
                "style",
                "UNKNOWN_STYLE",
                format!("sealed SPT1 style table invalid: {e:?}"),
                None,
            )
        })?;
        Ok((skel_bytes, done_bytes))
    }

    /// Copy-on-write compiler-only `"patch"` op (`LLP 1219.000` D4): stages all edits on a clone,
    /// validates via `decode_x3wd` + `WidgetCellGraph::build()`, and swaps atomically on success.
    fn apply_patch(
        &mut self,
        line_no: usize,
        obj: &Map<String, Value>,
    ) -> Result<Vec<StreamFrame>, JsonlDiagnostic> {
        let mut staged = self.clone();

        if let Some(cells_val) = obj.get("cells") {
            let Some(cells_map) = cells_val.as_object() else {
                return Err(JsonlDiagnostic::new(
                    line_no,
                    "patch",
                    "cells",
                    "KIND_MISMATCH",
                    "'cells' in patch must be an object mapping cell id -> new initial scalar",
                    None,
                ));
            };
            for (cell_id, val) in cells_map {
                let Some(&idx) = staged.cell_index.get(cell_id) else {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        "patch",
                        format!("cells.{cell_id}"),
                        "UNKNOWN_REF",
                        format!("unknown cell '{cell_id}' in patch"),
                        format_did_you_mean(suggest_closest(
                            cell_id,
                            staged.cell_index.keys().map(String::as_str),
                        )),
                    ));
                };
                let existing = &staged.cells[usize::from(idx)].init;
                let next_val = match existing {
                    ScalarValue::Number(_) => val.as_f64().map(ScalarValue::Number),
                    ScalarValue::Bool(_) => val.as_bool().map(ScalarValue::Bool),
                    ScalarValue::Str(_) => val.as_str().map(|s| ScalarValue::Str(s.to_owned())),
                };
                let Some(typed_val) = next_val else {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        "patch",
                        format!("cells.{cell_id}"),
                        "KIND_MISMATCH",
                        format!("patch cannot change scalar kind of cell '{cell_id}'"),
                        Some("preserve the original number/bool/string cell kind".into()),
                    ));
                };
                staged.cells[usize::from(idx)].init = typed_val;
            }
        }

        if let Some(calcs_val) = obj.get("calcs") {
            let Some(calcs_map) = calcs_val.as_object() else {
                return Err(JsonlDiagnostic::new(
                    line_no,
                    "patch",
                    "calcs",
                    "KIND_MISMATCH",
                    "'calcs' in patch must be an object mapping calc id -> formula expression",
                    None,
                ));
            };
            for (calc_id, val) in calcs_map {
                let Some(&idx) = staged.calc_index.get(calc_id) else {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        "patch",
                        format!("calcs.{calc_id}"),
                        "UNKNOWN_REF",
                        format!("unknown calc '{calc_id}' in patch"),
                        format_did_you_mean(suggest_closest(
                            calc_id,
                            staged.calc_index.keys().map(String::as_str),
                        )),
                    ));
                };
                let Some(expr_str) = val.as_str() else {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        "patch",
                        format!("calcs.{calc_id}"),
                        "KIND_MISMATCH",
                        format!("calc patch for '{calc_id}' must be a formula string"),
                        None,
                    ));
                };
                let ctx = ParseCtx {
                    cells: &staged.cell_index,
                    calcs: &staged.calc_index,
                    tables: &staged.tables,
                    loop_var: None,
                };
                let expr = parse_formula(expr_str, &ctx).map_err(|e| {
                    JsonlDiagnostic::new(
                        line_no,
                        "patch",
                        format!("calcs.{calc_id}"),
                        "UNKNOWN_REF",
                        format!("invalid formula for calc '{calc_id}': {e:?}"),
                        None,
                    )
                })?;
                staged.calcs[usize::from(idx)].expr = expr;
            }
        }

        if let Some(nodes_val) = obj.get("nodes") {
            let Some(nodes_map) = nodes_val.as_object() else {
                return Err(JsonlDiagnostic::new(
                    line_no,
                    "patch",
                    "nodes",
                    "KIND_MISMATCH",
                    "'nodes' in patch must be an object mapping node id -> node patch object",
                    None,
                ));
            };
            const PATCH_NODE_FIELDS: &[&str] = &[
                "text",
                "label",
                "placeholder",
                "when",
                "min",
                "max",
                "step",
                "style",
            ];
            for (node_id, patch_val) in nodes_map {
                let Some(&idx) = staged.node_index.get(node_id) else {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        "patch",
                        format!("nodes.{node_id}"),
                        "UNKNOWN_REF",
                        format!("unknown node '{node_id}' in patch"),
                        format_did_you_mean(suggest_closest(
                            node_id,
                            staged.node_index.keys().map(String::as_str),
                        )),
                    ));
                };
                let Some(patch_obj) = patch_val.as_object() else {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        "patch",
                        format!("nodes.{node_id}"),
                        "KIND_MISMATCH",
                        format!("node patch for '{node_id}' must be an object"),
                        None,
                    ));
                };
                check_forbidden_sinks(line_no, "patch", patch_obj)?;
                for key in patch_obj.keys() {
                    if !PATCH_NODE_FIELDS.contains(&key.as_str()) {
                        return Err(JsonlDiagnostic::new(
                            line_no,
                            "patch",
                            format!("nodes.{node_id}.{key}"),
                            "UNKNOWN_FIELD",
                            format!("unknown node patch field '{key}'"),
                            format_did_you_mean(suggest_closest(
                                key,
                                PATCH_NODE_FIELDS.iter().copied(),
                            )),
                        ));
                    }
                }
                let style_rule_opt = if let Some(style_val) = patch_obj.get("style") {
                    Some(parse_and_intern_style(
                        line_no,
                        "patch",
                        style_val,
                        &mut staged.style_presets,
                    )?)
                } else {
                    None
                };
                let ctx = ParseCtx {
                    cells: &staged.cell_index,
                    calcs: &staged.calc_index,
                    tables: &staged.tables,
                    loop_var: None,
                };
                let node = &mut staged.nodes[usize::from(idx)];
                if let Some(sr) = style_rule_opt {
                    node.style_rule = sr;
                }
                if let Some(text) = patch_obj.get("text").and_then(Value::as_str) {
                    let expr = parse_interp(text, &ctx).map_err(|_| {
                        JsonlDiagnostic::new(
                            line_no,
                            "patch",
                            format!("nodes.{node_id}.text"),
                            "UNKNOWN_REF",
                            "invalid interpolation expression in patched 'text'",
                            None,
                        )
                    })?;
                    replace_or_push_text_sink(&mut node.attrs, 0, expr);
                }
                if let Some(label) = patch_obj.get("label").and_then(Value::as_str) {
                    let expr = parse_interp(label, &ctx).map_err(|_| {
                        JsonlDiagnostic::new(
                            line_no,
                            "patch",
                            format!("nodes.{node_id}.label"),
                            "UNKNOWN_REF",
                            "invalid interpolation expression in patched 'label'",
                            None,
                        )
                    })?;
                    replace_or_push_text_sink(&mut node.attrs, 1, expr);
                }
                if let Some(ph) = patch_obj.get("placeholder").and_then(Value::as_str) {
                    replace_or_push_text_sink(
                        &mut node.attrs,
                        3,
                        FormulaExpr::Lit(ScalarValue::Str(ph.to_owned())),
                    );
                }
                if let Some(when_str) = patch_obj.get("when").and_then(Value::as_str) {
                    let expr = parse_formula(when_str, &ctx).map_err(|_| {
                        JsonlDiagnostic::new(
                            line_no,
                            "patch",
                            format!("nodes.{node_id}.when"),
                            "UNKNOWN_REF",
                            "invalid boolean expression in patched 'when'",
                            None,
                        )
                    })?;
                    node.attrs.retain(|a| !matches!(a, NodeAttr::Visibility(_)));
                    node.attrs.push(NodeAttr::Visibility(expr));
                }
                for (key, prop_tag) in [("min", 0u8), ("max", 1u8), ("step", 2u8)] {
                    if let Some(val) = patch_obj.get(key).and_then(Value::as_f64) {
                        node.attrs
                            .retain(|a| !matches!(a, NodeAttr::NumericProp { prop, .. } if *prop == prop_tag));
                        node.attrs.push(NodeAttr::NumericProp {
                            prop: prop_tag,
                            value: val,
                        });
                    }
                }
            }
        }

        staged.version = staged.version.saturating_add(1);
        staged.done = true;
        let (skel_bytes, done_bytes) = staged.seal_and_validate_skeleton(line_no, "patch")?;

        *self = staged;
        Ok(vec![
            StreamFrame {
                bytes: skel_bytes,
                degraded_calcs: self.degraded_calcs,
            },
            StreamFrame {
                bytes: done_bytes,
                degraded_calcs: self.degraded_calcs,
            },
        ])
    }

    fn compile_node(
        &mut self,
        line_no: usize,
        obj: &Map<String, Value>,
    ) -> Result<WireNode, JsonlDiagnostic> {
        let op = "node";
        let parent_str = obj.get("parent").and_then(Value::as_str).unwrap_or("root");
        let parent = if parent_str.is_empty() {
            u16::MAX
        } else if parent_str == "root" {
            self.node_index.get("root").copied().unwrap_or(u16::MAX)
        } else {
            *self.node_index.get(parent_str).ok_or_else(|| {
                JsonlDiagnostic::new(
                    line_no,
                    op,
                    "parent",
                    "CYCLIC_PARENT",
                    format!("unknown or undeclared parent node '{parent_str}'"),
                    format_did_you_mean(suggest_closest(
                        parent_str,
                        self.node_index.keys().map(String::as_str),
                    )),
                )
            })?
        };
        let kind_str = obj.get("kind").and_then(Value::as_str).ok_or_else(|| {
            JsonlDiagnostic::new(
                line_no,
                op,
                "kind",
                "MISSING_FIELD",
                "node requires string field 'kind'",
                Some("e.g. \"kind\": \"text\"".into()),
            )
        })?;
        let kind = if let Some(k) = node_kind_from_rendered_name(kind_str) {
            k
        } else if is_reserved_unrendered_kind_name(kind_str) {
            return Err(JsonlDiagnostic::new(
                line_no,
                op,
                "kind",
                "UNSUPPORTED_NODE_KIND",
                format!("node kind '{kind_str}' is reserved and not rendered across all hosts"),
                Some(
                    "use rendered kinds: column|row|card|grid|text|kpi|button|slider|switch|input|chart|math|diagram|preview-card"
                        .into(),
                ),
            ));
        } else {
            return Err(JsonlDiagnostic::new(
                line_no,
                op,
                "kind",
                "UNKNOWN_KIND",
                format!("unsupported node kind '{kind_str}'"),
                format_did_you_mean(suggest_closest(
                    kind_str,
                    CANONICAL_NODE_KINDS.iter().copied(),
                )),
            ));
        };

        let style_rule = if let Some(style_val) = obj.get("style") {
            parse_and_intern_style(line_no, op, style_val, &mut self.style_presets)?
        } else {
            0
        };

        let ctx = ParseCtx {
            cells: &self.cell_index,
            calcs: &self.calc_index,
            tables: &self.tables,
            loop_var: None,
        };
        let mut attrs = Vec::new();
        if let Some(text) = obj.get("text").and_then(Value::as_str) {
            let expr = parse_interp(text, &ctx).map_err(|e| {
                JsonlDiagnostic::new(
                    line_no,
                    op,
                    "text",
                    "UNKNOWN_REF",
                    format!("invalid interpolation in 'text': {e:?}"),
                    None,
                )
            })?;
            attrs.push(NodeAttr::TextSink { sink: 0, expr });
        }
        if let Some(label) = obj.get("label").and_then(Value::as_str) {
            let expr = parse_interp(label, &ctx).map_err(|e| {
                JsonlDiagnostic::new(
                    line_no,
                    op,
                    "label",
                    "UNKNOWN_REF",
                    format!("invalid interpolation in 'label': {e:?}"),
                    None,
                )
            })?;
            attrs.push(NodeAttr::TextSink { sink: 1, expr });
        }
        if let Some(ref_name) = obj.get("ref").and_then(Value::as_str) {
            let expr = if let Some(&c) = self.calc_index.get(ref_name) {
                FormulaExpr::Calc(c)
            } else if let Some(&c) = self.cell_index.get(ref_name) {
                FormulaExpr::Cell(c)
            } else {
                parse_formula(ref_name, &ctx).map_err(|_| {
                    let all_syms = self
                        .calc_index
                        .keys()
                        .chain(self.cell_index.keys())
                        .map(String::as_str);
                    JsonlDiagnostic::new(
                        line_no,
                        op,
                        "ref",
                        "UNKNOWN_REF",
                        format!("unknown cell or calc reference '{ref_name}'"),
                        format_did_you_mean(suggest_closest(ref_name, all_syms)),
                    )
                })?
            };
            let expr = if let Some(fmt_name) = obj.get("fmt").and_then(Value::as_str) {
                let fmt = parse_num_fmt(line_no, op, fmt_name)?;
                attrs.push(NodeAttr::FormatHint(fmt));
                FormulaExpr::Format(Box::new(expr), fmt)
            } else {
                expr
            };
            attrs.push(NodeAttr::TextSink { sink: 2, expr });
        } else if let Some(fmt_name) = obj.get("fmt").and_then(Value::as_str) {
            let fmt = parse_num_fmt(line_no, op, fmt_name)?;
            attrs.push(NodeAttr::FormatHint(fmt));
        }
        if let Some(ph) = obj.get("placeholder").and_then(Value::as_str) {
            attrs.push(NodeAttr::TextSink {
                sink: 3,
                expr: FormulaExpr::Lit(ScalarValue::Str(ph.to_owned())),
            });
        }
        if let Some(cell_name) = obj.get("cell").and_then(Value::as_str) {
            let &idx = self.cell_index.get(cell_name).ok_or_else(|| {
                JsonlDiagnostic::new(
                    line_no,
                    op,
                    "cell",
                    "UNKNOWN_REF",
                    format!("unknown cell '{cell_name}'"),
                    format_did_you_mean(suggest_closest(
                        cell_name,
                        self.cell_index.keys().map(String::as_str),
                    )),
                )
            })?;
            attrs.push(NodeAttr::BindingCell(idx));
        }
        for (key, prop_tag) in [
            ("min", 0u8),
            ("max", 1u8),
            ("step", 2u8),
            ("columns", 3u8),
            ("gap", 4u8),
        ] {
            if let Some(val) = obj.get(key).and_then(Value::as_f64) {
                attrs.push(NodeAttr::NumericProp {
                    prop: prop_tag,
                    value: val,
                });
            } else if key == "gap" {
                if let Some(tok) = obj.get(key).and_then(Value::as_str) {
                    if let Some(ord) = exact_sdui_wire::StylePreset::spacing_from_name(tok) {
                        const GAP_PX: [f64; 6] = [0.0, 4.0, 8.0, 12.0, 16.0, 24.0];
                        if let Some(&px) = GAP_PX.get(usize::from(ord)) {
                            attrs.push(NodeAttr::NumericProp {
                                prop: prop_tag,
                                value: px,
                            });
                        }
                    }
                }
            }
        }
        if let Some(series_name) = obj.get("series").and_then(Value::as_str) {
            let &series_idx = self.series_index.get(series_name).ok_or_else(|| {
                JsonlDiagnostic::new(
                    line_no,
                    op,
                    "series",
                    "UNKNOWN_REF",
                    format!("unknown series '{series_name}'"),
                    format_did_you_mean(suggest_closest(
                        series_name,
                        self.series_index.keys().map(String::as_str),
                    )),
                )
            })?;
            let mark_str = obj.get("mark").and_then(Value::as_str).unwrap_or("line");
            let mark = match mark_str {
                "line" => 0,
                "bar" => 1,
                "area" => 2,
                "scatter" => 3,
                "pie" => 4,
                "sparkline" => 5,
                other => {
                    return Err(JsonlDiagnostic::new(
                        line_no,
                        op,
                        "mark",
                        "UNKNOWN_KIND",
                        format!("unknown chart mark '{other}'"),
                        format_did_you_mean(suggest_closest(
                            other,
                            CANONICAL_CHART_MARKS.iter().copied(),
                        )),
                    ));
                }
            };
            attrs.push(NodeAttr::ChartSpec { mark, series_idx });
        }
        if kind == NodeKind::Math {
            if let Some(tex) = obj.get("tex").and_then(Value::as_str) {
                let bytes = compile_tex_to_wire(tex).map_err(|_| {
                    JsonlDiagnostic::new(
                        line_no,
                        op,
                        "tex",
                        "BUDGET_EXCEEDED",
                        "TeX math input exceeded budget or failed parse",
                        None,
                    )
                })?;
                attrs.push(NodeAttr::MathAst(bytes));
            }
        }
        if kind == NodeKind::Diagram {
            if let Some(dk) = obj.get("diagramKind").and_then(Value::as_str) {
                let dkind = DiagramKind::from_name(dk).ok_or_else(|| {
                    JsonlDiagnostic::new(
                        line_no,
                        op,
                        "diagramKind",
                        "UNKNOWN_KIND",
                        format!("unknown diagramKind '{dk}'"),
                        Some("use flowchart, sequence, or state".into()),
                    )
                })?;
                let dnodes = obj
                    .get("nodes")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        JsonlDiagnostic::new(
                            line_no,
                            op,
                            "nodes",
                            "MISSING_FIELD",
                            "diagram requires 'nodes' array",
                            None,
                        )
                    })?
                    .iter()
                    .map(|item| {
                        if let Some(s) = item.as_str() {
                            return Ok(DiagramNode {
                                id: s.to_owned(),
                                label: s.to_owned(),
                            });
                        }
                        let id = item
                            .get("id")
                            .and_then(Value::as_str)
                            .ok_or_else(|| {
                                JsonlDiagnostic::new(
                                    line_no,
                                    op,
                                    "nodes.id",
                                    "MISSING_FIELD",
                                    "diagram node must be string id or {\"id\",\"label\"?}",
                                    None,
                                )
                            })?
                            .to_owned();
                        let label = item
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or(&id)
                            .to_owned();
                        Ok(DiagramNode { id, label })
                    })
                    .collect::<Result<Vec<_>, JsonlDiagnostic>>()?;
                let dedges = obj
                    .get("edges")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .map(|item| {
                                if let Some(pair) = item.as_array() {
                                    let from = pair
                                        .first()
                                        .and_then(Value::as_str)
                                        .ok_or_else(|| {
                                            JsonlDiagnostic::new(
                                                line_no,
                                                op,
                                                "edges.from",
                                                "MISSING_FIELD",
                                                "diagram edge tuple requires [from, to, label?]",
                                                None,
                                            )
                                        })?
                                        .to_owned();
                                    let to = pair
                                        .get(1)
                                        .and_then(Value::as_str)
                                        .ok_or_else(|| {
                                            JsonlDiagnostic::new(
                                                line_no,
                                                op,
                                                "edges.to",
                                                "MISSING_FIELD",
                                                "diagram edge tuple requires [from, to, label?]",
                                                None,
                                            )
                                        })?
                                        .to_owned();
                                    let label =
                                        pair.get(2).and_then(Value::as_str).map(ToOwned::to_owned);
                                    return Ok(DiagramEdge { from, to, label });
                                }
                                let from = item
                                    .get("from")
                                    .and_then(Value::as_str)
                                    .ok_or_else(|| {
                                        JsonlDiagnostic::new(
                                            line_no,
                                            op,
                                            "edges.from",
                                            "MISSING_FIELD",
                                            "diagram edge missing 'from'",
                                            None,
                                        )
                                    })?
                                    .to_owned();
                                let to = item
                                    .get("to")
                                    .and_then(Value::as_str)
                                    .ok_or_else(|| {
                                        JsonlDiagnostic::new(
                                            line_no,
                                            op,
                                            "edges.to",
                                            "MISSING_FIELD",
                                            "diagram edge missing 'to'",
                                            None,
                                        )
                                    })?
                                    .to_owned();
                                let label = item
                                    .get("label")
                                    .and_then(Value::as_str)
                                    .map(ToOwned::to_owned);
                                Ok(DiagramEdge { from, to, label })
                            })
                            .collect::<Result<Vec<_>, JsonlDiagnostic>>()
                    })
                    .transpose()?
                    .unwrap_or_default();
                let lowered = layout_diagram(&DiagramSpec {
                    kind: dkind,
                    nodes: dnodes,
                    edges: dedges,
                })
                .map_err(|_| {
                    JsonlDiagnostic::new(
                        line_no,
                        op,
                        "diagramKind",
                        "BUDGET_EXCEEDED",
                        "diagram exceeded node/edge layout bounds",
                        None,
                    )
                })?;
                let label_bytes = lowered.encode_labels_wire().map_err(|_| {
                    JsonlDiagnostic::new(
                        line_no,
                        op,
                        "diagramKind",
                        "BUDGET_EXCEEDED",
                        "diagram labels exceeded wire bounds",
                        None,
                    )
                })?;
                attrs.push(NodeAttr::VectorScene(lowered.wire));
                attrs.push(NodeAttr::DiagramSpec(label_bytes));
            }
        }
        if let Some(tbl_name) = obj.get("table").and_then(Value::as_str) {
            let &idx = self.table_index.get(tbl_name).ok_or_else(|| {
                JsonlDiagnostic::new(
                    line_no,
                    op,
                    "table",
                    "UNKNOWN_REF",
                    format!("unknown table '{tbl_name}'"),
                    format_did_you_mean(suggest_closest(
                        tbl_name,
                        self.table_index.keys().map(String::as_str),
                    )),
                )
            })?;
            attrs.push(NodeAttr::EachTable(idx));
        }
        if let Some(when_str) = obj.get("when").and_then(Value::as_str) {
            let expr = parse_formula(when_str, &ctx).map_err(|e| {
                JsonlDiagnostic::new(
                    line_no,
                    op,
                    "when",
                    "UNKNOWN_REF",
                    format!("invalid visibility formula in 'when': {e:?}"),
                    None,
                )
            })?;
            attrs.push(NodeAttr::Visibility(expr));
        }
        let action = if let Some(press) = obj.get("onPress").and_then(Value::as_object) {
            let mut assignments = Vec::new();
            if let Some(set_obj) = press.get("set").and_then(Value::as_object) {
                for (target, rhs_val) in set_obj {
                    let &target_cell = self.cell_index.get(target).ok_or_else(|| {
                        JsonlDiagnostic::new(
                            line_no,
                            op,
                            format!("onPress.set.{target}"),
                            "UNKNOWN_REF",
                            format!("unknown target cell '{target}' in onPress.set"),
                            format_did_you_mean(suggest_closest(
                                target,
                                self.cell_index.keys().map(String::as_str),
                            )),
                        )
                    })?;
                    let expr = json_to_expr(line_no, op, "onPress.set", Some(rhs_val), &ctx)?;
                    assignments.push(AssignOp { target_cell, expr });
                }
            }
            let emit = if let Some(emit_obj) = press.get("emit").and_then(Value::as_object) {
                let action_name = emit_obj
                    .get("action")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        JsonlDiagnostic::new(
                            line_no,
                            op,
                            "onPress.emit.action",
                            "MISSING_FIELD",
                            "onPress.emit requires string field 'action'",
                            None,
                        )
                    })?
                    .to_owned();
                let mut fields = Vec::new();
                if let Some(payload) = emit_obj.get("payload").and_then(Value::as_object) {
                    for (k, fv) in payload {
                        let expr =
                            json_to_expr(line_no, op, "onPress.emit.payload", Some(fv), &ctx)?;
                        fields.push((k.clone(), expr));
                    }
                }
                Some((action_name, fields))
            } else {
                None
            };
            NodeAction::Local { assignments, emit }
        } else {
            NodeAction::None
        };
        Ok(WireNode {
            parent,
            kind,
            template_id: u32::from(kind as u8),
            style_rule,
            attrs,
            action,
        })
    }
}
