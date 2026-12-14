//! Observe the layout owner's rectangle without changing layout on a display tick.
use exact_motion::{Change, Engine, Property, Transition, Transitions, Value};

pub(crate) fn observe(
    engine: &mut Engine,
    node: u64,
    [x, y, width, height]: [f64; 4],
    timing: Option<Transition>,
) -> bool {
    if let Some(timing) = timing {
        if engine
            .set_layout_transition(node, &Transitions(vec![timing]))
            .is_err()
        {
            return false;
        }
    } else {
        engine.remove(node);
    }
    engine
        .observe(Change {
            node,
            property: Property::Layout,
            value: Value {
                x,
                y,
                z: width,
                w: height,
                oklab: false,
            },
            velocity: None,
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_motion::TransitionProperty;

    #[test]
    fn layout_interrupts_from_the_displayed_box_and_snaps_when_disabled() {
        let mut engine = Engine::new();
        let timing =
            || crate::gestures::android_transition(TransitionProperty::All, 0, 1., 0., [0.; 4]);
        let displayed = |engine: &Engine| {
            let v = engine.sampled_value(3, Property::Layout).unwrap();
            [v.x, v.y, v.z, v.w]
        };
        let a = [10., 20., 40., 20.];
        let b = [110., 60., 80., 40.];
        assert!(observe(&mut engine, 3, a, None));
        assert_eq!(displayed(&engine), a);
        assert!(observe(&mut engine, 3, b, timing()));
        engine.advance(0.5).unwrap();
        let mid = [60., 40., 60., 30.];
        assert_eq!(displayed(&engine), mid);
        assert!(observe(&mut engine, 3, a, timing()));
        assert_eq!(displayed(&engine), mid);
        engine.advance(0.75).unwrap();
        assert!(displayed(&engine)[0] < mid[0]);
        assert!(observe(&mut engine, 3, b, None));
        assert_eq!(displayed(&engine), b);
        assert!(!engine.is_active(3, Property::Layout));
        engine.remove(3);
        assert!(observe(&mut engine, 3, a, timing()));
        assert_eq!(displayed(&engine), a);
        assert!(engine.quiescent());
    }
}

#[cfg(all(test, exact_native, exact_android_canvas, exact_layout_motion))]
mod canvas {
    use crate::{FixedMeasure, Session};
    use exact_core_plan::AdmissionHost;
    use exact_engine_api::{SafeAreaInsets, Viewport};

    #[test]
    fn gated_leaf_layout_reaches_the_canvas_and_an_overlay_is_refused_at_its_binding() {
        let plan = contract::compile(
            r#"component App:
  state timed = true
  action stop:
    timed = false
  view:
    column:
      button width=80 height=32 press=stop aria-label="Stop"
      text "Hello" -exact-layout-transition=(timed ? "1s ease-in-out" : "none")
"#,
        )
        .unwrap();
        let mut session = Session::boot(
            &plan.encode(),
            1,
            Viewport {
                width: 390.,
                height: 844.,
                font: 16.,
            },
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let row = |bytes: &[u8]| {
            let start = bytes.windows(4).position(|x| x == b"MOTN").unwrap();
            let word = |index| {
                u32::from_le_bytes(bytes[start + index..start + index + 4].try_into().unwrap())
            };
            assert_eq!(word(4), 1);
            let flags = word(36);
            (
                word(8),
                flags,
                (flags & 2 != 0).then(|| (word(64), f32::from_bits(word(68)))),
            )
        };
        let (id, flags, curve) = row(session.take_delta().unwrap());
        assert_eq!((flags, curve), (2, Some((4, 1.))));
        assert!(session.acknowledge_in_flight());
        let snap = session.snapshot();
        let button = snap
            .all_reading_order()
            .into_iter()
            .find_map(|key| {
                let node = &snap.item(key)?.node;
                (node.flags & exact_scene::flag::PRESSABLE != 0).then_some((key, node.generation))
            })
            .unwrap();
        assert!(session.press(snap.header.revision, button.0, button.1, 100));
        let (retained, flags, timing) = row(session.take_delta().unwrap());
        assert_eq!((retained, flags, timing), (id, 2, Some((0, 0.))));

        let overlay = contract::compile(
            "component App:\n  view:\n    input aria-label=\"Title\" -exact-layout-transition=\"1s linear\"\n",
        )
        .unwrap();
        let mut sites = Vec::new();
        let admission = exact_core_link::DYNAMIC
            .admit_on(AdmissionHost::AndroidCanvas, &overlay, |site, key| {
                if key == "value.style.layout_transition" {
                    sites.push(site);
                }
            })
            .unwrap();
        assert_eq!(
            admission.missing.get("value.style.layout_transition"),
            Some(&1)
        );
        assert!(matches!(
            sites.as_slice(),
            [exact_core_plan::AdmissionSite::Binding(_)]
        ));
    }
}
