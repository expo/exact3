//! Static admission and hostless boot of a validated format-6 plan.
//! A use is one row, one instruction per referring row, or one active feature.
//! Pools count strings or bytes. A positive mapping can have a separate value
//! or ownership restriction, so a partially supported binding is never lost.
mod catalog;
mod code;
mod layout;
mod styles;
mod support;
mod translate;

use exact_core::{layout_seam::Constraints, CoreSession};
use exact_plan::{BindingKind, BindingsRow, Plan};
use std::collections::BTreeMap;
use support::Lower;

pub type Counts = BTreeMap<String, usize>;

#[derive(Debug, Default)]
pub struct Admission {
    pub used: Counts,
    pub missing: Counts,
}

impl Admission {
    fn mapped(&mut self, key: String, n: usize, lookup: &impl Fn(&str) -> Option<Lower>) {
        let supported = lookup(&key).is_some();
        self.count(key, n, supported);
    }

    fn count(&mut self, key: String, count: usize, supported: bool) {
        if count > 0 {
            if !supported {
                *self.missing.entry(key.clone()).or_default() += count;
            }
            *self.used.entry(key).or_default() += count;
        }
    }
}

fn binding_name(b: &BindingsRow) -> String {
    let (kind, rows) = match b.kind {
        BindingKind::Prop => ("prop", catalog::PROPS),
        BindingKind::Style => ("style", catalog::STYLES),
    };
    ordinal(kind, rows, b.id)
}

