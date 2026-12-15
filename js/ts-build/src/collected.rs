//! Check the exact bytes selected by the static web linker, without a native bundle.
use crate::{check, snapshot::CheckerWork, BuildError, BuildMode, BuildRequest, Tools};
use std::path::{Component, Path};
use std::{collections::BTreeMap, fs};

/// Use the Contract compiler's source harness for a previously resolved app graph.
/// The publisher has already resolved imports. Never reopen the app or search for more inputs.
pub fn check_collected(
    tools: &Tools,
    modules: &BTreeMap<String, Vec<u8>>,
    contract_dts: &str,
    expected_sources: &[String],
) -> Result<(), BuildError> {
    let dir = tempfile::tempdir()?;
    let stage = dir.path().canonicalize()?;
    let mut work = CheckerWork::default();
    // The web linker accepts named relative imports with or without the .ts suffix.
    work.allow_ts_extensions = true;
    for (name, bytes) in modules {
        let path = Path::new(name);
        if path.extension().is_none_or(|ext| ext != "ts")
            || !path.components().all(|c| matches!(c, Component::Normal(_)))
            || matches!(name.as_str(), "app.contract.d.ts" | "__exact_check.ts")
        {
            return Err(BuildError::new(
                "contract-ts-input",
                format!("Invalid TypeScript input {name}"),
            ));
        }
        let dest = stage.join(path);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::write(dest, bytes)?;
        work.account(bytes.len());
    }
    fs::write(stage.join("app.contract.d.ts"), contract_dts)?;
    let source = fs::read_to_string(stage.join("app.ts"))?;
    let req = BuildRequest {
        app_dir: Path::new(""),
        entry_file: "app.ts",
        contract_dts,
        expected_sources,
        dep_root: None,
        grants: Default::default(),
        mode: BuildMode::Release,
    };
    check::types(
        &tools.checker,
        &stage,
        &req,
        &source,
        &|cmd| cmd.output(),
        None,
        &work,
    )?;
    Ok(())
}
