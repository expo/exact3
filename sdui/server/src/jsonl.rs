//! Streaming flat JSONL → parserless binary `X3WD` compiler (`LLP 1210.000` D4.2, S2).
//!
//! Lowered line-by-line (< 1 ms/line):
//! - `init`, `cell`, `table`, `row`, `calc`, `series`, `node`, `done`
//! - Fail-soft calc degradation: a single malformed `calc` line degrades that calc cell
//!   to literal `"—"` rather than aborting the widget stream.
//! - Text-sink guardrail: binding a string expression to non-text attributes (`href`, `src`,
//!   `style`, `id`, `class`, `d`, `points`, `kind`) fails closed with `WireError::NonTextStringSink`.
//! - Seals the complete structure into a deterministic content-addressed `skeleton_id` at `done`.

use crate::diagram::{layout_diagram, DiagramEdge, DiagramKind, DiagramNode, DiagramSpec};
use crate::expr_parser::{parse_formula, parse_interp, ParseCtx};
use crate::math::compile_tex_to_wire;
use exact_sdui_wire::{
    compute_skeleton_id, encode_frame, AssignOp, CalcDef, CellDef, FormulaExpr, Frame, NodeAction,
    NodeAttr, NodeKind, NumFmt, Profile, ScalarValue, SeriesDef, StaticTable, WireError, WireNode,
};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct StreamFrame {
    pub bytes: Vec<u8>,
    pub degraded_calcs: usize,
}

#[derive(Default)]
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
    degraded_calcs: usize,
    done: bool,
}

