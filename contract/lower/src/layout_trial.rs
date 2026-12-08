//! Explicit, build-only default rows. LLP 1177.020 §3.1.
use exact_kernel::{
    Display, Kernel, NodeType, Op, PropId, PropValue, StyleId, StyleProps, StyleValue,
};
use exact_plan::{
    builder::PlanBuilder, BindingKind, BindingsRange, BindingsRow, Code, NodesId, Opcode, Plan,
    Value,
};

/// The two published default sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arm {
    /// Existing CSS defaults.
    C,
    /// Reset beneath authored rows and platform starts.
    D,
}

/// Read a literal only; expressions are never evaluated in a guessed environment.
pub fn literal(plan: &Plan, code: Code) -> Option<Value> {
    let (bytes, _) = plan.read_code(plan.code(code));
    if bytes.last().copied()? != Opcode::Return as u8 {
        return None;
    }
    match (Opcode::from_wire(bytes[0])?, bytes.len()) {
        (Opcode::Number, 10) => Some(Value::Number(f64::from_le_bytes(
            bytes[1..9].try_into().ok()?,
        ))),
        (Opcode::Bool, 3) => Some(Value::Bool(bytes[1] != 0)),
        (Opcode::Str, 6) => Some(Value::str(plan.str(exact_plan::StrId(u32::from_le_bytes(
            bytes[1..5].try_into().ok()?,
        ))))),
        _ => None,
    }
}

fn parent(plan: &Plan, id: usize) -> Option<NodesId> {
    exact_plan::PlanView::new(plan).layout_parent(plan, NodesId(id as u32))
}