fn ordinal(kind: &str, rows: &[(u16, &'static str)], id: u16) -> String {
    match catalog::name(rows, id) {
        Some(name) => format!("{kind}.{name}"),
        None => format!("{kind}.unknown-{id}"),
    }
}

/// Inspect table rows and referenced bodies, without issuing work or booting.
pub fn admit(plan: &Plan) -> Result<Admission, String> {
    inspect(plan, support::lookup, &mut code::Scan::default())
}

fn inspect(
    p: &Plan,
    lookup: impl Fn(&str) -> Option<Lower>,
    scan: &mut code::Scan,
) -> Result<Admission, String> {
    p.validate()
        .map_err(|e| format!("invalid format-6 plan: {e}"))?;
    if p.kernel_schema_digest != catalog::KERNEL_DIGEST {
        return Err("kernel schema digest differs; recompile the plan".into());
    }
    let mut a = Admission::default();
    let sources = Sources::new(p);
    let mut mapped = |key: String, n| a.mapped(key, n, &lookup);
    for (key, n) in catalog::tables(p) {
        mapped(format!("table.{key}"), n);
    }
    for (key, n) in [
        ("strings", p.strings.len()),
        ("code", p.code.len()),
        ("data", p.data.len()),
    ] {
        mapped(format!("pool.{key}"), n);
    }
    catalog::header(p, &mut |key| mapped(format!("header.{key}"), 1));
    catalog::features(p, &mut |key| mapped(key, 1));
    p.each_code(&mut |body| {
        scan.walk(p.code(body), |i| {
            mapped(format!("opcode.{:?}", i.op), 1);
            if let Some(f) = i.function {
                mapped(format!("stdlib.{}", f.name()), 1);
            }
            if i.op == exact_plan::Opcode::Command {
                mapped(format!("command.{}", p.str(i.string.unwrap())), 1);
            }
            if i.op == exact_plan::Opcode::Send {
                let source = p.str(i.string.unwrap());
                let kind = sources.kind(source);
                mapped(format!("send.{kind}"), 1);
                mapped(format!("completion.{kind}"), 1);
            }
        });
    });
    if !matches!(p.surface.as_str(), "" | "gui") {
        mapped("surface.non-gui".into(), 1);
    }
    // The eight required generic stacks have no effect without a font binding.
    let generic = exact_plan::StackMemberKind::ALL.len() - 1;
    mapped(
        "stacks.custom".into(),
        p.stacks
            .iter()
            .enumerate()
            .filter(|(i, r)| *i >= generic || r.members.len != 1)
            .count(),
    );
    mapped(
        "stack_members.custom".into(),
        p.stack_members.len().saturating_sub(generic),
    );
    for r in &p.resources {
        let kind = sources.kind(p.str(r.source));
        mapped(format!("resource.{kind}"), 1);
        mapped(format!("completion.{kind}"), 1);
    }
    for timer in &p.timers {
        let kind = if timer.frame {
            "timers.frame"
        } else if timer.change {
            "timers.change"
        } else {
            "timers.interval_ms"
        };
        mapped(format!("completion.{kind}"), 1);
    }
    mapped("completion.module_events".into(), p.module_events.len());
    mapped(
        "completion.sequences.ended".into(),
        p.sequences.iter().filter(|r| r.ended.is_some()).count(),
    );
    for r in &p.routes {
        if p.str(r.pattern) == "/" {
            mapped("routes.pattern.root".into(), 1);
        }
        for segment in p.str(r.pattern).split('/').filter(|s| !s.is_empty()) {
            mapped(
                if segment.starts_with(':') {
                    "routes.pattern.parameter"
                } else {
                    "routes.pattern.literal"
                }
                .into(),
                1,
            );
        }
    }
    if p.nodes.is_empty() {
        mapped("nodes.empty-revision".into(), 1);
    }
    let node_limit = (exact_core::vm::VmBudget::default().steps as usize / 2)
        .min(exact_core::slot::SLOT_LIMIT as usize);
    mapped(
        "nodes.boot-budget".into(),
        p.nodes.len().saturating_sub(node_limit),
    );
    for n in p.nodes.iter() {
        mapped(ordinal("node", catalog::NODES, n.node_type.into()), 1);
        if let Some(parent) = n.parent {
            if matches!(
                lookup(&ordinal(
                    "node",
                    catalog::NODES,
                    p.node(parent).node_type.into()
                )),
                Some(Lower::Node(exact_core::layout_seam::LayoutKind::Text))
            ) {
                mapped("nodes.parent.non-container".into(), 1);
            }
        }
        if n.arm.is_some() {
            mapped("nodes.arm".into(), 1);
        }
        if n.surface.is_some() {
            mapped("nodes.surface".into(), 1);
        }
    }
    let mut bindings = Vec::with_capacity(p.bindings.len());
    for b in p.bindings.iter() {
        let key = binding_name(&b);
        mapped(key.clone(), 1);
        if b.kind == BindingKind::Style && !b.written {
            mapped("style-binding.implied".into(), 1);
        }
        let rule = lookup(&key);
        let mut constant = None;
        if let Some(rule) = rule {
            match scan.literal(p.code(b.expr)) {
                Ok(value) => {
                    constant = translate::binding(p, rule, value);
                    if constant.is_none() {
                        mapped(format!("value.{key}"), 1);
                    }
                }
                Err(code::ExpressionError::Shape) => mapped("expression.literal-shape".into(), 1),
                Err(code::ExpressionError::Opcode(_)) => {} // Counted by each_code.
            }
        }
        bindings.push((key, rule, constant));
    }
    let mut boxes = Vec::with_capacity(p.nodes.len());
    for n in p.nodes.iter() {
        let mut box_style = layout::BoxStyle::default();
        let is_text = matches!(
            lookup(&ordinal("node", catalog::NODES, n.node_type.into())),
            Some(Lower::Node(exact_core::layout_seam::LayoutKind::Text))
        );
        let mut edges = BTreeMap::new();
        for index in n.bindings.iter() {
            let (key, rule, value) = &bindings[index.0 as usize];
            box_style.apply(value);
            if matches!(rule, Some(Lower::Text)) && !is_text {
                mapped("prop.text.non-text-node".into(), 1);
            }
            if let Some(Lower::Edge(id, side)) = rule {
                // An omitted side is zero. The core stores one scalar per group.
                let size = if *id == exact_core::style_ir::StylePropId::GAP {
                    2
                } else {
                    4
                };
                let group = edges.entry(id).or_insert_with(|| {
                    (
                        vec![Some(exact_core::style_ir::StyleValue::Length(0)); size],
                        Vec::new(),
                    )
                });
                group.0[*side] = match value {
                    Some(translate::Binding::Style(_, v)) => Some(*v),
                    _ => None,
                };
                group.1.push(key);
            }
        }
        boxes.push(box_style);
        for (values, keys) in edges.values() {
            let mut known = values.iter().flatten();
            if known.next().is_some_and(|first| known.any(|v| v != first)) {
                for key in keys {
                    mapped(format!("nonuniform.{key}"), 1);
                }
            }
        }
    }
    layout::gaps(p, &boxes, |key| mapped(key.into(), 1));
    Ok(a)
}

struct Sources<'a>(BTreeMap<&'a str, &'static str>);

impl<'a> Sources<'a> {
    fn new(p: &'a Plan) -> Self {
        let mut kinds = BTreeMap::new();
        for f in &p.fetches {
            kinds.insert(p.str(p.sources[f.source.0 as usize].name), "fetches");
        }
        for m in &p.modules {
            let kind = if m.live { "modules.live" } else { "modules" };
            kinds.insert(p.str(p.sources[m.source.0 as usize].name), kind);
        }
        Self(kinds)
    }

    fn kind<'b>(&self, source: &'b str) -> &'b str {
        if exact_plan::runner_owned_source(source) {
            source
        } else {
            self.0.get(source).copied().unwrap_or("sources")
        }
    }
}

/// Compile a complete admitted plan to the core wire format. Root constraints
/// are supplied by the host in 1/64 px.
pub fn translate(plan: &Plan, space: Constraints) -> Result<Vec<u8>, String> {
    translate::with_support(plan, space, support::lookup, &mut code::Scan::default())
}

/// Boot under a fresh host-issued session identity.
pub fn boot(plan: &Plan, session_id: u64, space: Constraints) -> Result<CoreSession, String> {
    let bytes = translate(plan, space)?;
    let mut session = CoreSession::new(session_id);
    session
        .boot_plan(&bytes)
        .map_err(|e| format!("core boot refused: {e:?}"))?;
    Ok(session)
}

#[cfg(test)]
mod tests;
