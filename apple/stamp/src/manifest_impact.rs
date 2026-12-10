//! P15 manifest-key impact classification generated from `tools/browser/app.schema.json`
//! (`LLP 1242` D4, `LLP 1172.010` Q1).

use serde::{Deserialize, Serialize};

/// How an `app.json` key affects iOS development-host stamping.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ManifestImpact {
    /// Emitted into `Info.plist` by the shared plist writer.
    StampPlist,
    /// Emitted into `entitlements.plist` by the grant/entitlements writer.
    StampEntitlements,
    /// Stamped into the bundle payload (subject to conditional admission rules).
    StampPayload,
    /// Requires per-app native linking/compilation (refused by prebuilt dev-host stamping).
    NativeBinary,
    /// Web/desktop/metadata-only key with zero iOS binary or host impact.
    MetadataOnly,
    /// Container object whose children carry per-key `x-ios-impact` annotations.
    Scoped,
}

include!(concat!(env!("OUT_DIR"), "/manifest_impact.rs"));

fn lookup(table: &[(&str, ManifestImpact)], key: &str) -> Option<ManifestImpact> {
    table
        .binary_search_by_key(&key, |(k, _)| *k)
        .ok()
        .map(|idx| table[idx].1)
}

pub fn top_level(key: &str) -> Option<ManifestImpact> {
    lookup(TOP_LEVEL_IMPACT, key)
}

pub fn app_key(key: &str) -> Option<ManifestImpact> {
    lookup(APP_KEY_IMPACT, key)
}

pub fn host_platform(key: &str) -> Option<ManifestImpact> {
    lookup(HOST_PLATFORM_IMPACT, key)
}

pub fn host_ios_key(key: &str) -> Option<ManifestImpact> {
    lookup(HOST_IOS_KEY_IMPACT, key)
}
