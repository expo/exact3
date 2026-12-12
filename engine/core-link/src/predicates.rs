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

/// Whether `p` declares any `href` property binding that can resolve to an external URL
/// (matching `core-engine` `publication.rs`: non-empty and not a single-leading-slash app path).
pub fn plan_uses_hrefs(p: &Plan) -> bool {
    let href = exact_kernel_style::generated::PropId::Href as u16;
    p.bindings.iter().any(|b| {
        if b.kind != exact_plan::BindingKind::Prop || b.id != href {
            return false;
        }
        let mut may_be_external = false;
        let closed = exact_core_plan::closed_words(p, &b, |val| {
            if !val.is_empty() && (!val.starts_with('/') || val.starts_with("//")) {
                may_be_external = true;
            }
        });
        !closed || may_be_external
    })
}

fn dataset_has_unconditional_gesture(p: &Plan, b: &exact_plan::BindingsRow) -> bool {
    use exact_plan::Opcode;
    let Ok(ops) = exact_plan::bytecode::instructions(p.read_code(p.code(b.expr)).0)
        .collect::<Result<Vec<_>, _>>()
    else {
        return false;
    };
    let [key_op, val_op, build_op, ret_op] = ops.as_slice() else {
        return false;
    };
    if ret_op.op != Opcode::Return
        || build_op.op != Opcode::NativeProps
        || build_op.args[0] != 1
        || key_op.op != Opcode::Str
        || val_op.op != Opcode::Str
    {
        return false;
    }
    let Some(key_id) = usize::try_from(key_op.args[0]).ok() else {
        return false;
    };
    let Some(val_id) = usize::try_from(val_op.args[0]).ok() else {
        return false;
    };
    let Some(key) = p.strings.get(key_id) else {
        return false;
    };
    let Some(val) = p.strings.get(val_id) else {
        return false;
    };
    key == "exact-gesture" && !val.trim().is_empty()
}

/// Whether `p` declares any non-`"none"` `translate` binding on a node not guaranteed to be
/// gesture-owned (`PropId::Dataset` unconditionally setting only `"exact-gesture"`).
///
/// Mirrors `core-engine` `publication.rs`: gesture-owned nodes do not project into `Table::Transform`.
pub fn plan_uses_standalone_translate(p: &Plan) -> bool {
    use exact_kernel_style::StyleId;
    let tx = StyleId::Translate as u16;
    let tx_pct = StyleId::TranslatePercent as u16;
    let tx_z = StyleId::TranslateZ as u16;
    let dataset = exact_kernel_style::generated::PropId::Dataset as u16;
    let none_code = [
        exact_plan::Opcode::None as u8,
        exact_plan::Opcode::Return as u8,
    ];
    p.nodes.iter().any(|node| {
        let has_gesture = node
            .bindings
            .iter()
            .map(|bid| p.binding(bid))
            .filter(|b| b.kind == exact_plan::BindingKind::Prop && b.id == dataset)
            .last()
            .is_some_and(|b| dataset_has_unconditional_gesture(p, &b));
        if has_gesture {
            return false;
        }
        node.bindings.iter().any(|bid| {
            let b = p.binding(bid);
            if b.kind != exact_plan::BindingKind::Style
                || (b.id != tx && b.id != tx_pct && b.id != tx_z)
            {
                return false;
            }
            if p.code(b.expr) == none_code {
                return false;
            }
            if let Some(val) = exact_core_plan::literal_value(p, &b) {
                if matches!(val, exact_plan::Value::Option(None)) {
                    return false;
                }
                if let Some(text) = val.as_str() {
                    let t = text.trim();
                    return !t.is_empty()
                        && !t.eq_ignore_ascii_case("none")
                        && !t.eq_ignore_ascii_case("unset")
                        && !t.eq_ignore_ascii_case("initial");
                }
                return true;
            }
            true
        })
    })
}
