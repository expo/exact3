use std::{collections::BTreeMap, path::Path};

use exact_diag::Range;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Provenance {
    pub version: u32,
    pub inputs_sha256: String,
    /// Each element's declaration, from its first token through its last, children included.
    pub elements: BTreeMap<String, Range>,
}

pub fn why(site: &Path, element: &str) -> Result<Range, String> {
    let bytes = std::fs::read(site.join("provenance.json"))
        .map_err(|e| format!("Cannot read provenance: {e}; build this site with --dev"))?;
    let table: Provenance = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if table.version != 1 {
        return Err("Unsupported provenance version; rebuild this site with --dev".into());
    }
    table
        .elements
        .get(element)
        .cloned()
        .ok_or_else(|| format!("No emitted element at {element}; use its path from the route root"))
}

pub(crate) fn range(map: &contract::SourceMap, node: usize, app: &Path) -> Result<Range, String> {
    let (file, (first, last)) = map
        .node(node)
        .ok_or_else(|| format!("Node {node} has no compiler source range"))?;
    location(
        map,
        file,
        [first.line, first.col, last.line, last.end_col],
        app,
    )
}

pub(crate) fn write(
    map: &contract::SourceMap,
    action: usize,
    pc: usize,
    app: &Path,
) -> Option<Range> {
    let (file, (first, last)) = map.write(((action as u64) << 32) | pc as u64)?;
    location(
        map,
        file,
        [first.line, first.col, last.line, last.end_col],
        app,
    )
    .ok()
}

pub(crate) fn declared(
    map: &contract::SourceMap,
    name: &str,
    app: &Path,
) -> Result<Option<Range>, String> {
    map.declared(name)
        .map(|(file, s)| location(map, file, [s.line, s.col, s.line, s.end_col], app))
        .transpose()
}

pub(crate) fn dialog_call(
    map: &contract::SourceMap,
    action: &str,
    mut index: usize,
    app: &Path,
) -> Option<Range> {
    let (file, span) = action_dialog_call(map, action, &mut index)?;
    location(
        map,
        file,
        [span.line, span.col, span.line, span.end_col],
        app,
    )
    .ok()
}

fn action_dialog_call<'a>(
    map: &'a contract::SourceMap,
    action: &str,
    index: &mut usize,
) -> Option<(&'a Path, contract_syntax::Span)> {
    use contract_syntax::{Span, Stmt};

    fn calls<'a>(
        map: &'a contract::SourceMap,
        file: &'a Path,
        copy: Option<&str>,
        body: &[Stmt],
        index: &mut usize,
    ) -> Option<(&'a Path, Span)> {
        body.iter().find_map(|statement| match statement {
            Stmt::Command { name, span, .. } if name == "showModal" => {
                if *index == 0 {
                    return Some((file, *span));
                }
                *index -= 1;
                None
            }
            Stmt::Command { name, .. } => {
                if let Some(copy) = copy {
                    action_dialog_call(map, &format!("{name}#{copy}"), index)
                } else {
                    action_dialog_call(map, name, index)
                }
            }
            Stmt::If {
                then, otherwise, ..
            } => calls(map, file, copy, then, index)
                .or_else(|| calls(map, file, copy, otherwise, index)),
            Stmt::Match { some, none, .. } => calls(map, file, copy, &some.1, index)
                .or_else(|| calls(map, file, copy, none, index)),
            _ => None,
        })
    }

    let (file, declaration) = map.declared(action)?;
    let (_, source) = map.compiled_sources().find(|(path, _)| *path == file)?;
    let tree = contract_syntax::parse_source(source, declaration.source_id).ok()?;
    let copy = action.split_once('#').map(|(_, copy)| copy);
    let action = tree
        .components
        .iter()
        .chain(&tree.members)
        .flat_map(|component| &component.actions)
        .find(|action| action.span.line == declaration.line)?;
    calls(map, file, copy, &action.body, index)
}

