//! A stroke's centreline and the outlines expanded from it. A stroke is
//! cut once, dashed or not; its outline and its shadow's come from that
//! one cut (LLP 1187 D5).
use crate::dashes::{Centreline, Pattern as DashPattern, Refusal, Stroke};
use crate::shapes::{dot, polyline, zero_length};
use crate::translate::{CanvasError, spent};
use exact_gpu_painter::{Allowance, Path, StrokeStyle, Transform, stroke_within};
use std::sync::Arc;

/// A solid stroke's centreline: `path`, in stroke space under `t`.
pub(crate) fn undashed(
    path: &Path,
    t: Transform,
    left: &mut Allowance,
) -> Result<Centreline, CanvasError> {
    let centerline = path
        .user_contours_within(t, left)
        .map_err(spent("a stroke centerline"))?;
    let (runs, dots) = zero_length(centerline);
    Ok(Centreline { runs, dots })
}

/// A dashed stroke's centreline: the one cut of it.
pub(crate) fn dashed(
    dash: &dyn DashPattern,
    stroke: &Stroke<'_>,
    left: &mut Allowance,
) -> Result<Centreline, CanvasError> {
    dash.cut(stroke, left).map_err(|refusal| match refusal {
        Refusal::Transitions => CanvasError::Unsupported("setLineDash stroke complexity"),
        Refusal::Exhausted => CanvasError::Exhausted("a dashed stroke outline"),
    })
}

/// A stroke's device outlines from the one cut of its centreline: under
/// `shape`, and under `shadow`, each where it is asked for.
pub(crate) fn outlines(
    style: StrokeStyle,
    dashes: bool,
    cut: Centreline,
    shape: Option<Transform>,
    shadow: Option<Transform>,
    left: &mut Allowance,
) -> Result<[Option<Arc<Path>>; 2], CanvasError> {
    let what = match dashes {
        true => "a dashed stroke outline",
        false => "a stroke outline",
    };
    let expand = |cut: Centreline, t: Transform, left: &mut Allowance| {
        let mut outline = stroke_within(cut.runs, style, t, left).map_err(spent(what))?;
        for p in cut.dots {
            outline.extend(dot(p, style, t, left).map_err(spent(what))?);
        }
        Ok::<_, CanvasError>(Some(Arc::new(polyline(&outline))))
    };
    Ok(match (shape, shadow) {
        (Some(shape), Some(shadow)) => {
            let again = cut.again(left).map_err(spent(what))?;
            [expand(again, shape, left)?, expand(cut, shadow, left)?]
        }
        (Some(shape), None) => [expand(cut, shape, left)?, None],
        (None, Some(shadow)) => [None, expand(cut, shadow, left)?],
        (None, None) => [None, None],
    })
}
