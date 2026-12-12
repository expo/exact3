//! Target-host plan-admission diagnostics with source ranges for `exact check [host]`.

use exact_diag::{ids, Diagnostic, Range};
use exact_plan::{BindingKind, Opcode, Plan};
use exact_schema::StyleId;
use std::collections::BTreeMap;
use std::path::Path;

pub(super) struct AdmissionContext<'a> {
    pub plan: &'a Plan,
    pub map: &'a contract::SourceMap,
    pub cwd: &'a Path,
    pub target: &'a str,
    pub host: &'a str,
}

/// Emit ranged per-construct diagnostics for a `core-plan` admission refusal.
pub(super) fn push_admission_missing(
    ctx: &AdmissionContext<'_>,
    missing: &BTreeMap<String, usize>,
    guidance_for: impl Fn(&str) -> Option<String>,
    findings: &mut Vec<Diagnostic>,
    text_lines: &mut Vec<String>,
    error_count: &mut usize,
) {
    let sources: BTreeMap<&Path, &str> = ctx.map.compiled_sources().collect();
    for (key, &count) in missing {
        *error_count += 1;
        let hint = guidance_for(key);
        let msg = match &hint {
            Some(h) => format!(
                "{} host does not admit `{key}` ({count} occurrence{}); fix: {h}",
                ctx.host,
                if count == 1 { "" } else { "s" }
            ),
            None => format!(
                "{} host does not admit `{key}` ({count} occurrence{})",
                ctx.host,
                if count == 1 { "" } else { "s" }
            ),
        };
        let mut diag = Diagnostic::new(ids::CHECK_FINDING, msg.clone()).actual(key.clone());
        if let Some(h) = hint {
            diag = diag.expected(h);
        }
        if let Some((file, range)) = first_range_for_key(ctx, &sources, key) {
            text_lines.push(format!("{file}:{}: {msg}", range.line));
            diag = diag.range(range);
        } else {
            text_lines.push(format!("{} ({}): {msg}", ctx.target, ctx.host));
        }
        findings.push(diag);
    }
}

/// Attach a best-effort source range to a host refusal message when its key maps to a plan site.
pub(super) fn range_for_refusal_key(
    ctx: &AdmissionContext<'_>,
    key: &str,
) -> Option<(String, Range)> {
    let sources: BTreeMap<&Path, &str> = ctx.map.compiled_sources().collect();
    if let Some(site) = key.strip_prefix("host.ios.node.") {
        let (index, name) = site.split_once(".style.")?;
        return style_at(ctx, &sources, index.parse().ok()?, style_id_by_key(name)?);
    }
    first_range_for_key(ctx, &sources, key)
}

fn first_range_for_key(
    ctx: &AdmissionContext<'_>,
    sources: &BTreeMap<&Path, &str>,
    key: &str,
) -> Option<(String, Range)> {
    if let Some(style_name) = key
        .strip_prefix("style.")
        .or_else(|| key.strip_prefix("value.style."))
    {
        if let Some(style_id) = style_id_by_key(style_name) {
            return find_style_site(ctx, sources, style_id);
        }
    }
    if let Some(event_name) = key.strip_prefix("handlers.event.") {
        return find_handler_site(ctx, sources, event_name);
    }
    if let Some(cmd_name) = key.strip_prefix("command.") {
        return find_command_site(ctx, sources, cmd_name);
    }
    if let Some(prop_name) = key
        .strip_prefix("prop.")
        .or_else(|| key.strip_prefix("value.prop."))
    {
        return find_prop_site(ctx, sources, prop_name);
    }
    if let Some(node_name) = key.strip_prefix("node.") {
        return find_node_type_site(ctx, sources, node_name);
    }
    if key == "style-binding.computed" {
        return find_computed_style_site(ctx, sources);
    }
    if key.starts_with("list.") {
        return find_node_type_site(ctx, sources, "List");
    }
    None
}

fn style_id_by_key(name: &str) -> Option<StyleId> {
    let kebab = name.replace('_', "-");
    StyleId::ALL.iter().copied().find(|id| {
        let s = id.name();
        s == name || s == kebab || s.trim_start_matches('-') == kebab
    })
}

fn span_to_range(
    cwd: &Path,
    sources: &BTreeMap<&Path, &str>,
    file: &Path,
    span: contract_syntax::Span,
) -> Option<(String, Range)> {
    let text = sources.get(file).copied()?;
    let (start, end) = contract::edits::span_byte_range(text, span)?;
    let display = super::rel_display(cwd, &file.to_string_lossy());
    Some((display.clone(), Range::in_text(&display, text, start, end)))
}

