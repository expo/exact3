//! The scene's table is total against what the compiler lowers (LLP 1172.023.000 R1): every
//! role a node can carry after lowering and every kind of node the walk can be handed has a
//! row, or a reasoned exclusion in the one list below. Every gap is reported in one run.
//!
//! The source of each declaration:
//! - roles: the kernel schema's `ariaRoles` (`exact_kernel::ARIA_ROLES`), the concrete roles
//!   the compiler admits in `role=` (computed roles take any of them at run time), which also
//!   holds every role the lowering and the runner write themselves;
//! - kinds: every kernel node type (`NodeType::ALL`), and for `Control`, every control kind
//!   the kernel tells apart (`ControlKind`).
use exact_scene::{NodeType, ARIA_ROLES};
use exact_scene_schema::controls::ControlKind;
use serde_json::Value;

/// Every control kind. The match makes a new kernel control kind a compile error here.
const CONTROLS: [ControlKind; 12] = {
    use ControlKind::*;
    [
        Checkbox,
        Switch,
        Radio,
        File,
        Select,
        Range,
        Date,
        Time,
        DateTimeLocal,
        Button,
        Progress,
        ProgressBar,
    ]
};
#[allow(dead_code)]
fn every_control_kind_is_listed(k: ControlKind) {
    use ControlKind::*;
    match k {
        Checkbox | Switch | Radio | File | Select | Range | Date | Time | DateTimeLocal
        | Button | Progress | ProgressBar => {}
    }
}

/// What the scene leaves out on purpose, each with why: (`role` or `kind`, name, reason); a
/// name ending in `*` names every declared one it begins. The census accepts nothing else
/// without a row, and the walk refuses an excluded one by name.
const EXCLUDED: &[(&str, &str, &str)] = &[(
    "role",
    "doc-*",
    "DPUB-ARIA's roles mark a digital publication's parts. No app here is one, and their \
     41 spellings would cost every device 526 bytes the role table reads by (P9): the walk \
     refuses one by name until a publication reader needs them",
)];

/// The scene table's spelling of what a declaration names: a role by its ARIA name, a kind by
/// its node type, or `Control:<ControlKind>`.
fn declared() -> Vec<(&'static str, String)> {
    let roles = ARIA_ROLES.iter().map(|r| ("role", r.to_string()));
    let kinds = NodeType::ALL.into_iter().flat_map(|t| match t {
        NodeType::Control => CONTROLS.iter().map(|c| format!("Control:{c:?}")).collect(),
        t => vec![format!("{t:?}")],
    });
    roles.chain(kinds.map(|k| ("kind", k))).collect()
}

/// Each declared role or kind with neither a row in `table` nor an exclusion, and each
/// exclusion that names nothing declared or something that has a row.
fn census(table: &Value, excluded: &[(&str, &str, &str)]) -> Vec<String> {
    let rows = |key: &str| table[key].as_array().unwrap().clone();
    let roles: Vec<String> = rows("roles")
        .iter()
        .flat_map(|r| {
            let aliases = r["aliases"].as_array().cloned().unwrap_or_default();
            let aliases = aliases.into_iter().map(|a| a.as_str().unwrap().to_string());
            std::iter::once(r["name"].as_str().unwrap().to_string()).chain(aliases)
        })
        .collect();
    let kinds: Vec<String> = rows("kinds")
        .iter()
        .flat_map(|k| k["from"].as_array().unwrap().clone())
        .map(|f| f.as_str().unwrap().to_string())
        .collect();
    let has = |what: &str, name: &str| match what {
        "role" => roles.iter().any(|r| r == name),
        _ => kinds.iter().any(|k| k == name),
    };
    let declared = declared();
    let names =
        |n: &str, name: &str| n.strip_suffix('*').map_or(n == name, |p| name.starts_with(p));
    let mut missing = vec![];
    for (what, name) in &declared {
        let excluded = excluded.iter().any(|(w, n, _)| w == what && names(n, name));
        if !has(what, name) && !excluded {
            missing.push(format!("{what} `{name}` has no scene row and no exclusion"));
        }
    }
    for (what, name, why) in excluded {
        if why.trim().is_empty() {
            missing.push(format!("{what} `{name}` is excluded without a reason"));
        }
        let declared = declared.iter().filter(|(w, n)| w == what && names(name, n));
        if declared.clone().count() == 0 || declared.clone().any(|(w, n)| has(w, n)) {
            missing.push(format!("{what} `{name}` is excluded but has a row or is not declared"));
        }
    }
    missing
}

fn table() -> Value {
    serde_json::from_str(include_str!("../tables/scene.json")).unwrap()
}

#[test]
fn every_lowered_role_and_kind_has_a_scene_row() {
    let missing = census(&table(), EXCLUDED);
    let (roles, kinds) = (ARIA_ROLES.len(), declared().len() - ARIA_ROLES.len());
    println!("census: {roles} roles and {kinds} kinds declared; {} without a row", missing.len());
    assert!(missing.is_empty(), "{} gaps:\n{}", missing.len(), missing.join("\n"));
}

/// Seeded (LLP 1177.010 W1): the census refuses a table missing the rows each app met, all at
/// once, and an exclusion with no reason.
#[test]
fn seeded_rows_removed_from_the_table_are_each_reported() {
    let mut t = table();
    let roles = t["roles"].as_array_mut().unwrap();
    roles.retain(|r| !matches!(r["name"].as_str(), Some("tabpanel" | "listitem")));
    let kinds = t["kinds"].as_array_mut().unwrap();
    for k in kinds.iter_mut() {
        k["from"].as_array_mut().unwrap().retain(|f| f != "Canvas");
    }
    let missing = census(&t, &[("role", "tabpanel", "")]);
    for gap in [
        "role `listitem` has no scene row and no exclusion",
        "kind `Canvas` has no scene row and no exclusion",
        "role `tabpanel` is excluded without a reason",
    ] {
        assert!(missing.iter().any(|m| m == gap), "the census missed {gap:?}: {missing:?}");
    }
}
