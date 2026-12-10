use exact_kernel_style::StyleId;
use exact_plan::{BindingKind, Plan};
use std::path::Path;

fn compile(design: &str) -> Plan {
    let temp = tempfile::tempdir().unwrap();
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/forma-starter");
    for name in ["app.contract", "app.json"] {
        std::fs::copy(app.join(name), temp.path().join(name)).unwrap();
    }
    std::fs::write(temp.path().join("app.forma"), design).unwrap();
    let (plan, map) = contract::compile_path_all(&temp.path().join("app.contract"), true).unwrap();
    let map = map.unwrap();
    for (site, _) in rows(&plan) {
        assert!([12, 14, 16].contains(&map.node(site).unwrap().1 .0.line));
    }
    plan
}
fn rows(plan: &Plan) -> Vec<(usize, u16)> {
    plan.nodes
        .iter()
        .enumerate()
        .flat_map(|(i, n)| n.bindings.iter().map(move |b| (i, plan.binding(b))))
        .filter(|(_, b)| {
            b.kind == BindingKind::Style
                && [
                    StyleId::TextColor as u16,
                    StyleId::BorderRadiusTopLeft as u16,
                ]
                .contains(&b.id)
        })
        .map(|(i, b)| (i, b.id))
        .collect()
}
#[test]
fn starter_inherits_without_declarations_and_authored_dials_restore_them() {
    let source = include_str!("../../apps/forma-starter/app.forma");
    let inherited = compile(source);
    let authored = compile(
        &source
            .replace("color = inherit", "color = #123456")
            .replace("length = inherit", "length = 8px in 0px..24px"),
    );
    assert!(rows(&inherited).is_empty(), "{:?}", rows(&inherited));
    let authored_rows = rows(&authored);
    assert_eq!(authored_rows.len(), 6, "{authored_rows:?}");
    assert_eq!(
        authored_rows
            .iter()
            .map(|(i, _)| i)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        3
    );
    assert!(inherited.theme.is_empty());
    assert_eq!(authored.theme.len(), 2);
    assert!(authored_declarations(&authored));
    let properties = [
        StyleId::TextColor,
        StyleId::BorderRadiusTopLeft,
        StyleId::BorderRadiusTopRight,
        StyleId::BorderRadiusBottomLeft,
        StyleId::BorderRadiusBottomRight,
    ];
    let declarations = |p: &Plan| {
        p.bindings
            .iter()
            .filter(|b| {
                b.kind == BindingKind::Style && properties.iter().any(|p| *p as u16 == b.id)
            })
            .count()
    };
    assert_eq!(declarations(&inherited), 0);
    assert_eq!(declarations(&authored), 15);
    println!("starter: inherited {} bindings, authored {} bindings; source lines 12, 14 and 16 gain 15 color/radius declarations", inherited.bindings.len(), authored.bindings.len());
}

fn no_declarations(plan: &Plan) -> bool {
    rows(plan).is_empty() && plan.theme.is_empty()
}
fn authored_declarations(plan: &Plan) -> bool {
    rows(plan).len() == 6
        && plan.theme.len() == 2
        && [("control.accent", "#123456ff"), ("control.radius", "8px")]
            .iter()
            .all(|(name, value)| {
                plan.theme
                    .iter()
                    .any(|t| plan.str(t.name) == *name && plan.str(t.value) == *value)
            })
}

#[test]
fn seeded_inherited_accent_literal_roundness_zero_and_ignored_authorship_are_refused() {
    let source = include_str!("../../apps/forma-starter/app.forma");
    let inherited = compile(source);
    assert!(no_declarations(&inherited));
    let materialized_accent = compile(&source.replace("color = inherit", "color = #123456"));
    assert!(!no_declarations(&materialized_accent));
    let materialized_radius =
        compile(&source.replace("length = inherit", "length = 0px in 0px..24px"));
    assert!(!no_declarations(&materialized_radius));
    let authored = compile(
        &source
            .replace("color = inherit", "color = #123456")
            .replace("length = inherit", "length = 8px in 0px..24px"),
    );
    assert!(authored_declarations(&authored));
    assert!(!authored_declarations(&inherited));
    let mut ignored_value = authored.clone();
    ignored_value.theme[0].value = authored.theme[1].value;
    assert!(!authored_declarations(&ignored_value));
}
