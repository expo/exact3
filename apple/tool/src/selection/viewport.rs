use exact_plan::{BindingKind, Code, Plan};

pub fn viewport(plan: &Plan) -> bool {
    super::native_property(plan, &["viewportFit"])
        || reads_viewport(plan, |name| name == "devicePixelRatio")
        || uses_length(plan, |text| text == "-exact-hairline")
}

/// Only plans reading fold geometry, regions or keyboard state need FoldHost.
pub fn fold_env(plan: &Plan) -> bool {
    !plan.route_splits.is_empty()
        || reads_viewport(plan, |name| {
            matches!(
                name,
                "devicePosture"
                    | "horizontalViewportSegments"
                    | "verticalViewportSegments"
                    | "segments"
                    | "safeAreaTop"
                    | "safeAreaRight"
                    | "safeAreaBottom"
                    | "safeAreaLeft"
                    | "keyboardHeight"
            )
        })
        || uses_length(plan, |text| {
            text.contains("viewport-segment-")
                || text.contains("env(-exact-")
                || text.contains("-exact-safe-area-corners-inset-")
                || text.contains("-exact-layout-margins-inset-")
                || text.contains("-exact-layout-margins-corners-inset-")
                || text.contains("-exact-readable-content-inset-")
                || text.contains("-exact-readable-content-corners-inset-")
        })
}

fn reads_viewport(plan: &Plan, matches: fn(&str) -> bool) -> bool {
    plan.resources.iter().any(|res| {
        let ty = plan.type_(res.ty);
        plan.str(res.source) == "exactViewport"
            && ty.kind == exact_plan::TypeKind::Record
            && ty
                .fields
                .iter()
                .any(|id| matches(plan.str(plan.field(id).name)))
    })
}

fn uses_length(plan: &Plan, matches: fn(&str) -> bool) -> bool {
    plan.bindings
        .iter()
        .any(|b| b.kind == BindingKind::Style && code_pushes(plan, b.expr, matches))
}

fn code_pushes(plan: &Plan, code: Code, matches: fn(&str) -> bool) -> bool {
    use exact_plan::{Opcode, Operand};
    let bytes = &plan.code[code.offset as usize..(code.offset + code.len) as usize];
    let mut at = 0;
    while at < bytes.len() {
        let Some(op) = Opcode::from_wire(bytes[at]) else {
            return false;
        };
        at += 1;
        for operand in op.operands() {
            let width = match operand {
                Operand::U8 | Operand::Enum(_) => 1,
                Operand::U16 => 2,
                Operand::U32 | Operand::Str | Operand::Idx(_) => 4,
                Operand::F64 => 8,
            };
            if let (Operand::Str, Some(word)) = (operand, bytes.get(at..at + 4)) {
                let text = plan.str(exact_plan::StrId(u32::from_le_bytes(
                    word.try_into().unwrap(),
                )));
                if matches(text) {
                    return true;
                }
            }
            at = at.saturating_add(width);
        }
    }
    false
}
