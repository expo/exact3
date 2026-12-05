//! Pure plan inspection and helper routines shared by web and runner hosts.
use super::held::Held;
use exact_plan::{
    BindingKind, EventKind, NodesId, Plan, RegionsId, ResourcesRow, TypeKind, TypesId, Value,
};
use exact_scene_schema::PropId;
use std::rc::Rc;

/// Maximum queued sends waiting for a `queue` mutation (LLP 1092 D4).
pub const QUEUE_BOUND: usize = 64;

/// Maximum keys a list keeps mounted (`initial-item-count` bound).
pub const KEEP_MOUNTED_MOST: usize = 64;

/// Every word `orientationlock` takes (LLP 1133.029 D2).
pub const ORIENTATION_WORDS: [&str; 10] = [
    "portrait",
    "landscape",
    "portrait-primary",
    "portrait-secondary",
    "landscape-primary",
    "landscape-secondary",
    "natural",
    "any",
    "current",
    "none",
];

/// One step of the instance path from the plan's roots to a view (LLP 1035.002 D6).
#[derive(Debug, Clone, PartialEq)]
pub enum InstanceStep {
    /// A keyed row of a `for`.
    Row {
        /// The region.
        region: RegionsId,
        /// The row's key.
        key: Value,
    },
    /// The active arm of an `if`/`match`.
    Arm {
        /// The region.
        region: RegionsId,
        /// Which arm, when one is active.
        arm: Option<usize>,
    },
}

/// One canonical key text: strings, finite numbers (`-0` is `0`), bools.
pub fn key_text(v: &Value) -> Option<String> {
    let mut text = String::new();
    key_text_into(v, &mut text).then_some(text)
}

/// [`key_text`] appended to `out`; whether `v` is a key.
pub fn key_text_into(v: &Value, out: &mut String) -> bool {
    match v {
        v @ exact_plan::str_value!() => exact_num::push_text!(out, "s:{}", v.text()),
        Value::Number(n) if n.is_finite() => exact_num::push_text!(
            out,
            "n:{}",
            exact_num::Shortest(if *n == 0.0 { 0.0 } else { *n })
        ),
        Value::Bool(b) => exact_num::push_text!(out, "b:{}", b),
        _ => return false,
    }
    true
}

/// The row identities `keep-mounted` names.
pub fn keep_mounted_idents(value: &Value) -> Option<Vec<Rc<str>>> {
    let Value::List(items) = value else {
        return None;
    };
    if items.len() > KEEP_MOUNTED_MOST {
        return None;
    }
    let mut out: Vec<Rc<str>> = Vec::new();
    for item in items.iter() {
        let key = match item {
            Value::Option(None) => continue,
            Value::Option(Some(key)) => key,
            key => key,
        };
        let text: Rc<str> = key_text(key)?.into();
        if !out.contains(&text) {
            out.push(text);
        }
    }
    Some(out)
}

/// The press handler's router write-set fact, shared with web projection.
pub fn press_writes_router(plan: &Plan, site: NodesId) -> Option<bool> {
    let handler = plan
        .node(site)
        .handlers
        .iter()
        .map(|h| plan.handler(h))
        .find(|h| h.event == EventKind::Press)?;
    Some(plan.router.is_some_and(|slot| {
        plan.action(handler.action)
            .writes
            .iter()
            .any(|w| plan.write(w).slot == slot)
    }))
}

/// Apply named mode pins to the plan's mixed-radix window tuple.
pub fn window_with(plan: &Plan, window: u32, pins: &[(&str, &str)]) -> Option<u32> {
    let axes: Vec<(&str, Vec<&str>)> = plan
        .axes
        .iter()
        .map(|a| (plan.str(a.name), plan.str(a.values).split('|').collect()))
        .collect();
    let mut digits = vec![0u32; axes.len()];
    let mut rest = window;
    for (i, (_, values)) in axes.iter().enumerate().rev() {
        digits[i] = rest % values.len() as u32;
        rest /= values.len() as u32;
    }
    let mut seen = vec![false; axes.len()];
    for (axis, value) in pins {
        let i = axes.iter().position(|(name, _)| name == axis)?;
        if std::mem::replace(&mut seen[i], true) {
            return None;
        }
        digits[i] = axes[i].1.iter().position(|v| v == value)? as u32;
    }
    Some(
        axes.iter()
            .zip(&digits)
            .fold(0, |tuple, ((_, values), d)| tuple * values.len() as u32 + d),
    )
}

