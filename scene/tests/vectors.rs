#![cfg(exact_vectors)]
use exact_engine_api::host_seams::web_runtime::{WebDom as Kernel, WebRunner as Runner};
use exact_scene_images::*;
use exact_scene_schema::dom::Offer;

fn walk_svg(source: &str) -> Result<Tables, String> {
    let plan = contract::compile(source).unwrap();
    let mut runner =
        Runner::boot(plan, (), Kernel::with_monospace(), Default::default(), "/").unwrap();
    for root in runner.roots() {
        runner.kernel_mut().compute_layout(root, Offer::definite(390., 844.)).unwrap();
    }
    let vector_site = |id| Some(id);
    walk(runner.kernel(), &Facts { vector_site: Some(&vector_site), ..Facts::default() })
}

#[test]
fn vector_paint_accepts_label_roles_and_refuses_other_platform_roles() {
    // Default CanvasText and explicit -exact-label map to kind 0 (.label).
    for prefix in ["", "color=\"-exact-label\""] {
        let tables = walk_svg(&format!(
            "component App\n  view\n    column {prefix}\n      svg width=24 height=24 fill=\"none\" stroke=\"currentColor\"\n        path d=\"M0 0L24 24\"\n"
        ))
        .unwrap();
        assert_eq!(tables.sides.vectors.len(), 2);
        for (row, _) in tables.sides.vectors.values() {
            assert_eq!((row.current, row.light, row.dark), (0, 0, 0));
            assert_eq!((row.stroke, row.stroke_light, row.stroke_dark), (0, 0, 0));
        }
    }

    // Inherited non-label platform colour roles refuse instead of silently collapsing to .label.
    for role in ["AccentColor", "-exact-secondary-label", "-exact-link", "-exact-system-red"] {
        let err = walk_svg(&format!(
            "component App\n  view\n    column color=\"{role}\"\n      svg width=24 height=24 fill=\"none\" stroke=\"currentColor\"\n        path d=\"M0 0L24 24\"\n"
        ))
        .unwrap_err();
        assert!(err.contains("vector paint needs sRGB or light-dark colours"), "{role}: {err}");
    }

    // Dynamically bound non-label platform colour role on fill/stroke refuses loudly.
    let err = walk_svg(concat!(
        "component App\n",
        "  state danger = true\n",
        "  view\n",
        "    svg width=24 height=24\n",
        "      path d=\"M0 0L24 24\" fill=(danger ? \"-exact-system-red\" : \"gray\")\n",
    ))
    .unwrap_err();
    assert!(err.contains("vector paint needs sRGB or light-dark colours"), "{err}");

    // Bound sRGB and light-dark colours continue to publish kind 1 with their light/dark values.
    let tables = walk_svg(concat!(
        "component App\n",
        "  state danger = false\n",
        "  view\n",
        "    svg width=24 height=24\n",
        "      path d=\"M0 0L24 24\" fill=(danger ? \"-exact-system-red\" : \"light-dark(#112233,#aabbcc)\")\n",
    ))
    .unwrap();
    let path_paint = tables
        .sides
        .vectors
        .values()
        .map(|(row, _)| *row)
        .find(|row| row.fill == 1 && row.fill_light == 0x112233ff)
        .expect("path paint row");
    assert_eq!(path_paint.fill_dark, 0xaabbccff);
}
