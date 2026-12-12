//! Plan-level capability predicates shared across build tools and `exact-core-link` (`P9`).

use exact_plan::{Plan, Value};

fn plan_uses_command(p: &Plan, matches_name: impl Fn(&str) -> bool) -> bool {
    let mut found = false;
    p.each_code(&mut |row| {
        if found || row.len == 0 {
            return;
        }
        let mut bytes = p.code(row);
        while let Some((&tag, rest)) = bytes.split_first() {
            let Some(op) = exact_plan::Opcode::from_wire(tag) else {
                break;
            };
            bytes = rest;
            let mut first_str = None;
            for (idx, operand) in op.operands().iter().enumerate() {
                let width = match operand {
                    exact_plan::Operand::U8 | exact_plan::Operand::Enum(_) => 1,
                    exact_plan::Operand::U16 => 2,
                    exact_plan::Operand::U32
                    | exact_plan::Operand::Str
                    | exact_plan::Operand::Idx(_) => 4,
                    exact_plan::Operand::F64 => 8,
                };
                if bytes.len() < width {
                    return;
                }
                if idx == 0 && matches!(operand, exact_plan::Operand::Str) {
                    first_str = Some(u32::from_le_bytes(bytes[..4].try_into().unwrap()));
                }
                bytes = &bytes[width..];
            }
            if op == exact_plan::Opcode::Command {
                if let Some(sid) = first_str {
                    if matches_name(p.str(exact_plan::StrId(sid))) {
                        found = true;
                        return;
                    }
                }
            }
        }
    });
    found
}

/// Whether `p` declares any active `backgroundMaterial`, `glassGroup`, `glassInteractive`,
/// `-exact-glass-tint`, or `buttonStyle` binding (`LLP 1053.000`, `LLP 1069.011`).
pub fn plan_uses_material(p: &Plan) -> bool {
    use exact_kernel_style::generated::{PropId, StyleId};
    use exact_plan::BindingKind;
    let is_active_material = |name: &str| exact_kernel_style::generated::material(name).is_some();
    let is_active_button_style =
        |name: &str| exact_kernel_style::generated::button_style(name).is_some();
    let is_active_glass_tint = |text: &str| {
        let t = text.trim();
        !t.is_empty()
            && !t.eq_ignore_ascii_case("none")
            && !t.eq_ignore_ascii_case("unset")
            && !t.eq_ignore_ascii_case("initial")
    };
    let is_literal_none = |b: &exact_plan::BindingsRow| {
        p.code(b.expr)
            == [
                exact_plan::Opcode::None as u8,
                exact_plan::Opcode::Return as u8,
            ]
    };
    let word_binding_active = |b: &exact_plan::BindingsRow, pred: fn(&str) -> bool| -> bool {
        if is_literal_none(b) {
            return false;
        }
        if let Some(val) = exact_core_plan::literal_value(p, b) {
            return val.as_str().is_some_and(pred);
        }
        let mut active = false;
        let closed = exact_core_plan::closed_words(p, b, |w| active |= pred(w));
        !closed || active
    };
    p.bindings.iter().any(|b| match b.kind {
        BindingKind::Prop => match PropId::from_wire(b.id) {
            Some(PropId::BackgroundMaterial) => word_binding_active(&b, is_active_material),
            Some(PropId::GlassGroup) => {
                if is_literal_none(&b) {
                    false
                } else {
                    match exact_core_plan::literal_value(p, &b) {
                        Some(Value::Number(n)) => n.is_finite(),
                        Some(_) => false,
                        None => true,
                    }
                }
            }
            Some(PropId::GlassInteractive) => {
                if is_literal_none(&b) {
                    false
                } else {
                    match exact_core_plan::literal_value(p, &b) {
                        Some(Value::Bool(v)) => v,
                        Some(_) => false,
                        None => true,
                    }
                }
            }
            Some(PropId::ButtonStyle) => word_binding_active(&b, is_active_button_style),
            _ => false,
        },
        BindingKind::Style => {
            b.id == StyleId::GlassTint as u16 && word_binding_active(&b, is_active_glass_tint)
        }
    })
}

/// Whether `p` invokes any host command (`setScheme`, `focus`, `blur`) that requires the
/// `HOST_COMMANDS` selection bit (`LLP 1258.001` D3, `P9` `+0 B` on `apps/hello`).
pub fn plan_uses_host_commands(p: &Plan) -> bool {
    plan_uses_command(p, |name| matches!(name, "setScheme" | "focus" | "blur"))
}

/// Whether `p` invokes `setScheme(...)`.
pub fn plan_uses_set_scheme(p: &Plan) -> bool {
    plan_uses_command(p, |name| name == "setScheme")
}

/// Whether `p` invokes `openWindow(...)`.
pub fn plan_uses_open_window(p: &Plan) -> bool {
    plan_uses_command(p, |name| name == "openWindow")
}

/// Whether `p` declares any `color-scheme` binding (`Table::ColourScope` scheme override).
pub fn plan_uses_color_scheme(p: &Plan) -> bool {
    let color_scheme = exact_kernel_style::StyleId::ColorScheme as u16;
    p.bindings
        .iter()
        .any(|b| b.kind == exact_plan::BindingKind::Style && b.id == color_scheme)
}

/// Whether `p` declares any `<dialog>`, `role="alertdialog"`, `popover`, `commandfor`,
/// `popovertarget`, or imperative `showModal`/`close` dialog commands (`P9`, `P11`).
pub fn plan_uses_dialogs(p: &Plan) -> bool {
    exact_core_plan::dialog_commands_required(p) || exact_core_plan::needs_dialogs(p)
}

