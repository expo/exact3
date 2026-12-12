//! Test declarations only. Device outcomes require a host (LLP 1245.000 S4).
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, path::Path};

#[test]
fn duo_lab_preserves_the_device_driver_inputs() {
    // SHA-256 of the tests array emitted by the reference driver per file.
    // This pins every target, value, tolerance, host, ordering and source line.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/duo-lab");
    let mut screens = BTreeSet::new();
    let mut totals = (0, 0, 0);
    for line in include_str!("../fixtures/duo-lab/driver.sha256").lines() {
        let (digest, file) = line.split_once(' ').unwrap();
        let source = fs::read_to_string(root.join(file)).unwrap();
        let cases = contract::tests(&source).unwrap_or_else(|e| panic!("{file}: {e:?}"));
        let json = contract::tests_json(&cases);
        assert_eq!(format!("{:x}", Sha256::digest(json)), digest, "{file}");
        totals.0 += cases.len();
        for case in cases {
            totals.1 += usize::from(case.hosts.iter().any(|host| host == "ios"));
            totals.2 += case.steps.len();
            if case.hosts.is_empty() || case.hosts.iter().any(|host| host == "ios") {
                for step in case.steps {
                    if let contract_syntax::Step::At { location, .. } = step {
                        let name = location.strip_prefix("/safe-areas/").unwrap();
                        if name != "web-owners" {
                            screens.insert(name.to_owned());
                        }
                    }
                }
            }
        }
    }
    assert_eq!(totals, (74, 48, 774));
    // Geometry has a host-independent case. Keyboard has two iOS cases.
    assert_eq!(screens.len(), 40);
    let directory = root.join("safe-areas");
    let index = fs::read_to_string(directory.join("screens.contract")).unwrap();
    for name in screens {
        assert!(
            index.contains(&format!("ScreenLink(screen=\"{name}\"")),
            "{name}"
        );
        assert!(
            directory.join(format!("{name}.contract")).is_file(),
            "{name}"
        );
    }
}

#[test]
fn duo_lab_rejects_invalid_device_actions_and_measurements() {
    for step in [
        "fold 181",
        "fold -1",
        "rotate left",
        "await keyboard",
        "expect layout \"row\" height == -1",
        "expect layout \"row\" top == 5 within -1",
        "expect layout \"row\" right == layout \"pane\" right + 20px",
        "perf\n    fold 130",
        "perf\n    rotate portrait",
        "perf\n    await keyboard overlap",
    ] {
        let source = format!("test \"invalid\" on ios\n  {step}\n");
        assert!(contract::tests(&source).is_err(), "{step}");
    }
}
