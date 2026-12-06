use exact_engine_interim::{Compiled, Interim};
use exact_engine_slice::Report;
use std::path::{Path, PathBuf};

fn shop() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/shop")
}

fn run(source: &Path, app: &Path) -> Report {
    let source = Compiled::new(&source.join("app.contract")).expect("the shop app compiles");
    let mut engine = Interim::compiled(&source, 1).expect("the shop engine starts");
    exact_engine_slice::run(&mut engine, app).expect("the shop slice reads")
}

#[test]
fn shop_slice() {
    let report = run(&shop(), &shop());
    let failures = report.failures();
    assert!(failures.is_empty(), "{failures:#?}");
    println!("{} shop steps on the shipping engine", report.0.len());
}

#[test]
fn seeded_home_title_fails_the_shop_slice() {
    let app = tempfile::tempdir().unwrap();
    std::fs::copy(shop().join("slice.toml"), app.path().join("slice.toml")).unwrap();
    let data = app.path().join("data");
    std::fs::create_dir(&data).unwrap();
    for file in std::fs::read_dir(shop().join("data")).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), data.join(file.file_name())).unwrap();
    }
    let home = data.join("home.json");
    let mut reply: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&home).unwrap()).unwrap();
    let title = &mut reply["data"]["products"]["nodes"][0]["title"];
    assert_eq!(title, "Breakwater Jacket");
    *title = "Wrong best seller".into();
    std::fs::write(home, serde_json::to_vec(&reply).unwrap()).unwrap();

    let report = run(&shop(), app.path());
    let failures: Vec<_> = report
        .0
        .iter()
        .filter(|step| !step.failed.is_empty())
        .collect();
    assert_eq!(
        failures
            .iter()
            .map(|step| step.name.as_str())
            .collect::<Vec<_>>(),
        [
            "Home displays its first best seller",
            "Back restores Home",
            "Back returns to the Home root",
        ],
    );
    for step in failures {
        let [(check, seen)] = step.failed.as_slice() else {
            panic!("{}: {:?}", step.name, step.failed);
        };
        assert_eq!(check, "shows");
        assert_eq!(
            seen,
            "best-seller-0: Ok(Texts([\"Wrong best seller\", \"$142.37\"]))"
        );
        println!("{}: {check} refused {seen}", step.name);
    }
}

#[test]
fn seeded_empty_grid_fails_the_collection_restoration() {
    let app = tempfile::tempdir().unwrap();
    for file in std::fs::read_dir(shop()).unwrap() {
        let file = file.unwrap();
        let path = file.path();
        if path
            .extension()
            .is_some_and(|ext| ext == "contract" || ext == "forma")
            || file.file_name() == "app.json"
        {
            std::fs::copy(path, app.path().join(file.file_name())).unwrap();
        }
    }

    let source = app.path().join("app.contract");
    let text = std::fs::read_to_string(&source).unwrap();
    let anchor = "if collReady\n";
    assert_eq!(text.matches(anchor).count(), 1);
    // Hide the retained grid only after the cart has been filled.
    let seed = text.replace(anchor, "if collReady && cart.totalQuantity == 0\n");
    std::fs::write(source, seed).unwrap();

    let report = run(app.path(), &shop());
    let failures: Vec<_> = report
        .0
        .iter()
        .filter(|step| !step.failed.is_empty())
        .collect();
    let [back] = failures.as_slice() else {
        panic!("{:?}", report.failures());
    };
    assert_eq!(back.name, "Back restores the collection");
    assert_eq!(
        back.failed,
        [("shows".into(), "product-card-0: Ok(Texts([]))".into())]
    );
    println!("{}: {:?}", back.name, back.failed);
}
