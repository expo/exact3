//! Android SDK discovery for build planning and APK packaging (LLP 1209.002 D1).
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub const TARGET_SDK: u32 = 36;

/// An explicit SDK location takes precedence over the platform installation directory.
pub fn root() -> Option<PathBuf> {
    ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .into_iter()
        .find_map(|key| env::var_os(key).filter(|value| !value.is_empty()))
        .map(PathBuf::from)
        .or_else(default_root)
}

#[cfg(windows)]
fn default_root() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|home| home.join("AppData/Local")))
        .map(|local| local.join("Android/Sdk"))
}

#[cfg(not(windows))]
fn default_root() -> Option<PathBuf> {
    let path = if cfg!(target_os = "macos") {
        "Library/Android/sdk"
    } else {
        "Android/Sdk"
    };
    env::home_dir().map(|home| home.join(path))
}

/// Prefer the pinned platform. Hybrid products can also use a later installed platform.
pub fn resolve_platform_jar(sdk: &Path, allow_newer: bool) -> Result<PathBuf, String> {
    let exact = sdk.join(format!("platforms/android-{TARGET_SDK}/android.jar"));
    if exact.is_file() {
        return Ok(exact);
    }
    let missing = || {
        format!(
            "Android SDK platform {TARGET_SDK} is missing; run sdkmanager 'platforms;android-{TARGET_SDK}'"
        )
    };
    if !allow_newer {
        return Err(missing());
    }
    let mut best: Option<(Vec<u32>, String, PathBuf)> = None;
    if let Ok(entries) = fs::read_dir(sdk.join("platforms")) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            let Some(rest) = name_str.strip_prefix("android-") else {
                continue;
            };
            let Some(mut parts) = rest
                .split('.')
                .map(|p| p.parse::<u32>().ok())
                .collect::<Option<Vec<u32>>>()
                .filter(|p| !p.is_empty() && p[0] >= TARGET_SDK)
            else {
                continue;
            };
            while parts.len() > 1 && parts.last() == Some(&0) {
                parts.pop();
            }
            let candidate = entry.path().join("android.jar");
            let key = (parts, name_str.to_owned());
            if candidate.is_file()
                && best.as_ref().is_none_or(|(p, n, _)| {
                    (key.0.as_slice(), key.1.as_str()) > (p.as_slice(), n.as_str())
                })
            {
                best = Some((key.0, key.1, candidate));
            }
        }
    }
    best.map(|(_, _, path)| path).ok_or_else(missing)
}