fn find_style_site(
    ctx: &AdmissionContext<'_>,
    sources: &BTreeMap<&Path, &str>,
    target: StyleId,
) -> Option<(String, Range)> {
    ctx.plan.nodes.iter().enumerate().find_map(|(idx, node)| {
        let has = node
            .bindings
            .iter()
            .map(|id| ctx.plan.binding(id))
            .any(|b| b.kind == BindingKind::Style && b.id == target as u16);
        if !has {
            return None;
        }
        style_at(ctx, sources, idx, target)
    })
}

fn style_at(
    ctx: &AdmissionContext<'_>,
    sources: &BTreeMap<&Path, &str>,
    idx: usize,
    target: StyleId,
) -> Option<(String, Range)> {
    let (file, (start, _)) = ctx.map.node(idx)?;
    ctx.map
        .written_style(idx, target)
        .and_then(|written| span_to_range(ctx.cwd, sources, file, written.span))
        .or_else(|| span_to_range(ctx.cwd, sources, file, start))
}

fn find_computed_style_site(
    ctx: &AdmissionContext<'_>,
    sources: &BTreeMap<&Path, &str>,
) -> Option<(String, Range)> {
    for (idx, node) in ctx.plan.nodes.iter().enumerate() {
        let has = node
            .bindings
            .iter()
            .map(|id| ctx.plan.binding(id))
            .any(|b| {
                b.kind == BindingKind::Style
                    && !exact_plan::is_literal(ctx.plan, ctx.plan.code(b.expr))
            });
        if !has {
            continue;
        }
        if let Some((file, (start, _))) = ctx.map.node(idx) {
            return span_to_range(ctx.cwd, sources, file, start);
        }
    }
    None
}

fn find_prop_site(
    ctx: &AdmissionContext<'_>,
    sources: &BTreeMap<&Path, &str>,
    prop_name: &str,
) -> Option<(String, Range)> {
    let lower = prop_name.to_ascii_lowercase();
    for (idx, node) in ctx.plan.nodes.iter().enumerate() {
        let has = node
            .bindings
            .iter()
            .map(|id| ctx.plan.binding(id))
            .any(|b| {
                b.kind == BindingKind::Prop
                    && exact_schema::PropId::from_wire(b.id)
                        .is_some_and(|p| p.name().eq_ignore_ascii_case(&lower))
            });
        if !has {
            continue;
        }
        if let Some((file, (start, _))) = ctx.map.node(idx) {
            return span_to_range(ctx.cwd, sources, file, start);
        }
    }
    None
}

fn find_handler_site(
    ctx: &AdmissionContext<'_>,
    sources: &BTreeMap<&Path, &str>,
    event_name: &str,
) -> Option<(String, Range)> {
    for (idx, node) in ctx.plan.nodes.iter().enumerate() {
        let has = node.handlers.iter().any(|hid| {
            format!("{:?}", ctx.plan.handler(hid).event).eq_ignore_ascii_case(event_name)
        });
        if !has {
            continue;
        }
        if let Some((file, (start, _))) = ctx.map.node(idx) {
            return span_to_range(ctx.cwd, sources, file, start);
        }
    }
    None
}

fn find_node_type_site(
    ctx: &AdmissionContext<'_>,
    sources: &BTreeMap<&Path, &str>,
    node_name: &str,
) -> Option<(String, Range)> {
    for (idx, node) in ctx.plan.nodes.iter().enumerate() {
        if exact_schema::NodeType::from_wire(node.node_type)
            .is_some_and(|nt| nt.name().eq_ignore_ascii_case(node_name))
        {
            if let Some((file, (start, _))) = ctx.map.node(idx) {
                return span_to_range(ctx.cwd, sources, file, start);
            }
        }
    }
    None
}

fn find_command_site(
    ctx: &AdmissionContext<'_>,
    sources: &BTreeMap<&Path, &str>,
    cmd_name: &str,
) -> Option<(String, Range)> {
    for action in ctx.plan.actions.iter() {
        let (bytes, _) = ctx.plan.read_code(ctx.plan.code(action.body));
        let mut r = exact_plan::bytes::Reader::new(bytes);
        while !r.is_empty() {
            let Ok((op, args)) = exact_core_eval::instruction(&mut r) else {
                break;
            };
            if op == Opcode::Command
                && u32::try_from(args[0])
                    .ok()
                    .is_some_and(|id| ctx.plan.str(exact_plan::StrId(id)) == cmd_name)
            {
                let action_name = ctx.plan.str(action.name);
                if let Some((file, span)) = ctx.map.declared(action_name) {
                    return span_to_range(ctx.cwd, sources, file, span);
                }
            }
        }
    }
    None
}