/// Whether `p` declares any `Video` node (excluding `<audio>`, which carries `SemanticTag = "audio"`).
pub fn plan_uses_video(p: &Plan) -> bool {
    let video_type = exact_kernel_style::generated::NodeType::Video as u8;
    let semantic_tag = exact_kernel_style::generated::PropId::SemanticTag as u16;
    p.nodes.iter().any(|n| {
        if n.node_type != video_type {
            return false;
        }
        let is_audio = n.bindings.iter().any(|id| {
            let b = p.binding(id);
            b.kind == exact_plan::BindingKind::Prop
                && b.id == semantic_tag
                && exact_core_plan::direct(p.code(b.expr), exact_plan::Opcode::Str)
                    .is_some_and(|s| p.str(exact_plan::StrId(s)) == "audio")
        });
        !is_audio
    })
}

/// Whether `p` declares any `NativeView` node (app-owned or package-owned custom view).
pub fn plan_uses_native_views(p: &Plan) -> bool {
    let native_view = exact_kernel_style::generated::NodeType::NativeView as u8;
    p.nodes.iter().any(|n| n.node_type == native_view)
}

/// Whether `p` places any `NativeView` inside (or directly as) a `<dialog>`, `popover`, or
/// `role="alertdialog"`, traversing nested regions, component definitions/uses, and slots
/// fail-closed (`P13`).
pub fn plan_has_native_view_in_dialog(p: &Plan) -> bool {
    use std::collections::{BTreeMap, BTreeSet};

    let native_view = exact_kernel_style::generated::NodeType::NativeView as u8;
    let semantic_tag = exact_kernel_style::generated::PropId::SemanticTag as u16;
    let popover = exact_kernel_style::generated::PropId::Popover as u16;
    let role = exact_kernel_style::generated::PropId::AccessibilityRole as u16;
    let is_dialog_root = |n: &exact_plan::NodesRow| {
        n.bindings.iter().any(|id| {
            let b = p.binding(id);
            if b.kind != exact_plan::BindingKind::Prop {
                return false;
            }
            if b.id == popover {
                return true;
            }
            if b.id == semantic_tag {
                let mut is_dlg = false;
                let closed = exact_core_plan::closed_words(p, &b, |w| is_dlg |= w == "dialog");
                return !closed || is_dlg;
            }
            if b.id == role {
                let mut is_alert = false;
                let closed =
                    exact_core_plan::closed_words(p, &b, |w| is_alert |= w == "alertdialog");
                return !closed || is_alert;
            }
            false
        })
    };

    let mut carrier_to_def: BTreeMap<exact_plan::RegionsId, usize> = BTreeMap::new();
    for (i, d) in p.component_defs.iter().enumerate() {
        carrier_to_def.insert(p.arm(d.arm).region, i);
    }
    let mut def_to_uses: Vec<Vec<(Option<exact_plan::NodesId>, Option<exact_plan::ArmsId>)>> =
        vec![Vec::new(); p.component_defs.len()];
    for u in &p.component_uses {
        if let Some(list) = def_to_uses.get_mut(u.def.0 as usize) {
            list.push((u.parent, u.arm));
        }
    }
    let mut def_to_slots: Vec<Vec<(Option<exact_plan::NodesId>, Option<exact_plan::ArmsId>)>> =
        vec![Vec::new(); p.component_defs.len()];
    for sl in &p.component_slots {
        if let Some(list) = def_to_slots.get_mut(sl.def.0 as usize) {
            list.push((sl.parent, sl.arm));
        }
    }
    let mut slot_region_to_use: BTreeMap<exact_plan::RegionsId, exact_plan::ComponentUsesId> =
        BTreeMap::new();
    for uf in &p.component_use_frames {
        if let Some(arm) = uf.slot_arm {
            slot_region_to_use.insert(p.arm(arm).region, uf.use_id);
        }
    }

    const MAX_WALK_STEPS: usize = 4096;
    p.nodes.iter().any(|n| {
        if n.node_type != native_view {
            return false;
        }
        if is_dialog_root(&n) {
            return true;
        }
        let mut stack = vec![(n.parent, n.arm)];
        let mut visited_nodes: BTreeSet<exact_plan::NodesId> = BTreeSet::new();
        let mut visited_regions: BTreeSet<exact_plan::RegionsId> = BTreeSet::new();
        let mut steps = 0usize;
        while let Some((parent, arm)) = stack.pop() {
            if steps >= MAX_WALK_STEPS {
                return true;
            }
            steps += 1;
            if let Some(pid) = parent {
                if !visited_nodes.insert(pid) {
                    continue;
                }
                let row = p.node(pid);
                if is_dialog_root(&row) {
                    return true;
                }
                stack.push((row.parent, row.arm));
            } else if let Some(aid) = arm {
                let rid = p.arm(aid).region;
                if !visited_regions.insert(rid) {
                    continue;
                }
                let region = p.region(rid);
                if region.parent.is_some() || region.arm.is_some() {
                    stack.push((region.parent, region.arm));
                }
                if let Some(&def_idx) = carrier_to_def.get(&rid) {
                    for &site in &def_to_uses[def_idx] {
                        stack.push(site);
                    }
                }
                if let Some(&use_id) = slot_region_to_use.get(&rid) {
                    let u = p.component_use(use_id);
                    stack.push((u.parent, u.arm));
                    if let Some(slots) = def_to_slots.get(u.def.0 as usize) {
                        for &site in slots {
                            stack.push(site);
                        }
                    }
                }
            }
        }
        false
    })
}
