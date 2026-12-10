//! The receipt's publication key; source edits qualify only work the host took.
use exact_session_host::{BuildInput, BuildRecord, BuildStatus, BuildStep};

pub(super) fn key(value: &serde_json::Value) -> Result<String, String> {
    value
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(String::from)
        .ok_or_else(|| {
            "the publication has no input key; rebuild the development publication".into()
        })
}
fn step(name: &str, status: BuildStatus, inputs: Vec<BuildInput>) -> BuildStep {
    BuildStep {
        name: name.into(),
        status,
        inputs,
        reason: None,
        elapsed_ms: None,
    }
}
pub(super) fn launched(target: String, key: String) -> BuildRecord {
    BuildRecord {
        target,
        key,
        previous_key: None,
        steps: vec![step("publication", BuildStatus::Rebuilt, vec![])],
        publication: None,
    }
}
pub(super) fn edited(
    record: &mut BuildRecord,
    key: String,
    input: Option<BuildInput>,
    reopened: bool,
) {
    record.previous_key = Some(std::mem::replace(&mut record.key, key));
    record.steps = vec![
        step(
            "publication",
            BuildStatus::Rebuilt,
            input.into_iter().collect(),
        ),
        step(
            "page",
            if reopened {
                BuildStatus::Rebuilt
            } else {
                BuildStatus::Reused
            },
            vec![],
        ),
    ];
}
pub(super) fn reused(record: &mut BuildRecord) {
    record.previous_key = Some(record.key.clone());
    record.steps = vec![step("publication", BuildStatus::Reused, vec![])];
}
#[cfg(test)]
#[path = "build_tests.rs"]
mod tests;
