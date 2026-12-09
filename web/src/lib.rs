//! The static web tier: settled Contract trees become documents (LLP 1172.011 E1, E14).
#![forbid(unsafe_code)]

pub(crate) mod active;
pub(crate) use active::events;
mod address_check;
pub(crate) mod admission;
mod agent_manifest;
pub use agent_manifest::{build_recorded_with_agent_manifest, build_with_agent_manifest};
mod embed_build;
pub use embed_build::{build_embed, build_recorded_embed};
pub use route_embed::EmbedBuild;
mod app_data;
mod baked_arms;
#[doc(hidden)]
pub use app_data::rust_plan::{Entry as RustBakeEntry, Refusal as RustBakeRefusal};
pub(crate) mod assets;
pub(crate) mod bindings;
pub mod build_record;
pub(crate) mod census;
pub mod chunk_api;
pub(crate) mod commands;
mod control;
#[path = "control/emission.rs"]
mod control_emission;
mod delivery;
pub(crate) mod derive;
pub(crate) mod diagnostic;
mod drawing;
#[doc(hidden)]
pub mod drawing_layout;
mod focus;
mod list_hint;
mod list_window;
#[doc(hidden)]
pub use exact_session_host::edit_timing;
pub(crate) mod expr;
mod grouped;
pub(crate) mod head;
mod height_drag;
pub(crate) mod leaf_updates;
mod list_maximum;
#[cfg(test)]
mod llp1229_004_tests;
pub(crate) mod lowering;
pub(crate) mod markup;
pub(crate) mod mode;
pub(crate) mod mutation;
pub(crate) mod native_route;
pub(crate) mod number_rows;
mod option_color;
pub(crate) mod output;
pub(crate) mod paint_edit;
mod paint_ranges;
pub mod pic_factories;
pub(crate) mod plan;
mod plan_overlay;
#[cfg(test)]
mod plan_overlay_tests;
mod prepare;
pub(crate) mod projection;
pub(crate) mod provenance;
#[cfg(test)]
#[path = "../tests/support/record-index.rs"]
pub(crate) mod recorded;
pub(crate) mod regions;
pub(crate) mod resource;
pub mod route_embed;
mod route_scroll;
pub(crate) mod route_window;
pub(crate) mod routes;
pub mod sanitize;
pub mod sdui;
mod shapes;
pub(crate) mod slate_settlement;
pub(crate) mod snapshot;
mod tab_keys;
pub(crate) mod tokens;
pub(crate) mod turn_work;
pub(crate) mod url_inputs;
pub(crate) mod viewport_list;
mod viewport_pointer;
mod visit_writes;
mod window_mode;
pub mod witness;

use std::{collections::BTreeMap, path::PathBuf, time::Instant};

use exact_diag::Diagnostic;
use exact_op::{Envelope, Outcome, Receipt};
use serde_json::json;

#[cfg_attr(not(test), allow(unused_imports))]
pub(crate) use prepare::{compile_publication_in, prepare_for_with_overlays};

pub use diagnostic::usage;
pub use provenance::why;
pub use tokens::{Design, SourceEdit, TokenEdit};

#[derive(Clone, Debug)]
pub struct Build {
    pub app: PathBuf,
    pub out: PathBuf,
    pub development: bool,
    /// The id of an existing mount element. The fragment never emits that id.
    pub fragment: Option<String>,
}

#[derive(Default)]
pub(crate) struct Prepared {
    pub(crate) regions: Option<serde_json::Value>,
    /// Authored statuses of a publication without a route table, which would carry them.
    pub(crate) statuses: BTreeMap<String, u16>,
    pub(crate) files: BTreeMap<String, Vec<u8>>,
    pub(crate) assets: assets::Cache,
    pub(crate) inputs_sha256: String,
    pub(crate) app_data_wasm_sha256: Option<String>,
    pub(crate) closure: serde_json::Value,
    pub(crate) control_needs: BTreeMap<String, control::Needs>,
    pub(crate) static_route_reasons: BTreeMap<String, native_route::Reason>,
    pub(crate) long_list_hints: BTreeMap<String, list_hint::Hint>,
    pub(crate) warnings: Vec<Diagnostic>,
    pub(crate) receipt: Option<build_record::Receipt>,
    pub(crate) lowering_witness: Option<witness::LoweringWitness>,
}

/// Run publication preparation, collecting its refusals without writing output.
pub fn check(options: &Build) -> Vec<Diagnostic> {
    prepare(options).err().unwrap_or_default()
}

pub fn build(options: &Build) -> Envelope {
    build_recorded(options, None)
}

/// Publication choices for comparing the deferred and full session paths.
#[derive(Clone, Copy)]
pub enum ColdEntries {
    Automatic,
    Full,
    /// Exercise the deferred emitter independently of the production admission rule.
    CompareDeferred,
}

pub fn build_with_cold_entries(options: &Build, cold_entries: ColdEntries) -> Envelope {
    build_for(
        options,
        None,
        cold_entries,
        drawing::Transport::Worker,
        &mut Default::default(),
    )
}

pub fn build_recorded(
    options: &Build,
    recording: Option<&build_record::Recording<'_>>,
) -> Envelope {
    build_for(
        options,
        recording,
        ColdEntries::Automatic,
        drawing::Transport::Worker,
        &mut Default::default(),
    )
}

