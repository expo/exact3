//! Accessibility state and a progress bar's value, which a node's `Authored` row carries
//! (LLP 1172.023.000 R4). Read only for an app whose registry selects it (R11), so an
//! app that uses none links none of it.
use crate::*;
use exact_scene_schema::dom::PropList;
use exact_scene_schema::PropId;

/// The node's state bits and its progress value in millionths of its range (with the
/// `VALUED` bit). An `Access` for [`Facts::access`].
pub fn read(props: &PropList, kind: Kind) -> Refused<(u32, u32)> {
    let mut state = authored_state(props);
    let number = |id| props.str(id).map(|v| v.trim().parse::<f32>().ok().filter(|v| v.is_finite()));
    // HTML: a `progress` with a `value` is determinate; its value is clamped to 0..=max, and a
    // max that is absent or not positive is 1. ARIA: a progress bar's `aria-valuenow`, within
    // `aria-valuemin` (0) and `aria-valuemax` (100).
    let fraction = if kind == Kind::Progress {
        number(PropId::Value).map(|value| {
            let max = number(PropId::Max).flatten().filter(|m| *m > 0.).unwrap_or(1.);
            value.unwrap_or(0.).clamp(0., max) / max
        })
    } else {
        number(PropId::AccessibilityValueNow).map(|now| {
            let min = number(PropId::AccessibilityValueMin).flatten().unwrap_or(0.);
            let max = number(PropId::AccessibilityValueMax).flatten().unwrap_or(100.);
            let span = max - min;
            if span > 0. {
                (now.unwrap_or(min).clamp(min, max) - min) / span
            } else {
                0.
            }
        })
    };
    if fraction.is_some() {
        state |= state::VALUED;
    }
    let millionths = (fraction.unwrap_or(0.) * 1e6).round() as u32;
    Ok((state, millionths))
}
