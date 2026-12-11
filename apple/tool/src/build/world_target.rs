//! Shared Apple Metal world archive builder for non-iOS Apple targets (`aarch64-apple-darwin`,
//! `LLP 1252` Slice 3, `P11`).

use super::world::build_archive;
use crate::{root, Result};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

/// Build and return the `exact_apple_world` staticlib archive for `target` (`aarch64-apple-darwin`
/// on macOS), reusing `world_audit` and world manifest resolution identically to iOS (`P11`).
pub fn build_target_world_archive(
    app_dir: &Path,
    target: &str,
    out: &Path,
) -> Result<Option<(PathBuf, BTreeMap<String, String>)>> {
    let manifest_path = app_dir.join("app.json");
    if !manifest_path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&manifest_path).map_err(|e| e.to_string())?;
    let val: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let Some(obj) = val.get("worlds").and_then(|w| w.as_object()) else {
        return Ok(None);
    };
    let mut worlds = BTreeMap::new();
    for (k, v) in obj {
        if let Some(crate_name) = v.as_str() {
            worlds.insert(k.clone(), crate_name.to_owned());
        }
    }
    if worlds.is_empty() {
        return Ok(None);
    }
    let archive = build_archive(&root(), app_dir, &worlds, target, out)?;
    Ok(Some((archive, worlds)))
}