impl JsonlCompiler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn degraded_calcs(&self) -> usize {
        self.degraded_calcs
    }

    /// Feed one JSONL line and receive any immediately streamable binary `X3WD` frames.
    pub fn feed_line(&mut self, line: &str) -> Result<Vec<StreamFrame>, WireError> {
        let trimmed = line.trim();
        if trimmed.is_empty() || self.done {
            return Ok(Vec::new());
        }
        let v: Value = serde_json::from_str(trimmed).map_err(|_| WireError::InvalidTag)?;
        let op = v
            .get("op")
            .and_then(Value::as_str)
            .ok_or(WireError::InvalidTag)?;
        match op {
            "init" => {
                self.id = v
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("w")
                    .to_owned();
                self.title = v
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let bytes = encode_frame(
                    Profile::Sandboxed,
                    &Frame::Init {
                        id: self.id.clone(),
                        title: self.title.clone(),
                        envelope_digest: 0,
                    },
                );
                Ok(vec![StreamFrame {
                    bytes,
                    degraded_calcs: self.degraded_calcs,
                }])
            }
            "cell" => {
                let name = v
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or(WireError::InvalidTag)?;
                let kind = v.get("kind").and_then(Value::as_str).unwrap_or("number");
                let init = match kind {
                    "number" => {
                        ScalarValue::Number(v.get("value").and_then(Value::as_f64).unwrap_or(0.0))
                    }
                    "bool" | "boolean" => {
                        ScalarValue::Bool(v.get("value").and_then(Value::as_bool).unwrap_or(false))
                    }
                    "string" => ScalarValue::Str(
                        v.get("value")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                    ),
                    _ => return Err(WireError::InvalidTag),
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
                let name = v
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or(WireError::InvalidTag)?;
                let cols: Vec<String> = v
                    .get("cols")
                    .and_then(Value::as_array)
                    .ok_or(WireError::InvalidTag)?
                    .iter()
                    .map(|c| c.as_str().map(str::to_owned).ok_or(WireError::InvalidTag))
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
                let tbl_name = v
                    .get("table")
                    .and_then(Value::as_str)
                    .ok_or(WireError::InvalidTag)?;
                let &tbl_idx = self
                    .table_index
                    .get(tbl_name)
                    .ok_or(WireError::InvalidTag)?;
                let vals = v
                    .get("vals")
                    .and_then(Value::as_array)
                    .ok_or(WireError::InvalidTag)?;
                let row: Vec<ScalarValue> = vals.iter().map(json_to_scalar).collect();
                self.tables[usize::from(tbl_idx)].rows.push(row.clone());
                let bytes = encode_frame(
                    Profile::Sandboxed,
                    &Frame::AppendRow {
                        table_idx: tbl_idx,
                        values: row,
                    },
                );
                Ok(vec![StreamFrame {
                    bytes,
                    degraded_calcs: self.degraded_calcs,
                }])
            }
            "calc" => {
                let name = v
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or(WireError::InvalidTag)?;
                let expr_str = v.get("expr").and_then(Value::as_str).unwrap_or("");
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
                let name = v
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or(WireError::InvalidTag)?;
                let var = v.get("var").and_then(Value::as_str).unwrap_or("i");
                let ctx = ParseCtx {
                    cells: &self.cell_index,
                    calcs: &self.calc_index,
                    tables: &self.tables,
                    loop_var: Some(var),
                };
                let from = json_to_expr(v.get("from"), &ctx)?;
                let to = json_to_expr(v.get("to"), &ctx)?;
                let max_points = v.get("max").and_then(Value::as_u64).unwrap_or(60) as u16;
                let x_expr = json_to_expr(v.get("x"), &ctx)?;
                let y_expr = json_to_expr(v.get("y"), &ctx)?;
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
                let node = self.compile_node(&v)?;
                let node_id = v.get("id").and_then(Value::as_str).unwrap_or("");
                let idx = self.nodes.len() as u16;
                if !node_id.is_empty() {
                    self.node_index.insert(node_id.to_owned(), idx);
                }
                self.nodes.push(node.clone());
                let bytes = encode_frame(Profile::Sandboxed, &Frame::AppendNode(node));
                Ok(vec![StreamFrame {
                    bytes,
                    degraded_calcs: self.degraded_calcs,
                }])
            }
            "done" => {
                self.done = true;
                let skeleton_frame = Frame::Skeleton {
                    skeleton_id: 0,
                    version: 1,
                    cells: self.cells.clone(),
                    tables: self.tables.clone(),
                    calcs: self.calcs.clone(),
                    series: self.series.clone(),
                    nodes: self.nodes.clone(),
                    style_ir: Vec::new(),
                };
                let raw = encode_frame(Profile::Sandboxed, &skeleton_frame);
                let skeleton_id = compute_skeleton_id(&raw);
                let sealed = Frame::Skeleton {
                    skeleton_id,
                    version: 1,
                    cells: self.cells.clone(),
                    tables: self.tables.clone(),
                    calcs: self.calcs.clone(),
                    series: self.series.clone(),
                    nodes: self.nodes.clone(),
                    style_ir: Vec::new(),
                };
                let skel_bytes = encode_frame(Profile::Sandboxed, &sealed);
                let done_bytes = encode_frame(Profile::Sandboxed, &Frame::Done { skeleton_id });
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
            _ => Err(WireError::InvalidTag),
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

    fn compile_node(&self, v: &Value) -> Result<WireNode, WireError> {
        // Enforce text-sink guardrail: reject forbidden non-text string attributes.
        for bad in [
            "href",
            "src",
            "style",
            "class",
            "d",
            "points",
            "component",
            "serverAction",
        ] {
            if v.get(bad).is_some() {
                return Err(WireError::NonTextStringSink);
            }
        }
        let parent_str = v.get("parent").and_then(Value::as_str).unwrap_or("root");
        let parent = if parent_str == "root" || parent_str.is_empty() {
            u16::MAX
        } else {
            *self
                .node_index
                .get(parent_str)
                .ok_or(WireError::CyclicParent)?
        };
        let kind_str = v
            .get("kind")
            .and_then(Value::as_str)
            .ok_or(WireError::UnsupportedNodeKind)?;
        let kind = match kind_str {
            "column" => NodeKind::Column,
            "row" => NodeKind::Row,
            "card" => NodeKind::Card,
            "grid" => NodeKind::Grid,
            "text" => NodeKind::Text,
            "kpi" => NodeKind::Kpi,
            "button" => NodeKind::Button,
            "slider" => NodeKind::Slider,
            "switch" => NodeKind::Switch,
            "input" => NodeKind::Input,
            "select" => NodeKind::Select,
            "tabs" => NodeKind::Tabs,
            "table" | "data-table" => NodeKind::TableView,
            "each" => NodeKind::Each,
            "chart" => NodeKind::Chart,
            "math" => NodeKind::Math,
            "diagram" => NodeKind::Diagram,
            "preview-card" => NodeKind::PreviewCard,
            _ => return Err(WireError::UnsupportedNodeKind),
        };
        let ctx = ParseCtx {
            cells: &self.cell_index,
            calcs: &self.calc_index,
            tables: &self.tables,
            loop_var: None,
        };
        let mut attrs = Vec::new();
        if let Some(text) = v.get("text").and_then(Value::as_str) {
            let expr = parse_interp(text, &ctx).map_err(|_| WireError::InvalidTag)?;
            attrs.push(NodeAttr::TextSink { sink: 0, expr });
        }
        if let Some(label) = v.get("label").and_then(Value::as_str) {
            let expr = parse_interp(label, &ctx).map_err(|_| WireError::InvalidTag)?;
            attrs.push(NodeAttr::TextSink { sink: 1, expr });
        }
        if let Some(ref_name) = v.get("ref").and_then(Value::as_str) {
            let expr = if let Some(&c) = self.calc_index.get(ref_name) {
                FormulaExpr::Calc(c)
            } else if let Some(&c) = self.cell_index.get(ref_name) {
                FormulaExpr::Cell(c)
            } else {
                parse_formula(ref_name, &ctx).map_err(|_| WireError::InvalidTag)?
            };
            let expr = if let Some(fmt_name) = v.get("fmt").and_then(Value::as_str) {
                let fmt = NumFmt::from_name(fmt_name).ok_or(WireError::InvalidTag)?;
                attrs.push(NodeAttr::FormatHint(fmt));
                FormulaExpr::Format(Box::new(expr), fmt)
            } else {
                expr
            };
            attrs.push(NodeAttr::TextSink { sink: 2, expr });
        } else if let Some(fmt_name) = v.get("fmt").and_then(Value::as_str) {
            let fmt = NumFmt::from_name(fmt_name).ok_or(WireError::InvalidTag)?;
            attrs.push(NodeAttr::FormatHint(fmt));
        }
        if let Some(ph) = v.get("placeholder").and_then(Value::as_str) {
            attrs.push(NodeAttr::TextSink {
                sink: 3,
                expr: FormulaExpr::Lit(ScalarValue::Str(ph.to_owned())),
            });
        }
        if let Some(cell_name) = v.get("cell").and_then(Value::as_str) {
            let &idx = self
                .cell_index
                .get(cell_name)
                .ok_or(WireError::InvalidTag)?;
            attrs.push(NodeAttr::BindingCell(idx));
        }
        for (key, prop_tag) in [
            ("min", 0u8),
            ("max", 1u8),
            ("step", 2u8),
            ("columns", 3u8),
            ("gap", 4u8),
        ] {
            if let Some(val) = v.get(key).and_then(Value::as_f64) {
                attrs.push(NodeAttr::NumericProp {
                    prop: prop_tag,
                    value: val,
                });
            }
        }
        if let Some(series_name) = v.get("series").and_then(Value::as_str) {
            let &series_idx = self
                .series_index
                .get(series_name)
                .ok_or(WireError::InvalidTag)?;
            let mark = match v.get("mark").and_then(Value::as_str).unwrap_or("line") {
                "line" => 0,
                "bar" => 1,
                "area" => 2,
                "scatter" => 3,
                "pie" => 4,
                "sparkline" => 5,
                _ => return Err(WireError::InvalidTag),
            };
            attrs.push(NodeAttr::ChartSpec { mark, series_idx });
        }
        if kind == NodeKind::Math {
            if let Some(tex) = v.get("tex").and_then(Value::as_str) {
                let bytes = compile_tex_to_wire(tex).map_err(|_| WireError::BudgetExceeded)?;
                attrs.push(NodeAttr::MathAst(bytes));
            }
        }
        if kind == NodeKind::Diagram {
            if let Some(dk) = v.get("diagramKind").and_then(Value::as_str) {
                let dkind = DiagramKind::from_name(dk).ok_or(WireError::InvalidTag)?;
                let dnodes = v
                    .get("nodes")
                    .and_then(Value::as_array)
                    .ok_or(WireError::InvalidTag)?
                    .iter()
                    .map(|item| {
                        let id = item
                            .get("id")
                            .and_then(Value::as_str)
                            .ok_or(WireError::InvalidTag)?
                            .to_owned();
                        let label = item
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or(&id)
                            .to_owned();
                        Ok(DiagramNode { id, label })
                    })
                    .collect::<Result<Vec<_>, WireError>>()?;
                let dedges = v
                    .get("edges")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .map(|item| {
                                let from = item
                                    .get("from")
                                    .and_then(Value::as_str)
                                    .ok_or(WireError::InvalidTag)?
                                    .to_owned();
                                let to = item
                                    .get("to")
                                    .and_then(Value::as_str)
                                    .ok_or(WireError::InvalidTag)?
                                    .to_owned();
                                let label = item
                                    .get("label")
                                    .and_then(Value::as_str)
                                    .map(ToOwned::to_owned);
                                Ok(DiagramEdge { from, to, label })
                            })
                            .collect::<Result<Vec<_>, WireError>>()
                    })
                    .transpose()?
                    .unwrap_or_default();
                let lowered = layout_diagram(&DiagramSpec {
                    kind: dkind,
                    nodes: dnodes,
                    edges: dedges,
                })
                .map_err(|_| WireError::BudgetExceeded)?;
                attrs.push(NodeAttr::VectorScene(lowered.wire));
            }
        }
        if let Some(tbl_name) = v.get("table").and_then(Value::as_str) {
            let &idx = self
                .table_index
                .get(tbl_name)
                .ok_or(WireError::InvalidTag)?;
            attrs.push(NodeAttr::EachTable(idx));
        }
        if let Some(when_str) = v.get("when").and_then(Value::as_str) {
            let expr = parse_formula(when_str, &ctx).map_err(|_| WireError::InvalidTag)?;
            attrs.push(NodeAttr::Visibility(expr));
        }
        let action = if let Some(press) = v.get("onPress").and_then(Value::as_object) {
            let mut assignments = Vec::new();
            if let Some(set_obj) = press.get("set").and_then(Value::as_object) {
                for (target, rhs_val) in set_obj {
                    let &target_cell = self.cell_index.get(target).ok_or(WireError::InvalidTag)?;
                    let expr = json_to_expr(Some(rhs_val), &ctx)?;
                    assignments.push(AssignOp { target_cell, expr });
                }
            }
            let emit = if let Some(emit_obj) = press.get("emit").and_then(Value::as_object) {
                let action_name = emit_obj
                    .get("action")
                    .and_then(Value::as_str)
                    .ok_or(WireError::InvalidTag)?
                    .to_owned();
                let mut fields = Vec::new();
                if let Some(payload) = emit_obj.get("payload").and_then(Value::as_object) {
                    for (k, fv) in payload {
                        let expr = json_to_expr(Some(fv), &ctx)?;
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
            style_rule: 0,
            attrs,
            action,
        })
    }
}

fn json_to_scalar(v: &Value) -> ScalarValue {
    if let Some(n) = v.as_f64() {
        ScalarValue::Number(n)
    } else if let Some(b) = v.as_bool() {
        ScalarValue::Bool(b)
    } else if let Some(s) = v.as_str() {
        ScalarValue::Str(s.to_owned())
    } else {
        ScalarValue::Str(String::new())
    }
}

fn json_to_expr(v: Option<&Value>, ctx: &ParseCtx<'_>) -> Result<FormulaExpr, WireError> {
    let Some(v) = v else {
        return Err(WireError::InvalidTag);
    };
    if let Some(n) = v.as_f64() {
        Ok(FormulaExpr::Lit(ScalarValue::Number(n)))
    } else if let Some(b) = v.as_bool() {
        Ok(FormulaExpr::Lit(ScalarValue::Bool(b)))
    } else if let Some(s) = v.as_str() {
        parse_formula(s, ctx).map_err(|_| WireError::InvalidTag)
    } else {
        Err(WireError::InvalidTag)
    }
}
