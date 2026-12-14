use exact_plan::Value;

/// Recheck the mounted branch at action delivery. A queued release can outlive an id or style change.
pub(super) fn height_release_allowed<const DATA: bool, const SELECT: u32>(
    session: &exact_core_plan::Session<DATA, SELECT>,
    handle: exact_core::SlotId,
) -> bool {
    use exact_core::scene_delta::columns::Value;

    let reader = session.reader();
    let Some(row) = reader.get(handle) else {
        return false;
    };
    let columns = row.properties.carried();
    match columns
        .as_ref()
        .and_then(|c| c.get(exact_schema::PropId::HeightDragFor as u16))
    {
        None => true,
        Some(Value::Str(name)) => height_owner(session.core(), &reader, row, name).is_some(),
        _ => false,
    }
}

fn height_owner(
    core: &exact_core::CoreSession,
    reader: &exact_core::scene_delta::ReaderProjection,
    mut row: exact_core::scene_delta::TextNode,
    name: &exact_core::scene_delta::Text,
) -> Option<exact_core::SlotId> {
    use exact_core::scene_delta::StringProperty;
    use exact_core::style_ir::{Display, StyleValue};

    if name.with_str(str::is_empty) {
        return None;
    }
    let handle = row.id;
    let mut owner = None;
    loop {
        let layout = row.layout?;
        if layout.display == Display::None
            || row.properties.flag(exact_schema::PropId::Disabled as u16) == Some(true)
        {
            return None;
        }
        if row.id != handle && row.properties.string(StringProperty::Id).as_ref() == Some(name) {
            if owner.is_some() {
                return None;
            }
            owner = Some(row.id);
        }
        let Some(parent) = layout.parent else { break };
        row = reader.get(parent)?;
    }
    let owner = owner?;
    let style = core.computed_style(owner)?;
    let points = match style.height {
        StyleValue::Length(units) => units as f32 / 64.,
        StyleValue::Points(bits) => f32::from_bits(bits),
        _ => return None,
    };
    (style.border_box && points.is_finite() && points >= 0.).then_some(owner)
}

