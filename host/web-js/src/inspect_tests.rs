//! @ref LLP 1122 T2b — the JS target's inspect table says of each site what
//! the kernel's `DevStyleSnapshot` says of every view instantiated from it:
//! its type, the rows it sets with their values, sources and tokens, and the
//! regions above it.

use exact_core_engine::DevStyleSnapshot;
use exact_kernel::{StyleId, ViewId};
use exact_plan::{BindingKind, Plan};
use serde_json::Value as Json;

fn table_and_snapshot(dir: &std::path::Path) -> (Json, DevStyleSnapshot) {
    let plan = contract::compile_path(&dir.join("app.contract")).unwrap();
    let sites = crate::emit::Sites::new(&plan).unwrap();
    let table: Json = serde_json::from_str(&crate::inspect::table(&plan, &sites).unwrap()).unwrap();
    let snap = exact_core_engine::project_static_snapshot(&plan, &[]).unwrap();
    (table, snap)
}

/// The tuple index of `modes` (`[(axis, value)]`), as the engine numbers it:
/// the last axis the least significant.
fn tuple(table: &Json, modes: &[(String, String)]) -> usize {
    let mut t = 0;
    for axis in table["axes"].as_array().unwrap() {
        let values = axis[1].as_array().unwrap();
        let name = axis[0].as_str().unwrap();
        let v = modes
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
            .unwrap_or(values[0].as_str().unwrap());
        t = t * values.len() + values.iter().position(|x| x == v).unwrap_or(0);
    }
    t
}

/// Walk the plan's static region/arm ancestry for `site` (outermost first),
/// matching `inspect::table`'s `"c"` chain (`[region_id, arm_index_or_null]`).
fn site_chain(plan: &Plan, site: exact_plan::NodesId) -> Vec<(u64, Option<u64>)> {
    let mut chain = Vec::new();
    let mut node = Some(site);
    let mut arm = plan.node(site).arm;
    while let Some(a) = arm.or_else(|| node.and_then(|n| plan.node(n).arm)) {
        let arm_row = plan.arm(a);
        let region_id = arm_row.region;
        let region = plan.region(region_id);
        let arm_idx = if region.kind == exact_plan::RegionKind::Each {
            None
        } else {
            region.arms.iter().position(|id| id == a).map(|i| i as u64)
        };
        chain.push((u64::from(region_id.0), arm_idx));
        node = region.parent;
        arm = region.arm;
    }
    while let Some(n) = node {
        let row = plan.node(n);
        if row.arm.is_some() {
            let mut sub = site_chain(plan, n);
            sub.reverse();
            chain.extend(sub);
            break;
        }
        node = row.parent;
    }
    chain.reverse();
    chain
}

#[test]
fn every_views_own_rows_values_sources_and_tokens_are_its_sites_in_the_table() {
    check(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/theme"));
}

#[test]
fn a_site_in_rows_and_arms_names_the_regions_above_it() {
    let dir = std::env::temp_dir().join(format!("exact-web-js-inspect-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.contract"),
        "component App\n  state on = true\n  view\n    column gap=4\n      for x in [1, 2] key=x\n        if on\n          text `${x}` color=\"#336699\" font-weight=600\n        if not on\n          text \"off\"\n      text \"after\" padding=2\n",
    )
    .unwrap();
    check(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_relative_length_is_the_kernels_and_a_controls_start_stops_what_it_resets() {
    let dir = std::env::temp_dir().join(format!("exact-web-js-inspect-em-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.contract"),
        "component App\n  action go\n    let n = 1\n  view\n    column text-transform=\"uppercase\"\n      text \"big\" font-size=20 padding-left=\"1em\"\n      button \"Go\" press=go\n",
    )
    .unwrap();
    let (table, _) = table_and_snapshot(&dir);
    // The `em` length is read from the element; the plain one is not.
    let rows: Vec<&Json> = table["sites"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(|s| s["r"].as_array())
        .flatten()
        .collect();
    assert!(
        rows.iter()
            .any(|r| r["n"] == "padding_left" && r["u"] == true),
        "{rows:?}"
    );
    assert!(
        rows.iter()
            .any(|r| r["n"] == "font_size" && r["u"] == false),
        "{rows:?}"
    );
    check(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

fn check(dir: &std::path::Path) {
    let (table, snap) = table_and_snapshot(dir);
    let kernel = snap.kernel();
    let plan = snap.plan();
    let views: Vec<(ViewId, exact_plan::NodesId)> = kernel
        .preorder_where(&kernel.roots(), |_, _| true)
        .into_iter()
        .filter_map(|v| snap.view_site(v).map(|s| (v, s)))
        .collect();
    assert!(views.len() >= 4, "expected >=4 views, got {}", views.len());
    let mut checked = 0;
    for (view, site_id) in &views {
        let site = u64::from(site_id.0);
        let node = kernel.node(*view).unwrap();
        let entry = &table["sites"][site.to_string()];
        assert_eq!(
            node.node_type.name(),
            entry["t"].as_str().unwrap(),
            "site {site}"
        );

        let chain: Vec<(u64, Option<u64>)> = entry["c"].as_array().map_or(vec![], |c| {
            c.iter()
                .map(|s| (s[0].as_u64().unwrap(), s[1].as_u64()))
                .collect()
        });
        assert_eq!(chain, site_chain(plan, *site_id), "site {site}");

        let modes = snap.modes_of_view(snap.map_back(*view)).unwrap_or_default();
        let t = tuple(&table, &modes);
        let own: Vec<&Json> = entry["r"].as_array().map_or(vec![], |r| r.iter().collect());
        let site_row = plan.node(*site_id);
        let mut dynamic_rows = std::collections::BTreeSet::new();
        for b_id in site_row.bindings.iter() {
            let b = plan.binding(b_id);
            if b.kind == BindingKind::Style
                && !exact_plan::bytecode::is_literal(plan, plan.code(b.expr))
            {
                if let Some(sid) = StyleId::from_bit(u32::from(b.id)) {
                    dynamic_rows.insert(sid);
                }
            }
        }

        for r in &own {
            let name = r["n"].as_str().unwrap();
            let sid = StyleId::ALL
                .iter()
                .copied()
                .find(|s| s.name() == name)
                .unwrap_or_else(|| panic!("unknown StyleId {name}"));
            let is_dynamic = r["d"].as_bool().unwrap();
            assert_eq!(
                is_dynamic,
                dynamic_rows.contains(&sid),
                "site {site} {name}"
            );
            if !is_dynamic && !r["u"].as_bool().unwrap_or(false) {
                let mut buf = String::new();
                exact_kernel::row_json::row_json(sid, node.style.get(sid), &mut buf);
                let actual: Json = serde_json::from_str(&buf).unwrap();
                let v = &r["v"];
                let expected = v.get("tuples").map_or(v, |tuples| &tuples[t]);
                if node.style.mask.has(sid) {
                    assert_eq!(*expected, actual, "site {site} {name} in tuple {t}");
                }
            }
        }
        checked += 1;
    }
    assert!(checked >= 4);
}
