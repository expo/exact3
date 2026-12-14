//! Reuse only the native archive whose recipe and generated links match this build.
//! The pack comes from a trusted build directory supplied by the caller.
use super::{core_archive_recipe, SelectedPlan};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) const DIRECTORY: &str = "MacHostPack";

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Record {
    format: u8,
    builder: String,
    recipe: String,
    archive: String,
}

fn digest(file: &Path) -> Result<String, String> {
    let mut input = fs::File::open(file).map_err(|e| format!("read {}: {e}", file.display()))?;
    let mut sha = Sha256::new();
    std::io::copy(&mut input, &mut sha).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", sha.finalize()))
}

fn record(
    builder: &Path,
    selected: &SelectedPlan,
    links: &str,
    archive: &Path,
) -> Result<Record, String> {
    let plan = &selected.archive_plan;
    let args = core_archive_recipe("target", plan, Some("core-links.rs"))
        .map_err(|e| format!("Mac host recipe: {e:?}"))?;
    let store = plan.mac_store.as_deref().map(digest).transpose()?;
    let inputs = serde_json::to_vec(&(
        args,
        &plan.deployment_target,
        links,
        store,
        &plan.mac_store_sources,
    ))
    .map_err(|e| e.to_string())?;
    Ok(Record {
        format: 1,
        builder: digest(builder)?,
        recipe: format!("{:x}", Sha256::digest(inputs)),
        archive: digest(archive)?,
    })
}

pub(super) fn export(
    builder: &Path,
    dir: &Path,
    selected: &SelectedPlan,
    links: &str,
    archive: &Path,
) -> Result<(), String> {
    fs::create_dir(dir).map_err(|e| e.to_string())?;
    let copy = dir.join("host.a");
    fs::copy(archive, &copy).map_err(|e| format!("copy Mac host archive: {e}"))?;
    let manifest =
        serde_json::to_vec(&record(builder, selected, links, &copy)?).map_err(|e| e.to_string())?;
    fs::write(dir.join("host.json"), manifest).map_err(|e| e.to_string())
}

pub(super) fn import(
    builder: &Path,
    dir: &Path,
    selected: &SelectedPlan,
    links: &str,
    stage: &Path,
) -> Result<PathBuf, String> {
    let manifest = fs::read(dir.join("host.json")).map_err(|e| format!("read host.json: {e}"))?;
    let expected: Record =
        serde_json::from_slice(&manifest).map_err(|e| format!("invalid host.json: {e}"))?;
    let copy = stage.join("host.a");
    fs::copy(dir.join("host.a"), &copy).map_err(|e| format!("read Mac host archive: {e}"))?;
    if record(builder, selected, links, &copy)? != expected {
        return Err(
            "Mac host archive, CLI or app links changed. Rebuild with --export-host-pack".into(),
        );
    }
    Ok(copy)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seeded_pack_refuses_changed_archive_links_and_store() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("native.a");
        let pack = dir.path().join(DIRECTORY);
        let store = dir.path().join("store.rs");
        fs::write(&file, b"archive").unwrap();
        fs::write(&store, b"store").unwrap();
        let hello = contract::compile("component App:\n  view:\n    text \"Hi\"\n").unwrap();
        let mut selected = super::super::select_for_plan(
            &hello,
            &crate::MacosAppConfig::defaults_for("hello"),
            true,
        );
        selected.archive_plan.mac_store = Some(store.clone());
        let builder = dir.path().join("exact");
        fs::write(&builder, b"compiler").unwrap();
        export(&builder, &pack, &selected, "link", &file).unwrap();
        assert!(import(&builder, &pack, &selected, "link", dir.path()).is_ok());
        assert!(import(&builder, &pack, &selected, "other", dir.path()).is_err());
        selected
            .archive_plan
            .mac_store_sources
            .push("listNotes".into());
        assert!(import(&builder, &pack, &selected, "link", dir.path()).is_err());
        selected.archive_plan.mac_store_sources.clear();
        fs::write(&builder, b"other compiler").unwrap();
        assert!(import(&builder, &pack, &selected, "link", dir.path()).is_err());
        fs::write(&builder, b"compiler").unwrap();
        fs::write(&store, b"changed").unwrap();
        assert!(import(&builder, &pack, &selected, "link", dir.path()).is_err());
        fs::write(&store, b"store").unwrap();
        fs::write(pack.join("host.a"), b"changed").unwrap();
        assert!(import(&builder, &pack, &selected, "link", dir.path()).is_err());
    }
}
