//! Portable checkout-free iOS development-host classifier, shared plist writer,
//! and unsigned bundle stamper (`LLP 1242` D2–D4, D6).
//!
//! Zero calls to `apple/tool::root()`, `xcrun`, `codesign`, `cargo`, `git`, `ps`,
//! or network I/O: every operation takes explicit paths and fails closed.
#![forbid(unsafe_code)]

pub mod classify;
pub mod fs_confined;
pub mod gesture;
pub mod host_manifest;
pub mod manifest_impact;
pub mod plist;
mod publication;
pub mod stamp;
pub mod vectors;

use serde::{Deserialize, Serialize};
use std::fmt;

/// Target iOS SDK family for prebuilt development hosts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SdkTarget {
    Device,
    Simulator,
}

impl SdkTarget {
    pub fn parse(raw: &str) -> Result<Self, StampError> {
        match raw.to_ascii_lowercase().as_str() {
            "device" | "iphoneos" | "ios" => Ok(Self::Device),
            "simulator" | "sim" | "iphonesimulator" => Ok(Self::Simulator),
            other => Err(StampError::new(
                "stamp.unknown-sdk",
                format!("unknown iOS sdk {other:?}; use `device` or `simulator`"),
            )),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Simulator => "simulator",
        }
    }

    pub const fn part_name(self) -> &'static str {
        match self {
            Self::Device => "ios-dev-host",
            Self::Simulator => "ios-sim-host",
        }
    }

    pub const fn artifact_target(self) -> &'static str {
        match self {
            Self::Device => "aarch64-apple-ios",
            Self::Simulator => "aarch64-apple-ios-sim",
        }
    }
}

/// Build flavor: strictly orthogonal to E7 distribution profile (`LLP 1242` §1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Flavor {
    Development,
    Release,
}

impl Flavor {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Development => "development",
            Self::Release => "release",
        }
    }
}

/// Phase of a live build-step progress event (`LLP 1172.010` E5, `LLP 1242` D6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StepPhase {
    Start,
    Done,
}

/// Structured progress event emitted on `stderr` as NDJSON during builds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepEvent {
    pub event: &'static str,
    pub step: String,
    pub phase: StepPhase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
}

impl StepEvent {
    pub fn start(step: impl Into<String>) -> Self {
        Self {
            event: "build.step",
            step: step.into(),
            phase: StepPhase::Start,
            status: None,
            elapsed_ms: None,
        }
    }

    pub fn done(step: impl Into<String>, status: &'static str, elapsed_ms: u64) -> Self {
        Self {
            event: "build.step",
            step: step.into(),
            phase: StepPhase::Done,
            status: Some(status),
            elapsed_ms: Some(elapsed_ms),
        }
    }
}

/// Typed fail-closed refusal returned by classifier, host verification, and stamper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StampError {
    pub code: &'static str,
    pub message: String,
}

impl StampError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for StampError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for StampError {}

/// Whether the compiled app needs the built-in clipboard writer and grants its use.
pub fn clipboard_writer(
    plan: &exact_plan::Plan,
    manifest: &serde_json::Value,
) -> Result<bool, String> {
    if !exact_core_plan::clipboard_writer_required(plan) {
        return Ok(false);
    }
    if exact_core_plan::any_command(plan, |name, argc| name == "copyText" && argc != 1) {
        return Err("copyText takes one text argument".into());
    }
    let granted = manifest
        .get("grants")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .any(|v| v.as_str() == Some("clipboard.write"));
    if !granted {
        return Err("copyText(text) requires the clipboard.write grant in app.json".into());
    }
    Ok(true)
}
