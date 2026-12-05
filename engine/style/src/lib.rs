//! Style origin and selection tracing directly over [`CoreEngine`] and `exact-style-api`
//! (LLP 1210.000 D1).
#![forbid(unsafe_code)]

use exact_core_engine::{CoreEngine, DataPath};
use exact_engine_api::Node;
use exact_plan::Plan;
use exact_scene_schema::PropId;
use exact_style_api::*;
use serde_json::Value as Json;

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

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16> StyleRead
    for CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    fn style_trace(&mut self, node: Node, property: &str) -> Result<StyleTrace, String> {
        let app = self
            .dev_state()
            .and_then(|d| d.app_dir.clone())
            .ok_or("attach development app directory before reading style origins")?;
        let (source_plan, map) =
            contract::compile_path_mapped(&app.join("app.contract")).map_err(|e| e.to_string())?;
        let bytes = map.selection_table(&source_plan.encode(), &app)?;
        let table = SelectionTable::read(&bytes, &self.plan().encode())
            .map_err(|e| format!("{e}; reopen before reading origins"))?;
        read_trace(self, self.plan(), node, property, &table)
    }

    fn style_trace_from(
        &mut self,
        node: Node,
        property: &str,
        bytes: &[u8],
    ) -> Result<StyleTrace, String> {
        let table = SelectionTable::read(bytes, &self.plan().encode())?;
        read_trace(self, self.plan(), node, property, &table)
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

fn read_trace<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u16>(
    engine: &CoreEngine<DATA, EDITS, ROUTES, SELECT>,
    plan: &Plan,
    node: Node,
    property: &str,
    table: &SelectionTable,
) -> Result<StyleTrace, String>
where
    CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
{
    let row = style_property(property)?;
    let info = engine.style_node_info(node)?;
    let site = info.declaration;
    let key = site.map(|site| ((site as u64) << 32) | row as u64);
    let mut selection = key
        .map(|key| selection::resolve(engine, key, table))
        .transpose()?
        .flatten();
    let owner = DefaultOwner::Css;
    let value = resolved_value_string(engine, node, row);
    let has_authored = key.is_some_and(|k| {
        style_range(table, 3, k).is_some()
            || style_range(table, 4, k).is_some()
            || style_range(table, 5, k).is_some()
    });
    if !has_authored {
        if row.inherited() {
            if let Some(parent) = info.parent {
                if let Ok(mut ancestor_trace) = read_trace(engine, plan, parent, property, table) {
                    if let Some(first) = ancestor_trace.first() {
                        if !matches!(first.origin, StyleOrigin::Default { .. }) {
                            let mut chain = vec![StyleValue {
                                selection,
                                node,
                                property: property.into(),
                                value: if value.is_empty() {
                                    first.value.clone()
                                } else {
                                    value
                                },
                                origin: StyleOrigin::Inherited {
                                    node: first.node,
                                    property: property.into(),
                                },
                            }];
                            chain.append(&mut ancestor_trace);
                            return Ok(chain);
                        }
                    }
                }
            }
        }
        let mut origin = StyleOrigin::Default { owner };
        if let Some(record) = key.map(|key| table.omitted(key)).transpose()?.flatten() {
            origin = StyleOrigin::Omitted {
                record,
                default: Box::new(origin),
            };
        }
        return Ok(vec![StyleValue {
            selection,
            node,
            property: property.into(),
            value,
            origin,
        }]);
    }
    let key = key.unwrap();
    let mut origin = if let Some(range) = style_range(table, 3, key) {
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
        StyleOrigin::Default { owner }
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
    let token_name = info.token_name.or_else(|| {
        let site = site?;
        let decl = plan.node(exact_plan::NodesId(site));
        decl.bindings.iter().find_map(|bid| {
            let b = plan.binding(bid);
            if b.kind != exact_plan::BindingKind::Style || b.id != row as u16 {
                return None;
            }
            let mut reader = exact_plan::bytes::Reader::new(plan.code(b.expr));
            let first = exact_engine_api::host_seams::vm::decode(&mut reader).ok()?;
            let last = exact_engine_api::host_seams::vm::decode(&mut reader).ok()?;
            if first.op != exact_plan::Opcode::Str
                || last.op != exact_plan::Opcode::Return
                || !reader.is_empty()
            {
                return None;
            }
            let name = plan.str(exact_plan::StrId(first.args[0] as u32));
            plan.theme
                .iter()
                .any(|t| plan.str(t.name) == name)
                .then(|| name.to_string())
        })
    });
    if let Some(name) = token_name {
        if let Some(index) = plan.theme.iter().position(|t| plan.str(t.name) == name) {
            let mut links = vec![];
            while let Some(range) =
                style_range(table, 6, ((index as u64) << 32) | links.len() as u64)
            {
                links.push(range);
            }
            if let Some(selected) = table.token_selection(index, 0, info.is_dark) {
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
                    inputs: Vec::new(),
                });
            }
            if !links.is_empty() {
                origin = StyleOrigin::Token {
                    name,
                    links,
                    binding: Box::new(origin),
                };
            }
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

fn resolved_value_string<
    const DATA: bool,
    const EDITS: bool,
    const ROUTES: bool,
    const SELECT: u16,
>(
    engine: &CoreEngine<DATA, EDITS, ROUTES, SELECT>,
    node: Node,
    row: StyleId,
) -> String
where
    CoreEngine<DATA, EDITS, ROUTES, SELECT>: DataPath,
{
    let Ok(Some(tables)) = engine.resolved_tables() else {
        return String::new();
    };
    let key = u64::from(node);
    match row {
        StyleId::TextColor => tables
            .sides
            .colours
            .get(&key)
            .map(|(c, _)| format!("#{:08x}", c.light))
            .unwrap_or_default(),
        StyleId::BackgroundColor => tables
            .sides
            .paints
            .get(&key)
            .map(|(p, _)| format!("#{:08x}", p.background_light))
            .unwrap_or_default(),
        StyleId::FontSize => tables
            .sides
            .fonts
            .get(&key)
            .map(|(f, _)| format!("{}px", f.size))
            .unwrap_or_default(),
        _ => String::new(),
    }
}
