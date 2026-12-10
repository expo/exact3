//! Synchronous viewport resources observe the destination record at the host's sample.
use super::{Plan, TypeKind, TypesId, Value};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

pub type Project = fn(&Plan, TypesId, [f32; 2]) -> Option<Value>;

pub(super) struct Samples {
    pub rows: Vec<usize>,
    pub points: [f32; 2],
    pub project: Project,
}

pub fn project(plan: &Plan, ty: TypesId, [width, height]: [f32; 2]) -> Option<Value> {
    let record = plan.type_(ty);
    if record.kind != TypeKind::Record {
        return None;
    }
    let fields = record
        .fields
        .iter()
        .map(|index| {
            let field = plan.field(index);
            let value = match plan.str(field.name) {
                "width" => Value::Number(width.into()),
                "height" => Value::Number(height.into()),
                "devicePixelRatio" => Value::NONE,
                "keyboardHeight" | "safeAreaTop" | "safeAreaRight" | "safeAreaBottom"
                | "safeAreaLeft" => Value::Number(0.),
                "prefersReducedMotion" | "prefersReducedTransparency" => Value::Bool(false),
                "prefersContrast" => Value::str("no-preference"),
                "prefersColorScheme" => Value::str("light"),
                "colorGamut" => Value::str("srgb"),
                "dynamicRange" => Value::str("standard"),
                "displayMode" => Value::str("browser"),
                "devicePosture" => Value::str("continuous"),
                "horizontalViewportSegments" | "verticalViewportSegments" => Value::Number(1.),
                "pointer" => Value::str("fine"),
                "hover" => Value::str("hover"),
                "update" => Value::str("fast"),
                "accessibilityTextSize" => {
                    if plan.type_(field.ty).kind == TypeKind::Bool {
                        Value::Bool(false)
                    } else if plan.type_(field.ty).kind == TypeKind::Number {
                        Value::Number(1.0)
                    } else {
                        Value::str("normal")
                    }
                }
                "gpuTier" => Value::str("unknown"),
                "segments" => Value::list(Vec::new()),
                _ => return None,
            };
            value.conforms(plan, field.ty).then_some(value)
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Value::record(fields))
}
