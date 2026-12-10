//! Build decisions for a host publication.
use serde::{Deserialize, Serialize};
#[cfg(not(target_os = "ios"))]
use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};

/// The host target, current and previous publication keys, and the reuse or rebuild steps
/// the build took. A step carries its reason and any changed inputs known at the decision,
/// with the old source range where available. A recorded product also carries the selected
/// catalogue and build recipe (features, flag selections, SDK, deployment target and mode),
/// cache key and output bytes. Web leaves the product details and step
/// reasons empty and reports its publication receipt key and changed source ranges.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildRecord {
    pub target: String,
    /// The web publication receipt key or the iOS plan digest.
    pub key: String,
    pub previous_key: Option<String>,
    pub steps: Vec<BuildStep>,
    // Product build details stay in the desktop carrier.
    #[cfg(not(target_os = "ios"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<BuildPublication>,
}
#[cfg(not(target_os = "ios"))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildPublication {
    /// The build tool's recipe selections. The Swift entry lists the switches the tool
    /// chose. The Rust entry gives its configured `build.rustflags` fragment.
    pub selection: BTreeMap<String, String>,
    pub cache_key: String,
    pub executable_bytes: u64,
    pub bundle_bytes: u64,
    /// Whether the last accepted open reused the running publication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_reused: Option<bool>,
    /// Whether the current install restored a previously built publication.
    #[serde(default)]
    pub reinstalled: bool,
    /// The input that last replaced this publication's running plan in place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_replaced_in_place: Option<BuildInput>,
    /// The applied revision at which the latest replacement took effect on this installation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_plan_revision: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildStep {
    pub name: String,
    pub status: BuildStatus,
    pub inputs: Vec<BuildInput>,
    #[cfg(not(target_os = "ios"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[cfg(not(target_os = "ios"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildStatus {
    Rebuilt,
    Reused,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildInput {
    pub file: String,
    /// A range in the source immediately before this edit. Lines and byte columns are
    /// one-based, and the end is exclusive.
    /// Absent when the edit has no old range.
    pub range: Option<[u32; 4]>,
}
impl BuildInput {
    /// Delimit the changed old source range using the bytes held at acceptance.
    pub fn changed(file: &str, before: &str, after: &str) -> Option<Self> {
        if before == after {
            return None;
        }
        let range = splice_range(before, after);
        let position = |at: usize| {
            let text = &before[..at];
            let line = text.bytes().filter(|b| *b == b'\n').count() as u32 + 1;
            let col = text.rsplit('\n').next().unwrap().len() as u32 + 1;
            [line, col]
        };
        let [line, col] = position(range.start);
        let [end_line, end_col] = position(range.end);
        Some(Self {
            file: file.into(),
            range: Some([line, col, end_line, end_col]),
        })
    }
}
/// The old byte range of the smallest splice between two UTF-8 texts.
pub fn splice_range(before: &str, after: &str) -> std::ops::Range<usize> {
    let mut left = before
        .bytes()
        .zip(after.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !before.is_char_boundary(left) || !after.is_char_boundary(left) {
        left -= 1;
    }
    let suffix = before[left..]
        .bytes()
        .rev()
        .zip(after[left..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut right = before.len() - suffix;
    while !before.is_char_boundary(right) {
        right += 1;
    }
    left..right
}
impl Display for BuildInput {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "input {}", self.file)?;
        if let Some([line, col, end_line, end_col]) = self.range {
            return write!(
                f,
                ":{line}:{col}-{end_line}:{end_col} changed (source before this edit)"
            );
        }
        write!(f, " changed")
    }
}
impl BuildRecord {
    /// Returns a copy with all per-step elapsed timings cleared so deterministic
    /// tests can compare build records without wall-clock variance (LLP 1242 D6).
    pub fn without_timings(&self) -> Self {
        let mut copy = self.clone();
        #[cfg(not(target_os = "ios"))]
        for step in &mut copy.steps {
            step.elapsed_ms = None;
        }
        copy
    }
}
impl BuildStep {
    fn reason(&self) -> Option<&str> {
        #[cfg(not(target_os = "ios"))]
        return self.reason.as_deref();
        #[cfg(target_os = "ios")]
        None
    }

    pub fn elapsed_ms(&self) -> Option<u64> {
        #[cfg(not(target_os = "ios"))]
        return self.elapsed_ms;
        #[cfg(target_os = "ios")]
        None
    }
}
impl Display for BuildRecord {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        writeln!(f, "target {}", self.target)?;
        if self.steps.iter().all(|s| s.status == BuildStatus::Reused) {
            writeln!(f, "  did not rebuild; unchanged key {}", self.key)?;
        } else {
            writeln!(f, "  key {}", self.key)?;
        }
        if let Some(key) = &self.previous_key {
            writeln!(f, "  previous key {key}")?;
        }
        #[cfg(not(target_os = "ios"))]
        if let Some(publication) = &self.publication {
            for (name, value) in &publication.selection {
                writeln!(f, "  {name} {value}")?;
            }
            writeln!(f, "  cache key {}", publication.cache_key)?;
            writeln!(
                f,
                "  bundle {} bytes, executable {} bytes",
                publication.bundle_bytes, publication.executable_bytes
            )?;
            if let Some(reused) = publication.open_reused {
                let action = if reused {
                    "open reused the running publication"
                } else {
                    "opened the publication"
                };
                writeln!(f, "  {action}")?;
            }
            if publication.reinstalled {
                writeln!(f, "  reinstalled the publication")?;
            }
            if let Some(input) = &publication.plan_replaced_in_place {
                writeln!(f, "  plan replaced in place\n    {input}")?;
            }
            if let Some(revision) = publication.live_plan_revision {
                writeln!(f, "  live plan applied revision {revision}")?;
            }
        }
        for step in &self.steps {
            let status = match step.status {
                BuildStatus::Rebuilt => "rebuilt",
                BuildStatus::Reused => "reused",
            };
            writeln!(f, "  step {} {status}", step.name)?;
            if let Some(reason) = step.reason() {
                writeln!(f, "    {reason}")?;
            } else if step.status == BuildStatus::Rebuilt && step.inputs.is_empty() {
                writeln!(f, "    input absent")?;
            }
            for input in &step.inputs {
                writeln!(f, "    {input}")?;
            }
            if let Some(ms) = step.elapsed_ms() {
                writeln!(f, "    elapsed {ms} ms")?;
            }
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_os = "ios")))]
mod tests {
    use super::*;

    #[test]
    fn elapsed_ms_serializes_displays_and_strips_cleanly() {
        let record = BuildRecord {
            target: "ios/publication".into(),
            key: "a".repeat(64),
            previous_key: None,
            steps: vec![BuildStep {
                name: "hello.plan".into(),
                status: BuildStatus::Rebuilt,
                inputs: vec![],
                reason: Some("compiled".into()),
                elapsed_ms: Some(42),
            }],
            publication: None,
        };
        let json = serde_json::to_value(&record).unwrap();
        assert_eq!(json["steps"][0]["elapsed_ms"], 42);
        let rendered = record.to_string();
        assert!(rendered.contains("  step hello.plan rebuilt\n    compiled\n    elapsed 42 ms\n"));

        let stripped = record.without_timings();
        let stripped_json = serde_json::to_value(&stripped).unwrap();
        assert!(stripped_json["steps"][0].get("elapsed_ms").is_none());
        assert!(!stripped.to_string().contains("elapsed"));
    }
}