/// One-based `[line, col, end_line, end_col]` of `file` as bytes, the end exclusive.
fn location(
    map: &contract::SourceMap,
    file: &Path,
    at: [u32; 4],
    app: &Path,
) -> Result<Range, String> {
    let (_, text) = map
        .compiled_sources()
        .find(|(path, _)| *path == file)
        .ok_or(
            "The source range is outside the compiled source set; recompile the current inputs",
        )?;
    let offset = |line: u32, col: u32| {
        let lines = text
            .split_inclusive('\n')
            .take(line.saturating_sub(1) as usize);
        lines.map(str::len).sum::<usize>() + col.saturating_sub(1) as usize
    };
    let (start, end) = (offset(at[0], at[1]), offset(at[2], at[3]));
    let display = if file.to_str().is_some_and(|s| s.starts_with("exact:")) {
        file.to_string_lossy()
    } else {
        file.strip_prefix(app.parent().unwrap_or(app))
            .map_err(|_| format!("Source {} lies outside the app tree", file.display()))?
            .to_string_lossy()
    };
    Ok(Range::in_text(display, text, start, end))
}

/// Read the same plan-bound compiler table installed by the engine's development host.
#[derive(Default)]
pub(crate) struct Selections {
    program: Option<exact_plan::Plan>,
    rows: BTreeMap<usize, serde_json::Map<String, serde_json::Value>>,
}

pub(crate) fn sites(
    plan: &crate::plan::Plan,
    map: &contract::SourceMap,
    app: &Path,
) -> Result<(Vec<serde_json::Value>, Selections), String> {
    let encoded = plan.encode();
    let bytes = map.selection_table(&encoded, app)?;
    let table = exact_style::SelectionTable::read(&bytes, &encoded)?;
    let mut modes = serde_json::Map::new();
    if crate::mode::retained(plan) {
        let count = exact_plan_kernel_helpers::bridge::tuples(plan);
        for (id, token) in plan.theme.iter().enumerate() {
            let tuples = (0..count)
                .filter_map(|n| {
                    let light = table.token_selection(id, n as usize, false)?;
                    let dark = table.token_selection(id, n as usize, true)?;
                    let words = crate::mode::words(plan, n).join(" ");
                    Some((words, serde_json::json!([light, dark])))
                })
                .collect::<serde_json::Map<_, _>>();
            if !tuples.is_empty() {
                modes.insert(plan.str(token.name).into(), tuples.into());
            }
        }
    }
    let mut programs = Selections {
        program: table.selection_program()?,
        rows: BTreeMap::new(),
    };
    let mut sites = plan
        .nodes
        .iter()
        .enumerate()
        .map(|(id, node)| {
            if !plan.baked_site(&node) {
                return Ok(serde_json::Value::Null);
            }
            let at = table
                .get(0, id as u64)
                .ok_or("A node has no development site; rebuild the mapped plan")?;
            let mut site = serde_json::json!({"file":at.path,"position":at.position,
            "origins":style_origins(&table,plan,id as u64),
            "site":{"source":{"file":0,"start":at.range[0],"end":at.range[1]},"tokens":[]}});
            if plan
                .node(exact_plan::NodesId(id as u32))
                .bindings
                .iter()
                .any(|binding| crate::resource::shadow_binding(&plan.binding(binding)))
            {
                let row = exact_kernel_style::StyleId::BoxShadow;
                site["style_css"] =
                    serde_json::json!({row.name(): crate::projection::styles::css_name(row)});
            }
            let mut selections = serde_json::Map::new();
            for row in exact_kernel_style::StyleId::ALL {
                if let Some(record) = table.selection(((id as u64) << 32) | row as u64) {
                    selections.insert(row.name().into(), record.clone());
                }
            }
            if !selections.is_empty() {
                site["selections"] = serde_json::Value::Object(
                    selections
                        .iter()
                        .map(|(name, row)| {
                            (
                                name.clone(),
                                serde_json::json!({"candidates":row["candidates"]}),
                            )
                        })
                        .collect(),
                );
                programs.rows.insert(id, selections);
            }
            Ok(site)
        })
        .collect::<Result<Vec<_>, String>>()?;
    if !modes.is_empty() {
        // Keep document metadata beside the site slots, including in live edits.
        sites.push(serde_json::json!({ "modes": modes }));
    }
    Ok((sites, programs))
}

/// An input's name within the app directory, which holds every static input.
pub(crate) fn input<'a>(
    app: &Path,
    path: &'a Path,
) -> Result<&'a Path, Box<exact_diag::Diagnostic>> {
    path.strip_prefix(app).map_err(|_| {
        crate::diagnostic::refusal(
            crate::diagnostic::INPUT,
            format!(
                "Static input `{}` is outside the app directory",
                path.display()
            ),
            "Keep this static app's sources inside its directory",
        )
        .into()
    })
}

