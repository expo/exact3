use super::{
    build, fs, json, prepare_native, root, walk, Options, PathBuf, Result, Simulator, Value,
};
#[path = "painted_back_transition.rs"]
mod painted_back_transition;
#[path = "painted_backing.rs"]
mod painted_backing;
#[path = "painted_focus.rs"]
mod painted_focus;
#[path = "painted_margins.rs"]
mod painted_margins;
#[path = "painted_sheet.rs"]
mod painted_sheet;
#[path = "painted_updates.rs"]
mod painted_updates;

fn fixture(name: &str, contract: &str) -> PathBuf {
    let dir = root().join("target/navigation-phase").join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("app.contract"), contract).unwrap();
    fs::write(
        dir.join("app.json"),
        fs::read_to_string(root().join("apps/hello/app.json"))
            .unwrap()
            .replace("  \"contractEdition\": \"slate-1\",\n", ""),
    )
    .unwrap();
    dir.join("app.contract")
}

fn last(record: &Value) -> &Value {
    record["walk"].as_array().unwrap().last().unwrap()
}

#[test]
fn painted_scroll_fixture_compiles() {
    let source = fixture("painted-scroll", include_str!("painted_scroll.contract"));
    let plan = contract::compile_path(&source).unwrap();
    assert_eq!(plan.routes.len(), 1);
    assert!(exact_apple_tool::selection::appearance(&plan));
}

#[test]
#[ignore = "checks the scroll's native containment, clipping and sibling hit order on an owned simulator"]
fn painted_root_keeps_the_outlet_in_its_scroll_view() -> Result<()> {
    prepare_native()?;
    let source = fixture("painted-scroll", include_str!("painted_scroll.contract"));
    let mut device = Simulator::create()?;
    for development in [true, false] {
        let product = build::build_app_from(
            Options {
                simulator: true,
                development,
                reference: false,
            },
            "painted-scroll",
            &source,
        )?;
        let before = walk(&mut device, &product, "/", &[], "")?;
        let after = walk(&mut device, &product, "/", &[json!({"scroll":"56"})], "")?;
        let before = last(&before);
        let after = last(&after);
        eprintln!("painted scroll development={development}: {before} -> {after}");
        assert_eq!(before["refusal"], "");
        assert_eq!(after["refusal"], "");
        for state in [before, after] {
            assert!(
                state["stack"]["parent"]
                    .as_str()
                    .unwrap()
                    .contains("Scroll"),
                "{state}"
            );
        }
        let y = |record: &Value, key: &str| record["stack"][key][1].as_f64().unwrap();
        assert_eq!(y(before, "frame") - y(after, "frame"), 56.);
        assert_eq!(before["hits"]["Clipped"], "Clipped");
        assert_eq!(after["hits"]["Clipped"], "");
        assert_eq!(before["hits"]["Behind"], "Overlap");
        assert_eq!(after["hits"]["Overlap"], "Overlap");
        if development {
            assert_eq!(after["work"]["navigation-insert"].as_u64().unwrap_or(0), 0);
            let seed = walk(&mut device, &product, "/", &[], "root-paint-lifts-scroll")?;
            assert_eq!(last(&seed)["refusal"], "");
            assert_eq!(last(&seed)["stack"]["parent"], "SceneBox");
            eprintln!("root-paint-lifts-scroll: refused for native scroll parent");
        }
    }
    device.delete()
}
