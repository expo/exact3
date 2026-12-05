//! A face-sensitive host makes inherited run fields observable on the default catalogue.
use super::*;
use exact_scene::text::{AxisOffer, Measurement};

struct Face(Option<&'static str>);
impl exact_scene::text::StyledPlatform for Face {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let run = &request.runs[0];
        let face = &run.style;
        let unit = 5.
            + [
                ("font-family", f32::from(face.font_family)),
                ("font-style", face.font_style as u32 as f32),
                ("font-variant-numeric", f32::from(face.font_variant_numeric)),
            ]
            .into_iter()
            .filter(|(name, _)| Some(*name) != self.0)
            .map(|(_, value)| value)
            .sum::<f32>();
        let width = match request.width {
            AxisOffer::Definite(w) => w,
            _ => f32::INFINITY,
        };
        Metrics::new((run.text.len() as f32 * unit).min(width), 12. + unit, 9.)
    }
}

fn compare_face(good: &Plan, frozen: Option<&'static str>) -> Result<Vec<bool>, String> {
    let host = exact_core_engine::HostInputs {
        platform: Box::new(Face(frozen)),
        ..measured()
    };
    let mut core = Host::new(CoreEngine::new(good, 7, host)?, good);
    let reference_host_inputs = exact_core_engine::HostInputs {
        platform: Box::new(Face(None)),
        ..measured()
    };
    let interim = CoreEngine::new(good, 7, reference_host_inputs).map_err(|e| format!("{e:?}"))?;
    let mut interim = Host::new(interim, good);
    let mut run = Run::default();
    open(&mut run, &mut core, &mut interim);
    let child = |a: &Snapshot, b: &Snapshot| {
        let heights = |s: &Snapshot| {
            s.tables()
                .items
                .into_iter()
                .filter(|n| n.node.kind != 0)
                .map(|n| n.node.height)
                .collect::<Vec<_>>()
        };
        let a = heights(a);
        let b = heights(b);
        assert_eq!(a.len(), b.len());
        assert!(!a.is_empty());
        a[0] == b[0]
    };
    let mut heights = vec![child(&core.scene, &interim.scene)];
    if good.actions.is_empty() {
        return Ok(heights);
    }
    for s in ["0", "1", "0"] {
        let event = |node| Event::Text {
            node,
            text: s.into(),
        };
        let (a, b) = (
            generated::find(&mut core, "label").ok_or("missing core label")?,
            generated::find(&mut interim, "label").ok_or("missing reference label")?,
        );
        let a = core.send(event(a));
        let b = interim.send(event(b));
        run.compare("face", "edit verdicts", a, b);
        run.checkpoint("face", &mut core, &mut interim);
        heights.push(child(&core.scene, &interim.scene));
    }
    if frozen.is_none() {
        assert!(run.class() < 2, "{:?}", run.other);
    }
    Ok(heights)
}

#[test]
fn a_measured_child_reads_each_face_value_and_refuses_a_frozen_parent() {
    for (name, first, next) in [
        ("font-style", "normal", "italic"),
        ("font-variant-numeric", "normal", "tabular-nums"),
    ] {
        let src = format!("component App\n  state active = false\n  action edit(v: string)\n    active = v != \"1\"\n  view\n    column align-items=\"start\" {name}=(active ? \"{next}\" : \"{first}\")\n      text \"sample\"\n      text \"override\" {name}=\"{first}\"\n      text \"edit\" testId=\"label\" input=edit\n");
        let good = contract::compile(&src).unwrap();
        assert_eq!(compare_face(&good, None).unwrap(), [true; 4]);
        assert_eq!(
            compare_face(&good, Some(name)).unwrap(),
            [true, false, true, false],
            "{name} child height"
        );
    }
    let src = "component App\n  view\n    column align-items=\"start\" font-family=\"monospace\"\n      text \"read the family\"\n";
    let good = contract::compile(src).unwrap();
    assert_eq!(compare_face(&good, None).unwrap(), [true]);
    assert_eq!(
        compare_face(&good, Some("font-family")).unwrap(),
        [false],
        "family child height"
    );
}

#[cfg(debug_assertions)]
#[test]
fn an_inherited_face_edit_visits_only_the_children_that_read_it() {
    for n in [2, 128] {
        let source = format!("component App\n  state active = false\n  action edit\n    active = not active\n  view\n    column font-style=(active ? \"italic\" : \"normal\")\n      text \"reads it\"\n{}",
            "      text \"own face\" font-style=\"normal\"\n".repeat(n));
        let plan = contract::compile(&source).unwrap();
        let mut session = exact_core_link::boot(
            &plan,
            1,
            Default::default(),
            exact_core_plan::StyleColumn::Web,
        )
        .unwrap();
        session.action(exact_plan::ActionsId(0), &[]).unwrap();
        assert_eq!(session.core().layout_counters().restyle_visits, 2);
    }
}
