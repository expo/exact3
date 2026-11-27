//! Static admission and hostless boot of a validated format-6 plan.
//! A use is one row, one instruction per referring row, or one active feature.
//! Pools count strings or bytes. A positive mapping can have a separate value
//! or ownership restriction, so a partially supported binding is never lost.
mod catalog;
/// Whether the selected scene catalogue publishes image nodes.
pub use catalog::IMAGE_NODES;
mod code;
mod field;
mod regions;
mod sites;
mod state;
pub use sites::{sites, Site};
pub use state::{boot_selected, direct, needs_session, ActionError, Session};
#[derive(Clone, Copy)]
pub struct Links {
    pub body: BodyLink,
    pub routes: Option<LaunchRoute>,
    /// Present exactly when the plan has a keyed region.
    pub regions: Option<RegionLinks>,
}
pub type LaunchRoute =
    fn(&Plan, &str) -> Result<(exact_core_eval::routes::Routes, exact_plan::Value), String>;
pub type BodyLink = fn(&[u8]) -> Result<Vec<exact_core_eval::Step>, String>;
pub type RegionShape = fn(&Plan) -> Result<(), &'static str>;
/// The keyed region operations; a product without a region names none.
#[derive(Clone, Copy)]
pub struct RegionLinks {
    pub shape: RegionShape,
    pub lower: fn(&Plan, BodyLink) -> Result<exact_core_regions::template::Forest, String>,
    pub render: exact_core_regions::template::Render,
}
pub const REGIONS: RegionLinks = RegionLinks {
    shape: |p| regions::shape(p).map(drop),
    lower: |p, body| regions::shape(p)?.lower_forest(p, body),
    render: exact_core_regions::template::Forest::render,
};

impl Links {
    pub fn admit(self, p: &Plan) -> Result<Admission, String> {
        let shape = self.regions.map(|r| r.shape);
        inspect(p, support::lookup, &mut code::Scan::default(), shape)
    }
    pub const DYNAMIC: Self = Self {
        body: exact_core_eval::lower,
        routes: Some(exact_core_eval::routes::Routes::from_launch),
        regions: Some(REGIONS),
    };
}
mod support;
mod translate;
pub use translate::mount_order;

use exact_core::layout_seam::Constraints;
use exact_plan::{BindingKind, BindingsRow, Opcode, Plan, SlotsId};
use std::collections::BTreeMap;
use support::Lower;

pub use exact_core::vm::{Admission, Counts};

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
    Links::DYNAMIC.admit(plan)
}
fn inspect(
    p: &Plan,
    lookup: impl Fn(&str) -> Option<Lower>,
    scan: &mut code::Scan,
    shape: Option<RegionShape>,
) -> Result<Admission, String> {
    p.validate()
        .map_err(|e| format!("invalid format-6 plan: {e}"))?;
    if p.kernel_schema_digest != catalog::KERNEL_DIGEST {
        return Err("kernel schema digest differs; recompile the plan".into());
    }
    let mut a = Admission::default();
    let sources = Sources::new(p);
    let mut mapped = |key: String, n| {
        let supported = lookup(&key).is_some();
        a.count(key, n, supported);
    };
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
                let kind = sources.kind(p.str(i.string.unwrap()));
                for prefix in ["send", "completion"] {
                    mapped(format!("{prefix}.{kind}"), 1);
                }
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
    let ended = p.sequences.iter().filter(|r| r.ended.is_some()).count();
    mapped("completion.sequences.ended".into(), ended);
    if let Some(router) = p.router {
        let writes = p.writes.iter().filter(|r| r.slot == router).count();
        mapped("routes.navigation-effect".into(), writes);
    }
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
    let nodes = p.nodes.len();
    let limit = exact_core::vm::VmBudget::default().mount_limit();
    mapped("nodes.empty-revision".into(), usize::from(nodes == 0));
    mapped("nodes.boot-budget".into(), nodes.saturating_sub(limit));
    for row in &p.derives {
        let alias = state::direct(p.code(row.body), Opcode::LoadSlot).map(SlotsId);
        if row.unsettled && row.owner.is_none() {
            scan.walk(p.code(row.body), |i| {
                if matches!(i.op, Opcode::LoadItem | Opcode::LoadIndex) {
                    mapped("derives.computed-or-scoped".into(), 1);
                }
            });
        } else if let Some(slot) = alias.filter(|_| !row.unsettled) {
            if p.slot(slot).ty != row.ty {
                mapped("derives.alias-type".into(), 1);
            }
        }
    }
    if code::derive_order(p).is_err() {
        mapped("derives.cycle".into(), 1);
    }
    if !p.regions.is_empty() {
        if let Err(reason) = shape.ok_or("regions.unlinked").and_then(|check| check(p)) {
            mapped(reason.into(), 1);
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
                Err(code::ExpressionError::Opcode(op)) => {
                    // A computed style value would need the current engine's parsers and
                    // its clearing of an invalid value; the core has neither.
                    let computed = matches!(rule, Lower::Property(_));
                    if !computed && exact_core_eval::supported_opcode(op) {
                        mapped("style-binding.computed".into(), 1);
                    }
                }
            }
        }
        bindings.push((key, rule, constant));
    }
    use exact_core::layout_seam::eligibility::{tree_gaps, BindingUse, BoxKind, BoxStyle};
    let mut boxes = Vec::with_capacity(p.nodes.len());
    for n in p.nodes.iter() {
        let key = ordinal("node", catalog::NODES, n.node_type.into());
        let text = matches!(lookup(&key), Some(Lower::Node(k)) if k.is_text());
        let name = catalog::name(catalog::NODES, n.node_type.into());
        mapped(key, 1);
        mapped("nodes.arm".into(), usize::from(n.arm.is_some()));
        mapped("nodes.surface".into(), usize::from(n.surface.is_some()));
        let kind = BoxKind {
            text,
            button: sites::button(p, &n),
            control: name == Some("Control"),
            image: name == Some("Image"),
        };
        let declarations = n.bindings.iter().map(|id| {
            let (key, rule, literal) = &bindings[id.0 as usize];
            let value = match literal {
                Some(translate::Binding::Style(_, v)) => Some(*v),
                _ => None,
            };
            BindingUse {
                name: key,
                style: rule.and_then(|r| r.style()).map(|p| (p, value)),
                edge: rule.and_then(|r| r.edge()),
                text: matches!(rule, Some(Lower::Property(support::Field::Text))),
            }
        });
        let parent = exact_core_regions::template::layout_parent;
        let direct_child = parent(p, &n).is_none_or(|id| parent(p, &p.node(id)).is_none());
        boxes.push(BoxStyle::inspect(kind, direct_child, declarations, |key| {
            mapped(key, 1)
        }));
    }
    tree_gaps(
        &boxes,
        |i| {
            p.node(exact_plan::NodesId(i as u32))
                .parent
                .map(|n| n.0 as usize)
        },
        p.regions
            .iter()
            .filter_map(|r| r.parent.map(|n| n.0 as usize)),
        |key| mapped(key.into(), 1),
    );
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
pub fn boot(plan: &Plan, session_id: u64, space: Constraints) -> Result<Session<'_>, String> {
    boot_at(plan, session_id, space, "/", 0.0)
}

#[cfg(test)]
mod tests;

/// Boot with the location and monotonic clock supplied for this session.
pub fn boot_at<'p>(
    plan: &'p Plan,
    session_id: u64,
    space: Constraints,
    location: &str,
    now: f64,
) -> Result<Session<'p>, String> {
    boot_selected(plan, session_id, space, location, now, Links::DYNAMIC)
}