/// Add reset rows to a lowered plan. C returns its input unchanged. A dynamic
/// structural discriminator is refused rather than silently classified as bare.
/// Authored and implied existing rows both win over a reset.
pub fn apply(plan: Plan, arm: Arm) -> Result<Plan, String> {
    if arm == Arm::C {
        return Ok(plan);
    }
    let mut kernel = Kernel::with_monospace();
    let mut ops = Vec::new();
    let mut uncertain = vec![false; plan.nodes.len()];
    let mut dynamic_display = vec![None; plan.nodes.len()];
    let mut dynamic_position = vec![None; plan.nodes.len()];
    for (i, node) in plan.nodes.iter().enumerate() {
        let id = i as u32 + 1;
        let kind = NodeType::from_wire(node.node_type).ok_or("unknown node kind")?;
        ops.push(Op::CreateView {
            id,
            node_type: kind,
        });
        let mut style = StyleProps::default();
        for row in node
            .bindings
            .iter()
            .map(|id| plan.bindings.get(id.0 as usize).unwrap())
        {
            match row.kind {
                BindingKind::Style => {
                    let prop = StyleId::from_bit(row.id as u32).ok_or("unknown style")?;
                    if let Some(v) = literal(&plan, row.expr) {
                        let value = match &v {
                            Value::Number(n) => StyleValue::Number(*n),
                            _ => match v.as_str() {
                                Some(s) => StyleValue::Text(s.into()),
                                None => continue,
                            },
                        };
                        // Only layout discriminators are needed to find platform starts.
                        if matches!(
                            prop,
                            StyleId::Display | StyleId::Appearance | StyleId::PositionType
                        ) {
                            style
                                .set_dynamic(prop, &value)
                                .map_err(|e| format!("{e:?}"))?;
                            if row.written {
                                style.written.set(prop);
                            }
                        }
                    } else if prop == StyleId::Display {
                        dynamic_display[i] = Some(row.expr);
                    } else if prop == StyleId::PositionType {
                        dynamic_position[i] = Some(row.expr);
                    }
                }
                BindingKind::Prop => {
                    let prop = PropId::from_wire(row.id).ok_or("unknown prop")?;
                    if !matches!(
                        prop,
                        PropId::AccessibilityRole
                            | PropId::SemanticTag
                            | PropId::NavigationKey
                            | PropId::NavigationPresentation
                            | PropId::AccessibilityControls
                            | PropId::AccessibilityHeadingLevel
                            | PropId::Type
                            | PropId::ButtonStyle
                            | PropId::Popover
                            | PropId::AlertPart
                            | PropId::ListRows
                    ) {
                        continue;
                    }
                    let v = match literal(&plan, row.expr) {
                        Some(v) => v,
                        None if prop == PropId::NavigationKey => Value::str("route"),
                        None => {
                            uncertain[i] = true;
                            continue;
                        }
                    };
                    let value = match v {
                        Value::Bool(b) => PropValue::Bool(b),
                        Value::Number(n) => PropValue::Int(n as i64),
                        _ => match v.as_str() {
                            Some(s) => PropValue::Str(s.into()),
                            None => continue,
                        },
                    };
                    ops.push(Op::SetProp { id, prop, value });
                }
            }
        }
        ops.push(Op::SetStyle {
            id,
            patch: Box::new(style),
        });
    }
    for i in 0..plan.nodes.len() {
        let children = (0..plan.nodes.len())
            .filter(|&c| parent(&plan, c) == Some(NodesId(i as u32)))
            .map(|c| c as u32 + 1)
            .collect();
        ops.push(Op::SetChildren {
            id: i as u32 + 1,
            children,
        });
    }
    kernel
        .apply(0, 0, &ops)
        .map_err(|e| format!("reset context: {e:?}"))?;
    let arena = kernel.arena();
    let mut additions = Vec::new();
    for (i, node) in plan.nodes.iter().enumerate() {
        let slot = arena.slot_of(i as u32 + 1).ok_or("missing reset context")?;
        let kind = arena.node_type(slot);
        if kind.is_svg_element() && kind != NodeType::Svg {
            continue;
        }
        let mut protected = arena.layout_trial_platform_rows(slot);
        // Any context that could be a platform start keeps its rows unsaid.
        let mut at = Some(slot);
        while let Some(s) = at {
            if uncertain[arena.local_id(s) as usize - 1] {
                for row in [StyleId::BoxSizing, StyleId::MinWidth, StyleId::MinHeight] {
                    protected.set(row);
                }
            }
            at = arena.parent(s);
        }
        let item = arena
            .parent(slot)
            .is_some_and(|p| matches!(arena.style(p).display, Display::Flex | Display::Grid));
        let mut rows = vec![(StyleId::BoxSizing, Value::str("border-box"))];
        let dynamic_parent = parent(&plan, i).and_then(|p| dynamic_display[p.0 as usize]);
        let in_flow = arena.style(slot).position_type != exact_kernel::PositionType::Absolute
            && arena.style(slot).display != Display::None;
        if (item || dynamic_parent.is_some())
            && in_flow
            && !kind.is_text_leaf()
            && !kind.is_replaced()
        {
            rows.extend([
                (StyleId::MinWidth, Value::Number(0.)),
                (StyleId::MinHeight, Value::Number(0.)),
            ]);
        }
        let existing: Vec<_> = node
            .bindings
            .iter()
            .map(|id| plan.bindings.get(id.0 as usize).unwrap())
            .collect();
        rows.retain(|(id, _)| {
            !protected.has(*id)
                && !existing
                    .iter()
                    .any(|r| r.kind == BindingKind::Style && r.id == *id as u16)
        });
        additions.push(rows);
    }
    let old = plan.bindings.iter().collect::<Vec<_>>();
    let mut b = PlanBuilder::from_plan(plan);
    let mut new = Vec::new();
    let mut ranges = Vec::new();
    // Keep all non-node binding references in the original prefix.
    new.extend_from_slice(&old);
    for (i, rows) in additions.into_iter().enumerate() {
        let start = new.len() as u32;
        let node = b.plan().nodes.get(i).unwrap();
        new.extend_from_slice(
            &old[node.bindings.start as usize..(node.bindings.start + node.bindings.len) as usize],
        );
        for (id, value) in rows {
            new.push(BindingsRow {
                kind: BindingKind::Style,
                id: id as u16,
                expr: if matches!(id, StyleId::MinWidth | StyleId::MinHeight) {
                    let mut questions = Vec::new();
                    if let Some(p) = parent(b.plan(), i) {
                        if let Some(body) = dynamic_display[p.0 as usize] {
                            questions.push((p, body, 0));
                        }
                    }
                    if let Some(body) = dynamic_position[i] {
                        questions.push((NodesId(i as u32), body, 1));
                    }
                    if let Some(body) = dynamic_display[i] {
                        questions.push((NodesId(i as u32), body, 2));
                    }
                    if questions.is_empty() {
                        b.constant(&value)
                    } else {
                        conditional_minimum(&mut b, &questions)
                    }
                } else {
                    b.constant(&value)
                },
                written: false,
            });
        }
        ranges.push(BindingsRange {
            start,
            len: new.len() as u32 - start,
        });
    }
    let mut plan = b.finish().map_err(|e| format!("reset assembly: {e:?}"))?;
    *plan.bindings.to_mut() = new;
    for (node, range) in plan.nodes.to_mut().iter_mut().zip(ranges) {
        node.bindings = range;
    }
    plan.validate().map_err(|e| format!("reset plan: {e:?}"))?;
    Ok(plan)
}

pub(crate) fn tag(name: &str) -> Option<crate::tags::Tag> {
    use crate::tags::{tag, Tag};
    Some(match name {
        "hstack" => return tag("row"),
        "vstack" => return tag("column"),
        "zstack" => Tag {
            node_type: NodeType::View,
            fixed_styles: &[
                (StyleId::Display, "grid"),
                (StyleId::GridTemplateColumns, "1fr"),
                (StyleId::GridTemplateRows, "1fr"),
            ],
            fixed_props: &[(PropId::SemanticTag, "zstack")],
            positional: None,
        },
        "spacer" => Tag {
            node_type: NodeType::View,
            fixed_styles: &[
                (StyleId::FlexGrow, "1"),
                (StyleId::FlexShrink, "1"),
                (StyleId::FlexBasis, "0%"),
            ],
            fixed_props: &[],
            positional: None,
        },
        _ => return None,
    })
}

