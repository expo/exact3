use super::*;
use crate::test_dom::TestDom as WebDom;
use exact_engine_api::host_seams::web_runtime::DomOp as Op;
use exact_scene_schema::NodeType;
use exact_style_api::css::{StyleProps, StyleValue};
use std::time::Instant;

#[test]
fn scoped_tint_visits_only_the_ancestors_until_a_declaration() {
    for depth in [8, 64] {
        let mut kernel = WebDom::with_monospace();
        let mut ops = Vec::new();
        for id in 1..=depth + 1 {
            ops.push(Op::CreateView { id, node_type: NodeType::View });
            if id > 1 {
                ops.push(Op::SetChildren { id: id - 1, children: vec![id] });
            }
        }
        let mut patch = StyleProps::default();
        patch.set_dynamic(StyleId::AccentColor, &StyleValue::Text("#a92d21".into())).unwrap();
        let authored = patch.accent_color;
        ops.push(Op::SetStyle { id: 1, patch: Box::new(patch) });
        ops.push(Op::AttachRoot { id: 1 });
        kernel.commit(&ops).unwrap();
        let leaf = SceneDom::node(&kernel, depth + 1).unwrap();
        let accent = ColorValue::Role(exact_style_api::css::roles::accent());
        let sample = |reads_per_parent| {
            let start = Instant::now();
            let mut reads = 0;
            let ink = scope_colour(leaf, accent, |owner| {
                let mut next = None;
                for _ in 0..reads_per_parent {
                    reads += 1;
                    next = owner.parent.and_then(|id| SceneDom::node(&kernel, id));
                }
                next
            });
            (ink, reads, start.elapsed())
        };
        let measured = sample(1);
        let seed = sample(2);
        let passes = |(ink, reads, _)| ink == authored && reads <= depth;
        eprintln!("{depth} ancestors: {measured:?}; repeated reads: {seed:?}");
        assert!(passes(measured));
        assert!(!passes(seed));
        let dropped = scope_colour(leaf, accent, |_| None);
        assert!(!passes((dropped, 0, std::time::Duration::ZERO)));
    }
}

#[test]
fn scoped_tint_uses_the_native_fallback_for_a_wide_accent() {
    let mut kernel = WebDom::with_monospace();
    let mut patch = StyleProps::default();
    patch
        .set_dynamic(
            StyleId::AccentColor,
            &StyleValue::Text(
                "light-dark(color(display-p3 0.9 0.1 0.1), color(display-p3 1 0.5 0.4))".into(),
            ),
        )
        .unwrap();
    let authored = patch.accent_color.unwrap();
    assert!(matches!(authored, ColorValue::Wide(_)));
    kernel
        .commit(&[
            Op::CreateView { id: 1, node_type: NodeType::View },
            Op::SetStyle { id: 1, patch: Box::new(patch) },
            Op::AttachRoot { id: 1 },
        ])
        .unwrap();
    let accent = ColorValue::Role(exact_style_api::css::roles::accent());
    let shown = scoped_tint(&kernel, &SceneDom::node(&kernel, 1).unwrap(), accent);
    assert_eq!(shown, Some(authored.fallback()));
}

#[test]
fn ancestor_accent_change_touches_descendant_past_tint_role_and_updates_scoped_tint() {
    let mut kernel = WebDom::with_monospace();
    let accent_op = |id, value: &str| {
        let mut patch = StyleProps::default();
        patch.set_dynamic(StyleId::AccentColor, &StyleValue::Text(value.into())).unwrap();
        Op::SetStyle { id, patch: Box::new(patch) }
    };
    kernel
        .commit(&[
            Op::CreateView { id: 1, node_type: NodeType::View },
            Op::CreateView { id: 2, node_type: NodeType::View },
            Op::CreateView { id: 3, node_type: NodeType::Canvas },
            Op::SetChildren { id: 1, children: vec![2] },
            Op::SetChildren { id: 2, children: vec![3] },
            Op::AttachRoot { id: 1 },
            accent_op(1, "#a92d21"),
            accent_op(2, "AccentColor"),
            accent_op(3, "AccentColor"),
        ])
        .unwrap();
    let accent = ColorValue::Role(exact_style_api::css::roles::accent());
    let before = scoped_tint(&kernel, &SceneDom::node(&kernel, 3).unwrap(), accent).unwrap();
    assert_eq!(before.resolve(false).0, 0xa92d_21ff);

    let receipt = kernel.commit(&[accent_op(1, "#0055ff")]).unwrap();
    let canvas_key = kernel.node(3).unwrap().key;
    assert!(receipt.touched.contains(&canvas_key));
    let after = scoped_tint(&kernel, &SceneDom::node(&kernel, 3).unwrap(), accent).unwrap();
    assert_eq!(after.resolve(false).0, 0x0055_ffff);
}
