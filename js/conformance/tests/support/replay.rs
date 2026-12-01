use super::runner::{self, Schedule};
#[path = "checkpoint_fixtures.rs"]
mod checkpoint_fixtures;
#[path = "intl_targets.rs"]
mod intl_targets;
#[path = "targets.rs"]
mod targets;

use exact_js_vm::Realm;
use exact_js_vm_api::JsRealm;
use std::fmt::Write;

pub fn lines(read_bundle: impl Fn(&str) -> String, schedule: Schedule) -> String {
    runner::platform_cases::pinned_random_bytes();
    let mut lines = runner::replay(read_bundle, schedule);
    for (name, hex, expected) in checkpoint_fixtures::IMAGES {
        let image = checkpoint_fixtures::bytes(hex);
        let mut realm = checkpoint_fixtures::restore(&image).unwrap();
        let (answers, fuel) =
            checkpoint_fixtures::continue_from(&mut realm, name == "before-initializer");
        let turns: String = answers
            .iter()
            .zip(fuel)
            .map(|(answer, fuel)| format!("{answer}\t{fuel}\n"))
            .collect();
        assert_eq!(turns, expected, "snapshot fixture {name}");
        let checkpoint = Realm::encode_snapshot(&realm.snapshot().unwrap());
        let digest: String = checkpoint
            .digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        writeln!(
            lines,
            "snapshot/{name}\t{}\t{}\t{}\t{digest}",
            serde_json::to_string(&answers).unwrap(),
            realm.fuel_spent(),
            realm.charged_bytes()
        )
        .unwrap();
    }
    lines + &targets::lines(schedule) + &intl_targets::lines(schedule)
}
