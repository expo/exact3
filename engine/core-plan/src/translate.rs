use crate::{
    binding_name, catalog,
    code::{self, Value},
    inspect, styles,
    support::Lower,
};
use exact_core::{
    layout_seam::Constraints,
    style_ir::{StyleIr, StyleOperand, StylePropId, StyleRule, StyleValue},
    vm::{compile_layout_plan, text_opcode_table, LayoutDescriptor},
};
use exact_plan::{NodesId, Plan, StrId};
use std::collections::{BTreeMap, HashMap};

pub(super) enum Binding {
    Text(StrId),
    Style(StylePropId, StyleValue),
}

pub(super) fn binding(plan: &Plan, rule: Lower, v: Value) -> Option<Binding> {
    match (rule, v) {
        (Lower::Text, Value::Str(s)) => Some(Binding::Text(s)),
        (Lower::Style(id) | Lower::Edge(id, _), v) => {
            let value = match v {
                Value::Number(n) => styles::Value::Number(n),
                Value::Str(s) => styles::Value::Str(plan.str(s)),
            };
            Some(Binding::Style(id, styles::value(id, value)?))
        }
        _ => None,
    }
}

const LENGTH: &str = "core plan exceeds a 32-bit length";

fn reserve(result: Result<(), std::collections::TryReserveError>) -> Result<(), String> {
    result.map_err(|_| "cannot reserve core plan bytes".into())
}

fn word(n: usize) -> Result<[u8; 4], String> {
    u32::try_from(n)
        .map(u32::to_le_bytes)
        .map_err(|_| LENGTH.into())
}

pub(super) fn with_support(
    p: &Plan,
    space: Constraints,
    lookup: impl Fn(&str) -> Option<Lower>,
    scan: &mut code::Scan,
) -> Result<Vec<u8>, String> {
    let report = inspect(p, &lookup, scan)?;
    if !report.missing.is_empty() {
        return Err(format!(
            "implement missing format-6 constructs: {:?}",
            report.missing
        ));
    }

    // Emit parents before children, and siblings by document order, even
    // when the input stores valid node rows in a different order.
    let mut children = BTreeMap::<Option<NodesId>, Vec<(u32, NodesId)>>::new();
    for (i, node) in p.nodes.iter().enumerate() {
        children
            .entry(node.parent)
            .or_default()
            .push((node.order, NodesId(i as u32)));
    }
    for siblings in children.values_mut() {
        siblings.sort_by(|a, b| b.cmp(a));
    }
    let mut pending = children.remove(&None).unwrap_or_default();
    let mut indices = vec![0; p.nodes.len()];
    let mut constants = HashMap::new();
    reserve(constants.try_reserve(p.nodes.len()))?;
    let (mut texts, mut code, mut layouts) = (Vec::new(), Vec::new(), Vec::new());
    reserve(texts.try_reserve_exact(p.nodes.len()))?;
    reserve(code.try_reserve_exact(p.nodes.len().checked_mul(10).ok_or(LENGTH)?))?;
    reserve(layouts.try_reserve_exact(p.nodes.len()))?;
    let mut pool_len = 0usize;
    while let Some((_, id)) = pending.pop() {
        let n = p.node(id);
        let key = super::ordinal("node", catalog::NODES, n.node_type.into());
        let Some(Lower::Node(kind)) = lookup(&key) else {
            return Err(key);
        };
        let index = layouts.len();
        indices[id.0 as usize] = index as u32;
        let parent = n.parent.map(|p| indices[p.0 as usize]);
        let mut text = None;
        let mut rules = Vec::new();
        for b in n.bindings.iter().map(|id| p.binding(id)) {
            let key = binding_name(&b);
            let v = scan.literal(p.code(b.expr)).map_err(|e| match e {
                code::ExpressionError::Opcode(op) => format!("translation lacks opcode.{op:?}"),
                code::ExpressionError::Shape => format!("invalid literal expression for {key}"),
            })?;
            match lookup(&key)
                .and_then(|rule| binding(p, rule, v))
                .ok_or(key)?
            {
                Binding::Text(s) => text = Some(s),
                Binding::Style(property, value) => rules.push(StyleRule {
                    selector: Default::default(),
                    specificity: 0,
                    order: rules.len() as u32,
                    property,
                    operand: StyleOperand::Value(value),
                }),
            }
        }
        layouts.push((
            kind,
            parent,
            StyleIr::compile(&rules).map_err(|e| format!("style: {e:?}"))?,
        ));
        let next = texts.len();
        let constant = match constants.entry(text) {
            std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let text = text.map_or("", |s| p.str(s));
                let record_size = text.len().checked_add(5).ok_or(LENGTH)?;
                pool_len = pool_len.checked_add(record_size).ok_or(LENGTH)?;
                word(pool_len)?;
                texts.push(text);
                *entry.insert(next)
            }
        };
        for (opcode, operand) in [(0, constant), (1, index)] {
            code.push(opcode);
            code.extend(word(operand)?);
        }
        if let Some(siblings) = children.remove(&Some(id)) {
            pending.extend(siblings);
        }
    }
    if layouts.len() != p.nodes.len() {
        return Err("unmounted format-6 nodes".into());
    }
    let total = [20, pool_len, layouts.len(), code.len()]
        .into_iter()
        .try_fold(0usize, usize::checked_add)
        .ok_or(LENGTH)?;
    let mut bytes = Vec::new();
    reserve(bytes.try_reserve_exact(total))?;
    bytes.extend(b"X3MP");
    for size in [1, pool_len, layouts.len(), code.len()] {
        bytes.extend(word(size)?);
    }
    for text in texts {
        bytes.push(1); // X3MP UTF-8 constant.
        bytes.extend(word(text.len())?);
        bytes.extend(text.as_bytes());
    }
    bytes.resize(bytes.len() + layouts.len(), 1); // X3MP node descriptor.
    bytes.extend(code);
    let descriptors = layouts
        .iter()
        .map(|(kind, parent, style)| LayoutDescriptor {
            kind: *kind,
            parent: *parent,
            space,
            style,
        })
        .collect::<Vec<_>>();
    compile_layout_plan(&bytes, &text_opcode_table(), &descriptors)
        .map_err(|e| format!("core descriptor: {e:?}"))
}
