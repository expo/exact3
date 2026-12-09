//! A changed path selects the units that name it, so a declared path with nothing under it
//! selects on no change and the unit it was meant to trigger silently stops running. Loading
//! the tables refuses every such path at once.

use crate::units::Units;

#[test]
fn seeded_dead_triggers_are_each_refused_and_live_ones_kept() {
    let repo = crate::tests::Repo::new();
    let root = repo.directory.path();
    repo.write("host/web/kept.mjs", "");
    let live = r#"
---
check = "true # live"
gate = false
paths = [".", "host", "host/web/", "host/web/kept.mjs", "leaf/src/lib.rs"]
"#;
    repo.write_units(live);
    Units::load(root, None).expect("every live path loads");

    let dead = ["host/we", "retired/crate", "host/web/kept.mjs/inner"];
    repo.write_units(&format!(
        "{live}\n---\ncheck = \"true # dead\"\ngate = false\npaths = [\"leaf\", {}]\n",
        dead.map(|path| format!("{path:?}")).join(", ")
    ));
    let refusal = Units::load(root, None).err().expect("a dead trigger is refused");
    let expected: Vec<_> = dead
        .iter()
        .map(|path| format!("row-001: path {path:?} does not exist; correct or remove it"))
        .collect();
    assert_eq!(refusal.lines().collect::<Vec<_>>(), expected, "each dead path, once, in order");

    repo.write("retired/crate/src/lib.rs", "");
    let refusal = Units::load(root, None).err().unwrap_or_default();
    assert!(!refusal.contains("retired/crate") && refusal.contains("host/we"), "{refusal}");
}
