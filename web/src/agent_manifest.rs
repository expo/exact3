//! Opt-in `.well-known/exact-agent.json` static web sidecar emission (LLP 1213.001 D3).

use std::collections::BTreeMap;

use exact_diag::Diagnostic;
use exact_op::Envelope;

use crate::{
    assets, build_for, build_record, census,
    diagnostic::{refusal, usage, INPUT, IO},
    drawing, output, Build, ColdEntries,
};

/// Well-known relative path of the opt-in build-time agent capability manifest sidecar.
pub const SIDECAR_PATH: &str = ".well-known/exact-agent.json";

/// Build a static web publication with the opt-in `.well-known/exact-agent.json` sidecar
/// (LLP 1213.001 D3). Emits zero extra HTML, CSS, or JavaScript bytes in route documents.
pub fn build_with_agent_manifest(options: &Build) -> Envelope {
    build_recorded_with_agent_manifest(options, None)
}

/// Build a recorded static web publication with the opt-in `.well-known/exact-agent.json` sidecar
/// (LLP 1216.002 D1). Refuses fragment builds fail-closed (`P13`).
pub fn build_recorded_with_agent_manifest(
    options: &Build,
    recording: Option<&build_record::Recording<'_>>,
) -> Envelope {
    if options.fragment.is_some() {
        return usage("--agent-manifest cannot be combined with --fragment");
    }
    let mut census = census::Census::default();
    census.agent_manifest = true;
    build_for(
        options,
        recording,
        ColdEntries::Automatic,
        drawing::Transport::Worker,
        crate::Measure::ExactBrotli,
        &mut census,
    )
}

pub(crate) fn attach(
    compiled: &exact_plan::Plan,
    files: &mut BTreeMap<String, Vec<u8>>,
    assets: &assets::Cache,
) -> Result<(), Box<Diagnostic>> {
    let manifest = contract::agent_manifest::agent_manifest(compiled).map_err(|why| {
        refusal(
            INPUT,
            format!("Cannot build agent manifest: {why}"),
            "Repair the declared tool face or rebuild the app",
        )
    })?;
    let public = contract::agent_manifest::public_web_manifest(&manifest);
    let bytes = serde_json::to_vec(&public.to_json())
        .map_err(|e| refusal(IO, e.to_string(), "Rebuild the site"))?;

    let target_folded = output::folded(SIDECAR_PATH);
    if let Some(existing) = files
        .keys()
        .chain(assets.keys())
        .find(|name| output::folded(name) == target_folded)
    {
        return Err(refusal(
            INPUT,
            format!(
                "Agent manifest sidecar overlaps existing output `{existing}` ({SIDECAR_PATH})"
            ),
            "Rename the colliding route or asset, or build without the agent manifest sidecar",
        )
        .into());
    }

    files.insert(SIDECAR_PATH.into(), bytes);
    Ok(())
}