/// Place every unpositioned child of a zstack in its single cell.
pub(crate) fn aliases(plan: &mut Plan) -> Result<(), String> {
    let layers: Vec<_> = plan
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            n.bindings
                .iter()
                .map(|id| plan.bindings.get(id.0 as usize).unwrap())
                .any(|r| {
                    r.kind == BindingKind::Prop
                        && r.id == PropId::SemanticTag as u16
                        && literal(plan, r.expr).as_ref().and_then(Value::as_str) == Some("zstack")
                })
                .then_some(NodesId(i as u32))
        })
        .collect();
    if layers.is_empty() {
        return Ok(());
    }
    let mut b = PlanBuilder::from_plan(std::mem::take(plan));
    let cell = b.constant(&Value::str("1"));
    let div = b.constant(&Value::str("div"));
    let mut p = b.finish().map_err(|e| format!("{e:?}"))?;
    let mut bindings = p.bindings.iter().collect::<Vec<_>>();
    for i in 0..p.nodes.len() {
        let node = p.nodes.get(i).unwrap();
        let own = layers.contains(&NodesId(i as u32));
        let child = parent(&p, i).is_some_and(|p| layers.contains(&p));
        if !own && !child {
            continue;
        }
        let start = bindings.len() as u32;
        let mut rows = node
            .bindings
            .iter()
            .map(|id| p.bindings.get(id.0 as usize).unwrap())
            .collect::<Vec<_>>();
        if own {
            for r in &mut rows {
                if r.kind == BindingKind::Prop && r.id == PropId::SemanticTag as u16 {
                    r.expr = div;
                }
            }
        }
        if child {
            for id in [StyleId::GridRow, StyleId::GridColumn] {
                if !rows
                    .iter()
                    .any(|r| r.kind == BindingKind::Style && r.id == id as u16)
                {
                    rows.push(BindingsRow {
                        kind: BindingKind::Style,
                        id: id as u16,
                        expr: cell,
                        written: false,
                    });
                }
            }
        }
        bindings.extend(rows);
        p.nodes.to_mut()[i].bindings = BindingsRange {
            start,
            len: bindings.len() as u32 - start,
        };
    }
    *p.bindings.to_mut() = bindings;
    p.validate().map_err(|e| format!("{e:?}"))?;
    *plan = p;
    Ok(())
}

/// Select a default set from the trial app's manifest, scoped to this compile.
pub(crate) fn finish(plan: &mut Plan, root: Option<&std::path::Path>) -> Result<(), String> {
    aliases(plan)?;
    let arm = match root.map(|p| p.join("app.json")).filter(|p| p.is_file()) {
        None => Arm::C,
        Some(path) => {
            let bytes =
                std::fs::read(path).map_err(|e| format!("layout defaults manifest: {e}"))?;
            let manifest: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|e| format!("layout defaults manifest: {e}"))?;
            match manifest.get("layoutDefaults") {
                None => Arm::C,
                Some(value) if value == "C" => Arm::C,
                Some(value) if value == "D" => Arm::D,
                Some(_) => return Err("layoutDefaults must be C or D".into()),
            }
        }
    };
    *plan = apply(std::mem::take(plan), arm)?;
    Ok(())
}

fn conditional_minimum(b: &mut PlanBuilder, questions: &[(NodesId, Code, u8)]) -> Code {
    use exact_plan::{asm::Asm, Opcode, TypeKind};
    let mut a = Asm::new();
    let reject = a.label();
    let end = a.label();
    for &(node, body, kind) in questions {
        let owner = b.plan().node(node).arm;
        let ty = b.primitive(TypeKind::String);
        let derived = b.derive(
            &format!("__layout_discriminator_{}", b.plan().derives.len()),
            ty,
            body,
        );
        b.set_derive_unsettled(derived, owner);
        if kind == 0 {
            let accepted = a.label();
            for value in ["flex", "grid", "inline-flex", "inline-grid"] {
                let next = a.label();
                a.load_derive(derived)
                    .str(b.str(value))
                    .simple(Opcode::Eq)
                    .jump_if_false(next)
                    .jump(accepted);
                a.place(next);
            }
            a.jump(reject).place(accepted);
        } else {
            let next = a.label();
            a.load_derive(derived)
                .str(b.str(if kind == 1 { "absolute" } else { "none" }))
                .simple(Opcode::Eq)
                .jump_if_false(next)
                .jump(reject)
                .place(next);
        }
    }
    a.number(0.)
        .jump(end)
        .place(reject)
        .simple(Opcode::None)
        .place(end);
    b.code(a)
}