/// Builds the page-thread comparison publication for the drawer lab.
#[doc(hidden)]
pub fn build_with_page_drawer_for_lab(options: &Build) -> Envelope {
    build_for(
        options,
        None,
        ColdEntries::Automatic,
        drawing::Transport::PageTrial,
        &mut Default::default(),
    )
}

fn build_for(
    options: &Build,
    recording: Option<&build_record::Recording<'_>>,
    cold_entries: ColdEntries,
    drawing_transport: drawing::Transport,
    census: &mut census::Census,
) -> Envelope {
    build_for_with_overlays(
        &contract::CompileOverlays::default(),
        options,
        recording,
        cold_entries,
        drawing_transport,
        census,
    )
}

fn build_for_with_overlays(
    overlays: &contract::CompileOverlays,
    options: &Build,
    recording: Option<&build_record::Recording<'_>>,
    cold_entries: ColdEntries,
    drawing_transport: drawing::Transport,
    census: &mut census::Census,
) -> Envelope {
    let start = Instant::now();
    let prepared = prepare_for_with_overlays(
        overlays,
        options,
        census,
        recording,
        cold_entries,
        drawing_transport,
        None,
    );
    let (outcome, hash, wasm) = match prepared {
        Ok(mut prepared) => {
            match output::publish_recorded(
                &options.out,
                prepared.files,
                prepared.receipt,
                &mut prepared.assets,
            ) {
                Ok(mut outcome) => {
                    if census.paint.is_some() && !prepared.assets.is_empty() {
                        census.asset_cache = Some(std::sync::Arc::new(prepared.assets));
                    }
                    outcome.result["closure"] = prepared.closure;
                    outcome.findings = prepared.warnings;
                    if !prepared.control_needs.is_empty() {
                        outcome.text +=
                            &control::admission::notes(prepared.control_needs.iter().filter_map(
                                |(file, needs)| Some((file.as_str(), needs.early_input.as_ref()?)),
                            ));
                        outcome.result["control_needs"] = json!(prepared.control_needs);
                    }
                    if !prepared.static_route_reasons.is_empty() {
                        outcome.result["static_route_reasons"] =
                            json!(prepared.static_route_reasons);
                    }
                    list_hint::attach(&mut outcome.result, &prepared.long_list_hints);
                    if let Some(regions) = prepared.regions {
                        outcome.result["regions"] = regions;
                    }
                    if !prepared.statuses.is_empty() {
                        outcome.result["statuses"] = json!(prepared.statuses);
                    }
                    if let Some(witness) = prepared.lowering_witness {
                        outcome.result["lowering_witness"] = json!(witness);
                    }
                    (
                        outcome,
                        Some(prepared.inputs_sha256),
                        prepared.app_data_wasm_sha256,
                    )
                }
                Err(d) => (
                    Outcome::refused(vec![*d]),
                    Some(prepared.inputs_sha256),
                    None,
                ),
            }
        }
        Err(d) => (Outcome::refused(d), None, None),
    };
    let mut outcome = outcome;
    if outcome
        .findings
        .iter()
        .any(|d| d.severity == exact_diag::Severity::Error)
    {
        let mut counts = BTreeMap::<&str, usize>::new();
        for finding in &outcome.findings {
            *counts.entry(&finding.id).or_default() += 1;
        }
        outcome.text = counts
            .into_iter()
            .map(|(name, count)| format!("{name}: {count}"))
            .collect::<Vec<_>>()
            .join("; ");
    }
    let absent = control::admission::absent();
    control::admission::mark(&mut outcome.text, &mut outcome.result, absent);
    let mut input = json!({
        "app": options.app, "out": options.out, "dev": options.development,
        "fragment": options.fragment, "inputs_sha256": hash,
    });
    if let Some(digest) = wasm {
        input[app_data::WASM_DIGEST] = json!(digest);
    }
    Envelope::new(
        Some("build"),
        outcome,
        Receipt {
            tool: "exact-static-web".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            argv: Vec::new(),
            input,
            elapsed_ms: start.elapsed().as_millis() as u64,
        },
        false,
    )
}

fn prepare(options: &Build) -> Result<Prepared, Vec<Diagnostic>> {
    prepare_recorded(options, &mut census::Census::default())
}

pub(crate) fn prepare_recorded(
    options: &Build,
    census: &mut census::Census,
) -> Result<Prepared, Vec<Diagnostic>> {
    prepare_checked(options, census, None)
}

pub(crate) type Compiled = (exact_plan::Plan, contract::SourceMap);

pub(crate) fn prepare_checked(
    options: &Build,
    census: &mut census::Census,
    checked: Option<&Compiled>,
) -> Result<Prepared, Vec<Diagnostic>> {
    prepare_checked_with_overlays(
        &contract::CompileOverlays::default(),
        options,
        census,
        checked,
    )
}

pub(crate) fn prepare_checked_with_overlays(
    overlays: &contract::CompileOverlays,
    options: &Build,
    census: &mut census::Census,
    checked: Option<&Compiled>,
) -> Result<Prepared, Vec<Diagnostic>> {
    prepare_for_with_overlays(
        overlays,
        options,
        census,
        None,
        ColdEntries::Automatic,
        drawing::Transport::Worker,
        checked,
    )
}

#[cfg(test)]
pub(crate) mod census_tests;
#[cfg(test)]
pub(crate) mod expr_tests;
#[cfg(test)]
pub(crate) mod regressions_tests;
#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
pub(crate) mod route_tests;

#[cfg(test)]
mod agent_manifest_tests;
#[cfg(test)]
mod mode_census_tests;
