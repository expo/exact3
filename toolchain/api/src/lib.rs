//! Content-addressed web toolchain records (LLP 1172.025 A1).
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

pub mod cohort;
pub mod release_matrix;
pub use cohort::{
    plan_exact_update, plan_per_cohort_ota, CodemodEdit, CohortBuildPlan, CohortReceipt,
    CohortRefusal, ManualStep, UpdatePlan,
};
pub use release_matrix::{
    generate_privacy_manifest, plan_host_target, DistributionProfile, HostBuildMode,
    HostEnvironment, OsSupportPolicy, ReleasePlatform, StabilityRow, StabilityStatus,
    BETA_OS_SUPPORT_POLICY, STABILITY_INVENTORY,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    LinuxX64,
    LinuxArm64,
    MacArm64,
    WindowsX64,
}
impl Target {
    pub const ALL: [Self; 4] = [
        Self::LinuxX64,
        Self::LinuxArm64,
        Self::MacArm64,
        Self::WindowsX64,
    ];

    pub const fn tag(self) -> &'static str {
        match self {
            Self::LinuxX64 => "x86_64-unknown-linux-gnu",
            Self::LinuxArm64 => "aarch64-unknown-linux-gnu",
            Self::MacArm64 => "aarch64-apple-darwin",
            Self::WindowsX64 => "x86_64-pc-windows-msvc",
        }
    }

    pub fn parse(tag: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|target| target.tag() == tag)
            .ok_or_else(|| {
                Refusal::new(
                    "toolchain.manifest-mismatch",
                    format!("unknown target {tag:?}"),
                )
            })
    }
}

// The static Linux bootstrap and the GNU core use the same pack tag.
pub const TARGET: &str = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Target::LinuxX64.tag()
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    Target::LinuxArm64.tag()
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Target::MacArm64.tag()
} else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
    Target::WindowsX64.tag()
} else {
    ""
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub sha256: String,
    pub bytes: u64,
    pub executable: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: u32,
    pub commit: String,
    pub target: String,
    pub files: BTreeMap<String, File>,
    pub component: Component,
    pub parts: BTreeMap<String, Part>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Component {
    Core,
    Javascript,
    Browser,
    IosHost,
    AndroidHost,
    GameEngine,
    ManagedRust,
    DebugSymbols,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub sha256: String,
    pub archive_bytes: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    Hostless,
    WebBuild,
    Browser,
}
#[derive(Clone, Debug)]
pub struct Pack {
    pub directory: PathBuf,
    pub commit: String,
    pub target: String,
    pub origin: PathBuf,
}
#[derive(Clone, Debug)]
pub struct Fetch {
    pub hash: String,
    pub origin: String,
    pub cache: PathBuf,
    pub target: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct Packed {
    pub hash: String,
    pub raw_bytes: u64,
    pub archive_bytes: u64,
    pub files: BTreeMap<String, (u64, u64)>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Installed {
    pub directory: PathBuf,
    pub fetched_bytes: u64,
}
#[derive(Debug)]
pub struct Refusal {
    pub code: &'static str,
    pub reason: String,
    /// What clears it, where the refusal knows; one without is given the general remedy.
    pub remedy: Option<String>,
}
impl Refusal {
    pub fn new(code: &'static str, reason: impl ToString) -> Self {
        let (reason, remedy) = (reason.to_string(), None);
        Self {
            code,
            reason,
            remedy,
        }
    }
}
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let general = "repair the input or refetch the pinned archive";
        let remedy = self.remedy.as_deref().unwrap_or(general);
        write!(f, "{}: {}; {remedy}", self.code, self.reason)
    }
}
impl std::error::Error for Refusal {}
pub type Result<T> = std::result::Result<T, Refusal>;

/// The signed directory stream pointer (LLP 1172.025.001).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReleaseHead {
    pub sequence: u64,
    pub signed_at: u64,
    pub target: String,
    pub commit: String,
    pub record_sha256: String,
    pub core_sha256: String,
    pub signature: String,
}

/// The floor persisted in the same app manifest write as its toolchain pin.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReleaseReceipt {
    pub sequence: u64,
    pub head_sha256: String,
    pub signed_at: u64,
}
