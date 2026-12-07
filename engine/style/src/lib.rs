//! The kernel chooses the value and inheritance source; the compiler supplies its range.
use exact_core_engine::{CoreEngine, DataPath};
use exact_engine_api::Node;
use exact_engine_interim::{Answering, Interim};
use exact_kernel::{PropId, RowValue, StyleId};
use exact_plan::Plan;
use exact_runner::{agent, Runner};
use exact_style_api::*;
use serde_json::Value as Json;
#[cfg(test)]
mod core_tests;
mod omitted;
mod selection;
mod table;
pub use table::SelectionTable;

/// Validate from the schema, before looking for a target.
pub fn style_property(property: &str) -> Result<StyleId, String> {
    StyleId::ALL
        .into_iter()
        .find(|p| p.name() == property)
        .ok_or_else(|| {
            if PropId::ALL.into_iter().any(|p| {
                p.name()
                    .replace(['_', '-'], "")
                    .eq_ignore_ascii_case(&property.replace(['_', '-'], ""))
            }) {
                return format!(
                    "`{property}` is a property, not a style; choose a schema style property"
                );
            }
            let mut near: Vec<_> = StyleId::ALL
                .into_iter()
                .map(|p| (distance(property, p.name()), p.name()))
                .collect();
            near.sort();
            format!(
                "no schema style property `{property}`; near names: {}",
                near.iter()
                    .take(3)
                    .map(|(_, n)| *n)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}
fn distance(a: &str, b: &str) -> usize {
    let mut prev: Vec<_> = (0..=b.len()).collect();
    for (i, x) in a.bytes().enumerate() {
        let mut next = vec![i + 1];
        for (j, y) in b.bytes().enumerate() {
            next.push(
                (next[j] + 1)
                    .min(prev[j + 1] + 1)
                    .min(prev[j] + usize::from(x != y)),
            );
        }
        prev = next;
    }
    prev[b.len()]
}
pub trait StyleRead {
    fn style_trace(&mut self, node: Node, property: &str) -> Result<StyleTrace, String>;
    fn style_trace_from(
        &mut self,
        node: Node,
        property: &str,
        bytes: &[u8],
    ) -> Result<StyleTrace, String>;
}
impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32> StyleRead
    for CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    fn style_trace(&mut self, node: Node, property: &str) -> Result<StyleTrace, String> {
        let bytes = self.read_development(|_, app| {
            let (source_plan, map) = contract::compile_path_mapped(&app.join("app.contract"))
                .map_err(|e| e.to_string())?;
            map.selection_table(&source_plan.encode(), app)
        })?;
        self.read_style_snapshot(node, |runner, plan, mapped, back| {
            let table = SelectionTable::read(&bytes, &plan.encode())
                .map_err(|e| format!("{e}; reopen before reading origins"))?;
            let mut trace = read_trace(runner, plan, mapped, property, &table)?;
            remap_trace_nodes(&mut trace, back);
            Ok(trace)
        })
    }

    fn style_trace_from(
        &mut self,
        node: Node,
        property: &str,
        bytes: &[u8],
    ) -> Result<StyleTrace, String> {
        self.read_style_snapshot(node, |runner, plan, mapped, back| {
            let table = SelectionTable::read(bytes, &plan.encode())?;
            let mut trace = read_trace(runner, plan, mapped, property, &table)?;
            remap_trace_nodes(&mut trace, back);
            Ok(trace)
        })
    }
}

fn remap_trace_nodes(trace: &mut [StyleValue], back: &dyn Fn(Node) -> Node) {
    for value in trace {
        value.node = back(value.node);
        remap_origin_nodes(&mut value.origin, back);
    }
}

fn remap_origin_nodes(origin: &mut StyleOrigin, back: &dyn Fn(Node) -> Node) {
    match origin {
        StyleOrigin::Inherited { node, .. } => *node = back(*node),
        StyleOrigin::Omitted { default, .. } => remap_origin_nodes(default, back),
        StyleOrigin::Token { binding, .. } => remap_origin_nodes(binding, back),
        _ => {}
    }
}

impl<S: Answering> StyleRead for Interim<S> {
    fn style_trace(&mut self, node: Node, property: &str) -> Result<StyleTrace, String> {
        self.read_development(|runner, plan, app| {
            let (source_plan, map) = contract::compile_path_mapped(&app.join("app.contract"))
                .map_err(|e| e.to_string())?;
            let bytes = map.selection_table(&source_plan.encode(), app)?;
            let table = SelectionTable::read(&bytes, &plan.encode())
                .map_err(|e| format!("{e}; reopen before reading origins"))?;
            read_trace(runner, plan, node, property, &table)
        })
    }
    fn style_trace_from(
        &mut self,
        node: Node,
        property: &str,
        bytes: &[u8],
    ) -> Result<StyleTrace, String> {
        self.read_development(|runner, plan, _| {
            let table = SelectionTable::read(bytes, &plan.encode())?;
            read_trace(runner, plan, node, property, &table)
        })
    }
}
fn style_range(table: &SelectionTable, kind: u8, id: u64) -> Option<StyleRange> {
    let site = table.get(kind, id)?;
    let [line, col, end_line, end_col] = site.position;
    Some(StyleRange {
        file: site.path.clone(),
        start: site.range[0],
        end: site.range[1],
        line,
        col,
        end_line,
        end_col,
    })
}
pub fn read_trace<S: exact_runner::DataSource>(
    runner: &Runner<S>,
    plan: &Plan,
    node: Node,
    property: &str,
    table: &SelectionTable,
) -> Result<StyleTrace, String> {
    let row = style_property(property)?;
    let n = runner
        .kernel()
        .node(node)
        .ok_or_else(|| format!("no node {node} is mounted"))?;
    let source = n.source_of(row);
    let owner = if n.starts(row) {
        DefaultOwner::Platform
    } else {
        DefaultOwner::Css
    };
    let mut encoded = String::new();
    agent::row_json(row, n.computed(row), &mut encoded);
    let value: Json = serde_json::from_str(&encoded).map_err(|e| e.to_string())?;
    let px = matches!(
        n.computed(row),
        RowValue::Dimension(exact_kernel::Dimension::Points(_))
    ) || matches!(row, StyleId::RowGap | StyleId::ColumnGap);
    let mut value = value
        .as_str()
        .map(String::from)
        .unwrap_or(value.to_string());
    if px && value.parse::<f64>().is_ok() {
        value.push_str("px");
    }
    if row == StyleId::TextColor && value.len() == 7 && value.starts_with('#') {
        value.push_str("ff");
    }
    let site = runner.site_of(node).map(|(site, _)| site.0);
    let key = site.map(|site| ((site as u64) << 32) | row as u64);
    let mut selection = key
        .map(|key| selection::resolve(runner, node, key, table))
        .transpose()?
        .flatten();
    if source != Some(node) {
        let mut origin = match source {
            Some(from) => StyleOrigin::Inherited {
                node: from,
                property: property.into(),
            },
            None => StyleOrigin::Default { owner },
        };
        if let Some(record) = key
            .filter(|_| source.is_none())
            .map(|key| table.omitted(key))
            .transpose()?
            .flatten()
        {
            origin = StyleOrigin::Omitted {
                record,
                default: Box::new(origin),
            };
        }
        let mut trace = vec![StyleValue {
            selection,
            node,
            property: property.into(),
            value,
            origin,
        }];
        if let Some(from) = source {
            trace.extend(read_trace(runner, plan, from, property, table)?);
        }
        return Ok(trace);
    }
    let token = runner.row_token(node, row);
    let mut origin = match key {
        Some(key) => {
            if let Some(range) = style_range(table, 3, key) {
                StyleOrigin::Authored { range }
            } else if let Some(declaration) = style_range(table, 4, key) {
                let applying = style_range(table, 7, key)
                    .ok_or("a shared style has no applying range; rebuild development sites")?;
                StyleOrigin::Shared {
                    declaration,
                    applying,
                }
            } else if let Some(range) = style_range(table, 5, key) {
                StyleOrigin::ComponentDefault { range }
            } else {
                return Err(format!(
                    "style property `{property}` has no origin; rebuild development sites"
                ));
            }
        }
        None => StyleOrigin::Default { owner },
    };
    if let Some(selected) = &selection {
        if let Some(winner) = selected.winner {
            let range = selected.candidates[winner].clone();
            origin = match selected.inputs.first() {
                Some(SelectionInput::Condition { .. }) => StyleOrigin::Shared {
                    declaration: range,
                    applying: style_range(table, 0, site.unwrap() as u64)
                        .ok_or("missing applying declaration")?,
                },
                _ => StyleOrigin::Authored { range },
            };
        }
    }
    if let Some((names, text, _, _)) = token {
        let name = names.first().cloned().unwrap_or(text);
        if let Some(index) = plan.theme.iter().position(|t| plan.str(t.name) == name) {
            let mut links = vec![];
            while let Some(range) =
                style_range(table, 6, ((index as u64) << 32) | links.len() as u64)
            {
                links.push(range);
            }
            if let Some(selected) = table.token_selection(
                index,
                runner.tuple_at(node) as usize,
                n.color_scheme_dark()
                    .unwrap_or(runner.viewport().preferences.dark),
            ) {
                links =
                    serde_json::from_value(selected["links"].clone()).map_err(|e| e.to_string())?;
                let candidates: Vec<StyleRange> =
                    serde_json::from_value(selected["candidates"].clone())
                        .map_err(|e| e.to_string())?;
                let winner = selected["winner"]
                    .as_u64()
                    .ok_or("invalid selected token")? as usize;
                if candidates.get(winner) != links.first() {
                    return Err(
                        "losing declaration claimed as token winner; rebuild development sites"
                            .into(),
                    );
                }
                selection = Some(SelectedDeclaration {
                    candidates,
                    winner: Some(winner),
                    inputs: runner
                        .modes_of_view(node)
                        .ok_or("missing effective mode")?
                        .into_iter()
                        .map(|(axis, value)| SelectionInput::Mode { axis, value })
                        .collect(),
                });
            }
            if links.is_empty() {
                return Err(format!(
                    "token `{name}` has no source range; rebuild development sites"
                ));
            }
            origin = StyleOrigin::Token {
                name,
                binding: Box::new(origin),
                links,
            };
        }
    }
    Ok(vec![StyleValue {
        selection,
        node,
        property: property.into(),
        value,
        origin,
    }])
}