pub(super) fn parse_core_gesture_commit(
    kind: exact_scene::NativeEvent,
    value: &str,
) -> Option<(exact_plan::EventKind, Vec<Value>)> {
    use exact_plan::EventKind;
    use exact_scene::NativeEvent;
    let pixel = |v: f64| v.is_finite() && (v as f32).is_finite();
    let parse_n = |s: &str, expected: usize| -> Option<Vec<f64>> {
        if s.len() > 256 {
            return None;
        }
        let mut out = Vec::with_capacity(expected);
        for part in s.split(',') {
            let v = part.parse::<f64>().ok()?;
            if !v.is_finite() {
                return None;
            }
            out.push(v);
        }
        (out.len() == expected).then_some(out)
    };
    match kind {
        NativeEvent::SwipeRight => value
            .is_empty()
            .then(|| (EventKind::Swiperight, Vec::new())),
        NativeEvent::SwipeLeft => value.is_empty().then(|| (EventKind::Swipeleft, Vec::new())),
        NativeEvent::DoubleTap => value.is_empty().then(|| (EventKind::Dblclick, Vec::new())),
        NativeEvent::LongPress => value.is_empty().then(|| (EventKind::Longpress, Vec::new())),
        #[cfg(exact_host_appkit)]
        NativeEvent::PointerDown | NativeEvent::PointerMove | NativeEvent::PointerUp => {
            let nums = parse_n(value, 7)?;
            let [x, y, client_x, client_y, pressure, buttons, flags] = nums[..] else {
                return None;
            };
            if !nums[..4].iter().copied().all(pixel)
                || !(0.0..=1.0).contains(&pressure)
                || !(0.0..=15.0).contains(&flags)
                || flags.fract() != 0.0
                || (buttons != 0.0 && buttons != 1.0)
            {
                return None;
            }
            let (event, button) = match kind {
                NativeEvent::PointerDown if buttons == 1.0 => (EventKind::Pointerdown, 0.0),
                NativeEvent::PointerMove => (EventKind::Pointermove, -1.0),
                NativeEvent::PointerUp if buttons == 0.0 => (EventKind::Pointerup, 0.0),
                _ => return None,
            };
            let modifier = |mask: u8| Value::Bool(flags as u8 & mask != 0);
            let record = Value::record(vec![
                Value::Number(x),
                Value::Number(y),
                Value::Number(button),
                Value::Number(buttons),
                Value::Number(pressure),
                Value::str("mouse"),
                Value::Number(1.0),
                Value::Number(client_x),
                Value::Number(client_y),
                modifier(1),
                modifier(2),
                modifier(4),
                modifier(8),
            ]);
            Some((event, vec![record]))
        }
        NativeEvent::PanCancel => value.is_empty().then(|| (EventKind::Pancancel, Vec::new())),
        NativeEvent::Pan | NativeEvent::PanRelease => {
            let nums = parse_n(value, 2)?;
            let event = if kind == NativeEvent::Pan {
                if !nums.iter().copied().all(pixel) {
                    return None;
                }
                EventKind::Pan
            } else {
                EventKind::Panrelease
            };
            Some((event, vec![Value::Number(nums[0]), Value::Number(nums[1])]))
        }
        NativeEvent::DetentRelease => {
            let nums = parse_n(value, 2)?;
            pixel(nums[0]).then(|| {
                (
                    EventKind::Detentrelease,
                    vec![Value::Number(nums[0]), Value::Number(nums[1])],
                )
            })
        }
        NativeEvent::HeightRelease => {
            let nums = parse_n(value, 2)?;
            (pixel(nums[0]) && nums[0] >= 0.0 && nums[0] <= f32::MAX as f64).then(|| {
                (
                    EventKind::Heightrelease,
                    vec![Value::Number(nums[0]), Value::Number(nums[1])],
                )
            })
        }
        NativeEvent::TransformGeometry => {
            let nums = parse_n(value, 4)?;
            nums.iter().all(|&n| pixel(n) && n >= 0.0).then(|| {
                (
                    EventKind::Transformgeometry,
                    nums.into_iter().map(Value::Number).collect(),
                )
            })
        }
        NativeEvent::TransformRelease => {
            let nums = parse_n(value, 6)?;
            (pixel(nums[0])
                && pixel(nums[1])
                && pixel(nums[2])
                && nums[2] > 0.0
                && (nums[2] as f32) > 0.0)
                .then(|| {
                    (
                        EventKind::Transformrelease,
                        nums.into_iter().map(Value::Number).collect(),
                    )
                })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_scene::NativeEvent;

    #[test]
    #[cfg(exact_host_appkit)]
    fn pointer_records_refuse_invalid_edges_and_coordinates() {
        use NativeEvent::{PointerDown, PointerMove, PointerUp};
        for (kind, payload) in [
            (PointerDown, "3,4,5,6,0,0,0"),
            (PointerUp, "3,4,5,6,0,1,0"),
            (PointerMove, "NaN,4,5,6,0,1,0"),
            (PointerMove, "3,4,5,6,1.5,1,0"),
            (PointerMove, "3,4,5,6,0,1,16"),
        ] {
            assert!(parse_core_gesture_commit(kind, payload).is_none());
        }
        assert!(parse_core_gesture_commit(PointerMove, "-120,4,5,6,0.5,1,3").is_some());
    }

    #[test]
    fn gesture_commit_core_parser_validates_domains_and_bounds() {
        assert_eq!(
            parse_core_gesture_commit(NativeEvent::TransformGeometry, "320,480,600,800"),
            Some((
                exact_plan::EventKind::Transformgeometry,
                [320., 480., 600., 800.].map(Value::Number).to_vec()
            ))
        );
        for invalid in ["0,-1,2,3", "1,2,3", "1,2,3,NaN", "1,2,3,4,5"] {
            assert_eq!(
                parse_core_gesture_commit(NativeEvent::TransformGeometry, invalid),
                None
            );
        }
        assert_eq!(
            parse_core_gesture_commit(NativeEvent::SwipeRight, ""),
            Some((exact_plan::EventKind::Swiperight, vec![]))
        );
        assert_eq!(
            parse_core_gesture_commit(NativeEvent::SwipeLeft, "extra"),
            None
        );
        assert_eq!(
            parse_core_gesture_commit(NativeEvent::DetentRelease, "-220,-12.5"),
            Some((
                exact_plan::EventKind::Detentrelease,
                vec![Value::Number(-220.0), Value::Number(-12.5)]
            ))
        );
        assert_eq!(
            parse_core_gesture_commit(NativeEvent::HeightRelease, "-1,0"),
            None
        );
        assert_eq!(
            parse_core_gesture_commit(NativeEvent::TransformRelease, "10,20,1.5,1,2,0.1"),
            Some((
                exact_plan::EventKind::Transformrelease,
                vec![
                    Value::Number(10.0),
                    Value::Number(20.0),
                    Value::Number(1.5),
                    Value::Number(1.0),
                    Value::Number(2.0),
                    Value::Number(0.1),
                ]
            ))
        );
        assert_eq!(
            parse_core_gesture_commit(NativeEvent::TransformRelease, "10,20,0,1,2,0.1"),
            None
        );
    }
}
