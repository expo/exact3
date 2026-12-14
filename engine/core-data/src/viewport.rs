//! Synchronous viewport resources observe the destination record at the host's sample.
use super::{Plan, TypeKind, TypesId, Value};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_core::layout_seam::{LayoutEnv, SegmentRect, ViewportFold};

/// Complete host viewport sample observed synchronously by `exactViewport()`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub points: [f32; 2],
    pub safe_area: [f32; 4],
    /// Physical pixels per layout point, or zero when the host supplies no scale.
    pub display_scale: f32,
    pub keyboard_height: f32,
    pub fold: ViewportFold,
}

impl Default for Sample {
    fn default() -> Self {
        Self::from_points([0.0, 0.0])
    }
}

impl Sample {
    pub const fn from_points(points: [f32; 2]) -> Self {
        Self {
            points,
            safe_area: [0.0; 4],
            display_scale: 0.0,
            keyboard_height: 0.0,
            fold: ViewportFold::continuous(),
        }
    }

    pub const fn from_env(env: &LayoutEnv) -> Self {
        Self {
            points: env.viewport,
            safe_area: env.safe_area,
            display_scale: env.display_scale,
            keyboard_height: env.keyboard_height,
            fold: env.fold,
        }
    }
}

pub type Project = fn(&Plan, TypesId, &Sample) -> Option<Value>;

pub(super) struct Samples {
    pub rows: Vec<usize>,
    pub sample: Sample,
    pub project: Project,
}

fn project_segment(plan: &Plan, ty: TypesId, seg: SegmentRect) -> Option<Value> {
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
                "x" => Value::Number(f64::from(seg.x)),
                "y" => Value::Number(f64::from(seg.y)),
                "width" => Value::Number(f64::from(seg.width)),
                "height" => Value::Number(f64::from(seg.height)),
                _ => return None,
            };
            value.conforms(plan, field.ty).then_some(value)
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Value::record(fields))
}

fn project_segments(plan: &Plan, list_ty: TypesId, fold: &ViewportFold) -> Option<Value> {
    let list = plan.type_(list_ty);
    if list.kind != TypeKind::List {
        return None;
    }
    let elem = list.elem?;
    let mut items = Vec::with_capacity(usize::from(fold.segment_count));
    for &seg in fold.active_segments() {
        items.push(project_segment(plan, elem, seg)?);
    }
    Some(Value::list(items))
}

pub fn project(plan: &Plan, ty: TypesId, sample: &Sample) -> Option<Value> {
    let record = plan.type_(ty);
    if record.kind != TypeKind::Record {
        return None;
    }
    let [width, height] = sample.points;
    let [safe_top, safe_right, safe_bottom, safe_left] = sample.safe_area;
    let posture = if sample.fold.posture == 1 {
        "folded"
    } else {
        "continuous"
    };
    let fields = record
        .fields
        .iter()
        .map(|index| {
            let field = plan.field(index);
            let value = match plan.str(field.name) {
                "width" => Value::Number(width.into()),
                "height" => Value::Number(height.into()),
                "devicePixelRatio" if sample.display_scale > 0.0 => {
                    Value::some(Value::Number(sample.display_scale.into()))
                }
                "devicePixelRatio" => Value::NONE,
                "keyboardHeight" => Value::Number(f64::from(sample.keyboard_height)),
                "safeAreaTop" => Value::Number(f64::from(safe_top)),
                "safeAreaRight" => Value::Number(f64::from(safe_right)),
                "safeAreaBottom" => Value::Number(f64::from(safe_bottom)),
                "safeAreaLeft" => Value::Number(f64::from(safe_left)),
                "prefersReducedMotion" | "prefersReducedTransparency" => Value::Bool(false),
                "prefersContrast" => Value::str("no-preference"),
                "prefersColorScheme" => Value::str("light"),
                "colorGamut" => Value::str("srgb"),
                "dynamicRange" => Value::str("standard"),
                "displayMode" => Value::str("browser"),
                "devicePosture" => Value::str(posture),
                "horizontalViewportSegments" => Value::Number(f64::from(sample.fold.cols.max(1))),
                "verticalViewportSegments" => Value::Number(f64::from(sample.fold.rows.max(1))),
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
                "segments" => project_segments(plan, field.ty, &sample.fold)?,
                _ => return None,
            };
            value.conforms(plan, field.ty).then_some(value)
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Value::record(fields))
}
