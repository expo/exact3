//! Public build entrypoints and publication wrappers for `exact-static-web`.

use std::collections::BTreeMap;
use std::time::Instant;

use exact_op::{Envelope, Outcome, Receipt};
use serde_json::json;

use crate::{
    app_data, build_record, census, control, drawing, list_hint, output, prepare_for, Build,
    ColdEntries, Compiled, Measure,
};

/// Build without measuring Brotli-11 sizes (`Measure::RawOnly`), for `exact dev`
/// and human-readable `--dev` CLI runs (`LLP 1243.001` D1).
pub fn build_unmeasured(options: &Build) -> Envelope {
    build_recorded_with_measure(options, None, Measure::RawOnly)
}

/// Only the publisher owns these files, under one run on one filesystem.
#[derive(Default)]
pub struct DevSession {
    compiler: contract::CompileSession,
    assets: std::sync::Arc<crate::assets::Cache>,
}

pub fn build_dev(options: &Build, dev: &mut DevSession) -> Envelope {
    build_cached(
        options,
        &mut dev.compiler,
        Measure::RawOnly,
        &mut dev.assets,
    )
}

/// Build inside an explicit [`contract::CompileSession`] so `exact dev` reuses Layer 1
/// parsed-file, design, and static-data caches across rebuilds (`LLP 1243.003` D2/D3).
pub fn build_in_session(
    options: &Build,
    session: &mut contract::CompileSession,
    measure: Measure,
) -> Envelope {
    build_cached(options, session, measure, &mut Default::default())
}

fn build_cached(
    options: &Build,
    session: &mut contract::CompileSession,
    measure: Measure,
    assets: &mut std::sync::Arc<crate::assets::Cache>,
) -> Envelope {
    let mut census = census::Census::default();
    census.asset_cache = Some(std::mem::take(assets));
    let compiled = options.app.canonicalize().ok().and_then(|app| {
        session
            .compile_path_mapped_with_omissions(&app.join("app.contract"), options.development)
            .ok()
    });
    let result = build_for_checked(
        options,
        None,
        ColdEntries::Automatic,
        drawing::Transport::Worker,
        measure,
        &mut census,
        compiled.as_ref(),
    );
    if result.exit_code == 0 {
        *assets = census.asset_cache.unwrap_or_default();
    }
    result
}

/// Build a recorded publication with explicit measurement policy (`LLP 1243.001` D1).
pub fn build_recorded_with_measure(
    options: &Build,
    recording: Option<&build_record::Recording<'_>>,
    measure: Measure,
) -> Envelope {
    build_for(
        options,
        recording,
        ColdEntries::Automatic,
        drawing::Transport::Worker,
        measure,
        &mut Default::default(),
    )
}

pub fn build_with_cold_entries(options: &Build, cold_entries: ColdEntries) -> Envelope {
    build_for(
        options,
        None,
        cold_entries,
        drawing::Transport::Worker,
        Measure::ExactBrotli,
        &mut Default::default(),
    )
}

pub fn build_recorded(
    options: &Build,
    recording: Option<&build_record::Recording<'_>>,
) -> Envelope {
    build_recorded_with_measure(options, recording, Measure::ExactBrotli)
}

/// Builds the page-thread comparison publication for the drawer lab.
#[doc(hidden)]
pub fn build_with_page_drawer_for_lab(options: &Build) -> Envelope {
    build_for(
        options,
        None,
        ColdEntries::Automatic,
        drawing::Transport::PageTrial,
        Measure::ExactBrotli,
        &mut Default::default(),
    )
}

pub(crate) fn build_for(
    options: &Build,
    recording: Option<&build_record::Recording<'_>>,
    cold_entries: ColdEntries,
    drawing_transport: drawing::Transport,
    measure: Measure,
    census: &mut census::Census,
) -> Envelope {
    build_for_checked(
        options,
        recording,
        cold_entries,
        drawing_transport,
        measure,
        census,
        None,
    )
}

fn build_for_checked(
    options: &Build,
    recording: Option<&build_record::Recording<'_>>,
    cold_entries: ColdEntries,
    drawing_transport: drawing::Transport,
    measure: Measure,
    census: &mut census::Census,
    checked: Option<&Compiled>,
) -> Envelope {
    let start = Instant::now();
    let prepared = prepare_for(
        options,
        census,
        recording,
        cold_entries,
        drawing_transport,
        checked,
    );
    let (outcome, hash, wasm) = match prepared {
        Ok(mut prepared) => {
            match output::publish_recorded(
                &options.out,
                prepared.files,
                prepared.receipt,
                &mut prepared.assets,
                measure,
            ) {
                Ok(mut outcome) => {
                    if census.asset_cache.is_some() || census.paint.is_some() {
                        census.asset_cache = Some(std::sync::Arc::new(prepared.assets));
                    }
                    outcome.result["closure"] = prepared.closure;
                    outcome.findings = prepared.warnings;
                    if !prepared.control_needs.is_empty() {
                        outcome.text += &control::admission::notes(
                            prepared.control_needs.iter().filter_map(|(file, needs)| {
                                Some((
                                    file.as_str(),
                                    needs.early_input.as_ref()?,
                                    needs.early_input_source.as_ref(),
                                ))
                            }),
                        );
                        outcome.result["control_needs"] = json!(prepared.control_needs);
                    }
                    if !prepared.layout_warnings.is_empty() {
                        for warning in &prepared.layout_warnings {
                            outcome.text.push_str(&format!("\nwarning: {warning}"));
                        }
                        outcome.result["layout_warnings"] = json!(prepared.layout_warnings);
                    }
                    if !prepared.static_route_reasons.is_empty() {
                        outcome.result["static_route_reasons"] =
                            json!(prepared.static_route_reasons);
                    }
                    list_hint::attach(&mut outcome.result, &prepared.long_list_hints);
                    if let Some(regions) = prepared.regions {
                        outcome.result["regions"] = regions;
                    }
                    if let Some(policies) = prepared.reader_policies {
                        outcome.result["reader_policies"] = policies;
                    }
                    if !prepared.statuses.is_empty() {
                        outcome.result["statuses"] = json!(prepared.statuses);
                    }
                    if !prepared.enumerated_urls.is_empty() {
                        outcome.result["enumerated_urls"] = json!(prepared.enumerated_urls);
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
