//! @ref LLP 1122 T2b — the JS target's inspect table says of each site what
//! the runner's `node` op says of every view instantiated from it: its type,
//! the rows it sets with their values, sources and tokens, and the regions
//! above it.

use serde_json::Value as Json;

fn table_and_runner(
    dir: &std::path::Path,
) -> (
    Json,
    exact_engine_api::host_seams::web_runtime::WebRunner<()>,
) {
    let plan = contract::compile_path(&dir.join("app.contract")).unwrap();
    let sites = crate::emit::Sites::new(&plan).unwrap();
    let table: Json = serde_json::from_str(&crate::inspect::table(&plan, &sites).unwrap()).unwrap();
    let runner = exact_engine_api::host_seams::web_runtime::WebRunner::boot(
        plan,
        (),
        exact_engine_api::host_seams::web_runtime::WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    (table, runner)
}

/// The tuple index of `modes` (`{axis: value}`), as the runner numbers it:
/// the last axis the least significant.
fn tuple(table: &Json, modes: &Json) -> usize {
    let mut t = 0;
    for axis in table["axes"].as_array().unwrap() {
        let values = axis[1].as_array().unwrap();
        let v = modes
            .get(axis[0].as_str().unwrap())
            .and_then(Json::as_str)
            .unwrap_or(values[0].as_str().unwrap());
        t = t * values.len() + values.iter().position(|x| x == v).unwrap_or(0);
    }
    t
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
    let (table, _) = table_and_runner(&dir);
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
    use exact_engine_api::host_seams::{row_json, InstanceStep};
    use exact_style_api::StyleId;
    let (table, runner) = table_and_runner(dir);
    let pairs = runner.sites_all();
    assert!(pairs.len() >= 4, "{pairs:?}");
    let mut checked = 0;
    for (view, site_id, inst_path) in &pairs {
        let site = u64::from(site_id.0);
        let node = runner.kernel().node(*view).unwrap();
        let entry = &table["sites"][site.to_string()];
        assert_eq!(node.node_type.name(), entry["t"], "site {site}");
        let chain: Vec<(u64, Option<u64>)> = entry["c"].as_array().map_or(vec![], |c| {
            c.iter()
                .map(|s| (s[0].as_u64().unwrap(), s[1].as_u64()))
                .collect()
        });
        let path: Vec<(u64, Option<u64>)> = inst_path
            .iter()
            .map(|s| match s {
                InstanceStep::Row { region, .. } => (u64::from(region.0), None),
                InstanceStep::Arm { region, arm } => (u64::from(region.0), arm.map(|a| a as u64)),
            })
            .collect();
        assert_eq!(chain, path, "site {site}");
        let t = runner.tuple_at(*view) as usize;
        let own: Vec<&Json> = entry["r"].as_array().map_or(vec![], |r| r.iter().collect());
        for r in &own {
            let name = r["n"].as_str().unwrap();
            let sid = StyleId::ALL
                .iter()
                .copied()
                .find(|s| s.name() == name)
                .unwrap();
            assert!(
                node.style.mask.has(sid),
                "site {site}: {name} in the table, not set on node"
            );
            if r["d"].as_bool() != Some(true) {
                let v = &r["v"];
                let expected = v.get("tuples").map_or(v, |tuples| &tuples[t]);
                let mut actual_s = String::new();
                row_json(sid, node.style.get(sid), &mut actual_s);
                let actual: Json = serde_json::from_str(&actual_s).unwrap_or(Json::Null);
                assert_eq!(*expected, actual, "site {site} {name} in tuple {t}");
            }
        }
        checked += 1;
    }
    assert!(checked >= 4);
}
