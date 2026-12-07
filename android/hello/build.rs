use exact_core_plan::vocab::NodeType;
use exact_plan::Plan;
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if env::var("CARGO_CFG_TARGET_OS")? != "android" {
        return Ok(());
    }
    println!("cargo::rerun-if-env-changed=EXACT_ANDROID_PLAN");
    let file = env::var_os("EXACT_ANDROID_PLAN").ok_or("build Hello with exact-android-tool")?;
    // Cargo reruns for a missing input. A source file cannot contain this path.
    let name = file.to_str().filter(|s| !s.contains(['\n', '\r']));
    let watched = name.unwrap_or("build.rs/unwatchable-plan");
    println!("cargo::rerun-if-changed={watched}");
    let bytes = fs::read(&file)?;
    // The tool signs the plan it staged only if it is the one this script admitted.
    let digest = Sha256::digest(&bytes);
    println!("cargo::rustc-env=EXACT_ANDROID_PLAN_SHA256={digest:x}");
    let plan = Plan::decode(&bytes).map_err(|e| format!("decode the compiled Hello plan: {e}"))?;
    let mut missing = Vec::new();
    if !plan.resources.is_empty() || !plan.fetches.is_empty() || !plan.mutations.is_empty() {
        missing.push("requests");
    }
    if plan
        .nodes
        .iter()
        .any(|node| node.node_type == NodeType::List as u8)
    {
        missing.push("lists");
    }
    if !missing.is_empty() {
        return Err(format!(
            "Hello's product links do not admit its plan: missing links: {}; supply these capability links",
            missing.join(", ")
        )
        .into());
    }
    let links = exact_core_link::emit(&plan)
        .map_err(|e| format!("Hello's product links do not admit its plan: {e}"))?;
    let dir = PathBuf::from(env::var_os("OUT_DIR").ok_or("Cargo did not supply OUT_DIR")?);
    fs::write(dir.join("links.rs"), links).map_err(Into::into)
}