pub(crate) fn read_input(path: &Path, name: &str) -> Result<Vec<u8>, Box<exact_diag::Diagnostic>> {
    std::fs::read(path).map_err(|e| {
        crate::diagnostic::refusal(
            crate::diagnostic::IO,
            format!("Cannot read input {name}: {e}"),
            "Restore the named input",
        )
        .into()
    })
}

#[cfg(test)]
#[path = "provenance_tests.rs"]
mod tests;

fn style_origins(
    table: &exact_style::SelectionTable,
    plan: &exact_plan::Plan,
    site: u64,
) -> serde_json::Value {
    use serde_json::json;
    let range = |s: &contract::DevelopmentLocation| json!({"file":s.path,"start":s.range[0],"end":s.range[1],"line":s.position[0],"col":s.position[1],"end_line":s.position[2],"end_col":s.position[3]});
    let mut origins = serde_json::Map::new();
    let mut omitted = serde_json::Map::new();
    for row in exact_kernel_style::StyleId::ALL {
        let key = (site << 32) | row as u64;
        match table.omitted(key) {
            Ok(Some(record)) => {
                omitted.insert(row.name().into(), json!({"record":record}));
            }
            Err(refused) => {
                omitted.insert(row.name().into(), json!({"refused":refused}));
            }
            Ok(None) => {}
        }
        let origin = if let Some(s) = table.get(3, key) {
            json!({"kind":"authored","range":range(s)})
        } else if let Some(s) = table.get(4, key) {
            json!({"kind":"shared","declaration":range(s),"applying":range(table.get(7,key).expect("a shared binding has an applying site"))})
        } else if let Some(s) = table.get(5, key) {
            json!({"kind":"component_default","range":range(s)})
        } else {
            continue;
        };
        origins.insert(row.name().into(), origin);
    }
    let mut tokens = serde_json::Map::new();
    for (i, t) in plan.theme.iter().enumerate() {
        let mut links = vec![];
        while let Some(s) = table.get(6, ((i as u64) << 32) | links.len() as u64) {
            links.push(range(s));
        }
        tokens.insert(plan.str(t.name).into(), json!(links));
    }
    let mut result = json!({"bindings":origins,"tokens":tokens});
    if !omitted.is_empty() {
        result["omitted"] = serde_json::Value::Object(omitted);
    }
    result
}

/// Read a compiler decision through the page's expression emitter.
pub(crate) fn selection_expression(
    selections: &Selections,
    id: usize,
    scope: &crate::expr::Scope,
) -> Result<Option<String>, String> {
    let Some(records) = selections.rows.get(&id) else {
        return Ok(None);
    };
    let plan = selections
        .program
        .as_ref()
        .ok_or("missing selection program")?;
    let projected = crate::plan::Plan::new(plan);
    let lower = |code: &serde_json::Value| {
        let pair: [u32; 2] = serde_json::from_value(code.clone()).map_err(|e| e.to_string())?;
        crate::expr::lower(
            &projected,
            exact_plan::Code {
                offset: pair[0],
                len: pair[1],
            },
            scope,
        )
    };
    let mut rows = vec![];
    for (property, record) in records {
        let winner = lower(&record["winner"])?;
        let mut inputs = vec![];
        for i in record["inputs"]
            .as_array()
            .ok_or("missing selection inputs")?
        {
            let value = lower(&i["code"])?;
            let pair: [u32; 2] =
                serde_json::from_value(i["code"].clone()).map_err(|e| e.to_string())?;
            let reads = exact_style::SelectionTable::selection_reads(
                plan,
                exact_plan::Code {
                    offset: pair[0],
                    len: pair[1],
                },
            )?;
            inputs.push(format!(
                "{{kind:{},name:{},value:{value},reads:{}}}",
                serde_json::json!(if i["name"].is_null() {
                    "condition"
                } else {
                    "state"
                }),
                i["name"],
                serde_json::json!(reads)
            ));
        }
        let guards = record["guards"]
            .as_array()
            .ok_or("missing declaration guards; rebuild development sites")?
            .iter()
            .map(&lower)
            .collect::<Result<Vec<_>, _>>()?;
        rows.push(format!(
            "{}:{{winner:{winner},inputs:[{}],guards:[{}]}}",
            serde_json::json!(property),
            inputs.join(","),
            guards.join(",")
        ));
    }
    Ok(Some(format!("JSON.stringify({{{}}})", rows.join(","))))
}