/// The declared stand-in, or the type's zero while an ordinary source waits.
pub fn resource_placeholder(
    plan: &Plan,
    row: &ResourcesRow,
    resources: &[Option<Held>],
    placeholder_row: bool,
) -> Option<Value> {
    match row.placeholder {
        Some(p) => resources[p.0 as usize]
            .as_ref()
            .map(|h| h.get(plan).clone()),
        None if row.placeholder_value.len > 0 => {
            Value::from_bytes(plan.bytes(row.placeholder_value)).ok()
        }
        None if placeholder_row => None,
        None => zero(plan, row.ty),
    }
}

/// `ty`'s zero (LLP 1054.000.002 D1).
pub fn zero(plan: &Plan, ty: TypesId) -> Option<Value> {
    let row = plan.types.get(ty.0 as usize)?;
    Some(match row.kind {
        TypeKind::Number => Value::Number(0.0),
        TypeKind::String => Value::str(
            row.fields
                .iter()
                .next()
                .map_or("", |f| plan.str(plan.field(f).name)),
        ),
        TypeKind::Bool => Value::Bool(false),
        TypeKind::Unit => Value::Unit,
        TypeKind::Option => Value::NONE,
        TypeKind::List => Value::list(Vec::new()),
        TypeKind::Record => Value::record(
            plan.fields
                .get(row.fields.start as usize..(row.fields.start + row.fields.len) as usize)?
                .iter()
                .map(|f| zero(plan, f.ty))
                .collect::<Option<Vec<_>>>()?,
        ),
    })
}

fn literal_str(plan: &Plan, site: NodesId, prop: PropId) -> Option<&str> {
    let b = plan
        .node(site)
        .bindings
        .iter()
        .map(|b| plan.binding(b))
        .find(|b| b.kind == BindingKind::Prop && b.id == prop as u16)?;
    match super::vm::instructions(plan.read_code(plan.code(b.expr)).0)
        .collect::<Result<Vec<_>, _>>()
        .as_deref()
    {
        Ok([v, r]) if r.op == exact_plan::Opcode::Return && v.op == exact_plan::Opcode::Str => {
            Some(plan.str(exact_plan::StrId(v.args[0] as u32)))
        }
        _ => None,
    }
}

fn binds(plan: &Plan, site: NodesId, prop: PropId) -> bool {
    plan.node(site)
        .bindings
        .iter()
        .map(|b| plan.binding(b))
        .any(|b| b.kind == BindingKind::Prop && b.id == prop as u16)
}

fn enclosing(plan: &Plan, site: NodesId) -> Option<(NodesId, bool)> {
    let node = plan.node(site);
    if let Some(parent) = node.parent {
        return Some((parent, false));
    }
    let arm = node.arm?;
    let mut region = plan.arm(arm).region;
    let mut crossed_each = false;
    loop {
        let r = plan.region(region);
        crossed_each |= r.kind == exact_plan::RegionKind::Each;
        if let Some(parent) = r.parent {
            return Some((parent, crossed_each));
        }
        region = plan.arm(r.arm?).region;
    }
}

/// The plan's tab panels, sorted (LLP 1075.003 section 3.7).
pub fn panel_sites(plan: &Plan) -> Vec<NodesId> {
    (0..plan.nodes.len() as u32)
        .map(NodesId)
        .filter(|&n| literal_str(plan, n, PropId::AccessibilityRole) == Some("tabpanel"))
        .filter(|&n| {
            let mut at = enclosing(plan, n);
            while let Some((a, _)) = at {
                if binds(plan, a, PropId::NavigationKey) {
                    return binds(plan, a, PropId::NavigationBack);
                }
                at = enclosing(plan, a);
            }
            false
        })
        .collect()
}
