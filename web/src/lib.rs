//! The static web tier: settled Contract trees become documents (LLP 1172.011 E1, E14).
#![forbid(unsafe_code)]

pub(crate) mod active;
pub(crate) use active::events;
mod address_check;
pub(crate) mod admission;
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
pub(crate) mod components;
mod control;
#[path = "control/emission.rs"]
mod control_emission;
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
pub(crate) mod lowering;
pub(crate) mod markup;
pub(crate) mod mode;
pub(crate) mod mutation;
pub(crate) mod native_route;
pub(crate) mod number_rows;
mod option_color;
pub(crate) mod output;
mod paint_edit;
mod paint_ranges;
pub(crate) mod plan;
pub(crate) mod projection;
pub(crate) mod provenance;
#[cfg(test)]
#[path = "../tests/support/record-index.rs"]
pub(crate) mod recorded;
pub(crate) mod regions;
pub(crate) mod resource;
mod route_batch;
mod route_scroll;
pub(crate) mod routes;
pub mod sanitize;
mod shapes;
pub(crate) mod snapshot;
mod tab_keys;
pub(crate) mod tokens;
pub(crate) mod turn_work;
pub(crate) mod url_inputs;
pub(crate) mod viewport_list;
mod viewport_pointer;
mod visit_writes;
pub(crate) mod vm_code;
mod window_mode;
pub mod witness;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Instant,
};

use exact_diag::Diagnostic;
use exact_op::{Envelope, Outcome, Receipt};
use serde_json::json;
use sha2::{Digest, Sha256};

pub use provenance::why;
pub use tokens::{Design, SourceEdit, TokenEdit};

pub fn usage(message: impl Into<String>) -> Envelope {
    Envelope::new(
        None,
        Outcome::refused(vec![diagnostic::refusal(
            diagnostic::USAGE,
            message,
            "Use build APP --out NEW_DIRECTORY [--dev] [--fragment ID] [--previous DIRECTORY] [--json]",
        )]),
        Receipt {
            tool: "exact-static-web".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            argv: Vec::new(),
            input: serde_json::Value::Null,
            elapsed_ms: 0,
        },
        false,
    )
}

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
    regions: Option<serde_json::Value>,
    files: BTreeMap<String, Vec<u8>>,
    assets: assets::Cache,
    inputs_sha256: String,
    app_data_wasm_sha256: Option<String>,
    closure: serde_json::Value,
    control_needs: BTreeMap<String, control::Needs>,
    static_route_reasons: BTreeMap<String, native_route::Reason>,
    long_list_hints: BTreeMap<String, list_hint::Hint>,
    warnings: Vec<Diagnostic>,
    receipt: Option<build_record::Receipt>,
    lowering_witness: Option<witness::LoweringWitness>,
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
    let start = Instant::now();
    let prepared = prepare_for(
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

type Compiled = (exact_plan::Plan, contract::SourceMap);

pub(crate) fn prepare_checked(
    options: &Build,
    census: &mut census::Census,
    checked: Option<&Compiled>,
) -> Result<Prepared, Vec<Diagnostic>> {
    prepare_for(
        options,
        census,
        None,
        ColdEntries::Automatic,
        drawing::Transport::Worker,
        checked,
    )
}

fn prepare_for(
    options: &Build,
    census: &mut census::Census,
    recording: Option<&build_record::Recording<'_>>,
    cold_entries: ColdEntries,
    drawing_transport: drawing::Transport,
    checked: Option<&Compiled>,
) -> Result<Prepared, Vec<Diagnostic>> {
    let mut result = prepare_inner(
        options,
        census,
        recording,
        cold_entries,
        drawing_transport,
        checked,
    );
    if census.literal_regions
        && (result.is_err() || census.regions.is_none() || !census.refusals.is_empty())
    {
        // The deferred draft has no publication effects. Re-emit through the
        // full session with a fresh census so a refusal cannot change its bytes.
        let previous = std::mem::take(census);
        let reason = if let Some(((site, _), refusal)) = previous.refusals.first_key_value() {
            format!("{} ({site})", refusal.message)
        } else if let Err(refusal) = &result {
            refusal.message.clone()
        } else {
            "The navigation bindings emitted no cold activation".into()
        };
        census.asset_cache = previous.asset_cache;
        #[cfg(test)]
        {
            census.omit = previous.omit;
            census.first_expression_refusal = previous.first_expression_refusal;
            census.seed_release_omissions = previous.seed_release_omissions;
        }
        result = prepare_inner(
            options,
            census,
            recording,
            ColdEntries::Full,
            drawing_transport,
            checked,
        );
        if let Ok(prepared) = &mut result {
            prepared.warnings.push(Diagnostic::new(
                diagnostic::REGION_FALLBACK,
                format!("The full route session is published because the cold emission was refused. {reason}"),
            ));
        }
    }
    match (result, census.refusals.is_empty()) {
        (Ok(prepared), true) => Ok(prepared),
        (Err(d), true) => {
            let mut errors = std::mem::take(&mut census.address_refusals);
            errors.push(*d);
            Err(errors)
        }
        (result, false) => {
            let app = options.app.canonicalize().unwrap();
            let compiled;
            let (plan, map) = if let Some(checked) = checked {
                checked
            } else {
                compiled = compile_publication(&app.join("app.contract"), census)
                    .expect("The emission plan already compiled");
                &compiled
            };
            let mut errors = census.diagnostics(&plan::Plan::new(plan), map, &app);
            if let Err(d) = result {
                errors.push(*d);
            }
            errors.sort_by(|a, b| {
                (&a.id, &a.message, &a.actual).cmp(&(&b.id, &b.message, &b.actual))
            });
            Err(errors)
        }
    }
}

fn compile_publication(
    entry: &Path,
    census: &mut census::Census,
) -> Result<(exact_plan::Plan, contract::SourceMap), contract::CompileError> {
    let development = census.development;
    #[cfg(test)]
    let development = development || census.seed_release_omissions;
    let (plan, map) = components::compile_publication(entry, development)?;
    #[cfg(test)]
    {
        census.omitted_records += map.omitted_style_record_count();
    }
    Ok((plan, map))
}

fn publication_input<'a>(app: &Path, path: &'a Path) -> Result<&'a Path, Box<Diagnostic>> {
    path.strip_prefix(app).map_err(|_| {
        diagnostic::refusal(
            diagnostic::INPUT,
            "A static input is outside the app directory",
            "Keep this static app's sources inside its directory",
        )
        .into()
    })
}

fn read_publication_input(path: &Path, name: &str) -> Result<Vec<u8>, Box<Diagnostic>> {
    std::fs::read(path).map_err(|e| {
        diagnostic::refusal(
            diagnostic::IO,
            format!("Cannot read input {name}: {e}"),
            "Restore the named input",
        )
        .into()
    })
}

fn prepare_inner(
    options: &Build,
    census: &mut census::Census,
    recording: Option<&build_record::Recording<'_>>,
    cold_entries: ColdEntries,
    drawing_transport: drawing::Transport,
    checked: Option<&Compiled>,
) -> Result<Prepared, Box<Diagnostic>> {
    census.development = options.development;
    census.fragment.clone_from(&options.fragment);
    use diagnostic::{refusal, INPUT, IO};
    let edit_measure = census.edit_only;
    let timed = || edit_measure.then(edit_timing::start).flatten();
    let reading = timed();
    let app = options.app.canonicalize().map_err(|e| {
        refusal(
            IO,
            format!("Cannot open app: {e}"),
            "Pass an existing app directory",
        )
    })?;
    if let Some(root) = &options.fragment {
        if !valid_root(root) {
            return Err(refusal(
                diagnostic::USAGE,
                "The fragment root must be an element id using letters, digits, _ or -",
                "Pass an id beginning with an ASCII letter or _",
            )
            .into());
        }
        census.fragment_mode = Some(format!("--exact-mode-{root}--"));
    }
    let manifest_bytes = std::fs::read(app.join("app.json")).map_err(|e| {
        refusal(
            IO,
            format!("Cannot read app.json: {e}"),
            "Provide the app manifest with its name",
        )
    })?;
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes).map_err(|e| {
        refusal(
            INPUT,
            format!("Invalid app.json: {e}"),
            "Repair the JSON manifest",
        )
    })?;
    census.edit_scheme = match manifest
        .get("userInterfaceStyle")
        .and_then(|style| style.as_str())
    {
        Some("light") => "light",
        Some("dark") => "dark",
        _ => "light dark",
    };
    let title = manifest
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            refusal(
                INPUT,
                "app.json needs a nonempty name",
                "Set the manifest's name",
            )
        })?;
    let lang = match manifest.get("lang") {
        None => "en",
        Some(value) => value.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
            refusal(
                INPUT,
                "Manifest lang must be a nonempty string",
                "Set lang to the document language",
            )
        })?,
    };
    census.title = title.into();
    let entry = app.join("app.contract");
    if reading.is_some() {
        edit_timing::finish(
            reading,
            "read manifest",
            json!({"bytes":manifest_bytes.len()}),
        );
    }
    let compiled_here;
    let (compiled, map) = if let Some(checked) = checked {
        checked
    } else {
        let compiling = timed();
        let (compiled, map) = compile_publication(&entry, census).map_err(|e| {
            let mut d = refusal(
                INPUT,
                e.message.clone(),
                "Repair the Contract source at the compiler's range",
            );
            if e.id == "contract-module-target-unsupported" {
                d.id = e.id;
            }
            let file = e.file.as_deref().unwrap_or(&entry);
            if let Ok(text) = std::fs::read_to_string(file) {
                let start = text
                    .split_inclusive('\n')
                    .take(e.span.line.saturating_sub(1) as usize)
                    .map(str::len)
                    .sum::<usize>();
                d.range = Some(exact_diag::Range::in_text(
                    file.strip_prefix(&app).unwrap_or(file).to_string_lossy(),
                    &text,
                    start + e.span.col.saturating_sub(1) as usize,
                    start + e.span.end_col.saturating_sub(1) as usize,
                ));
            }
            d
        })?;

        if compiling.is_some() {
            edit_timing::finish(
                compiling,
                "compile source",
                json!({"nodes":compiled.nodes.len(),"bindings":compiled.bindings.len()}),
            );
        }
        compiled_here = (compiled, map);
        &compiled_here
    };
    let mut addresses = address_check::diagnostics(compiled, map, &app)
        .map_err(|why| refusal(INPUT, why, "Repair the plan expression or URL template"))?;
    if let Some(last) = addresses.pop() {
        census.address_refusals = addresses;
        return Err(last.into());
    }
    let mut compiled = compiled.clone();
    admission::authored_data(&manifest)?;
    admission::omit_native_hatch_props(&mut compiled);
    grouped::neutral(&mut compiled);
    let reading = timed();
    let compiled_text = map.compiled_sources().collect::<BTreeMap<_, _>>();
    // The graph also finds package manifests, strings and icons. Resolve it over
    // the same Contract texts so the import loader does not open them again.
    let graph = contract::with_contract_texts(
        compiled_text
            .iter()
            .map(|(&path, &text)| (path.into(), text.into()))
            .collect(),
        || contract::source_graph(&entry),
    );
    if !graph.errors.is_empty() {
        return Err(refusal(
            INPUT,
            "The compiler source graph did not resolve",
            "Repair its unresolved source",
        )
        .into());
    }
    let editable = census.paint.is_some();
    let selected_design = map.compiled_design();
    let mut editable_inputs = std::collections::BTreeSet::new();
    let mut inputs = BTreeMap::from([("app.json".to_string(), manifest_bytes)]);
    let pinned: std::collections::BTreeSet<_> = graph
        .sources
        .iter()
        .filter(|s| matches!(s.origin, contract::Origin::Pinned(_)))
        .map(|s| s.path.as_path())
        .collect();
    for path in graph
        .sources
        .iter()
        .map(|s| s.path.as_path())
        .chain(compiled_text.keys().copied())
        .filter(|path| !pinned.contains(path))
    {
        let name = publication_input(&app, path)?;
        if editable
            && (path.extension().is_some_and(|ext| ext == "contract")
                || Some(path) == selected_design)
        {
            editable_inputs.insert(name);
        }
        let name = name.to_string_lossy().into_owned();
        if let std::collections::btree_map::Entry::Vacant(input) = inputs.entry(name) {
            let bytes = match compiled_text.get(path) {
                Some(text) => text.as_bytes().to_vec(),
                None => read_publication_input(path, input.key())?,
            };
            input.insert(bytes);
        }
    }
    for path in &graph.consulted {
        let name = publication_input(&app, path)?;
        if !compiled_text.contains_key(path.as_path()) {
            editable_inputs.remove(name);
        }
        let name = name.to_string_lossy().into_owned();
        if let std::collections::btree_map::Entry::Vacant(input) = inputs.entry(name) {
            let bytes = read_publication_input(path, input.key())?;
            input.insert(bytes);
        }
    }
    if reading.is_some() {
        edit_timing::finish(
            reading,
            "read input graph",
            json!({"bytes":inputs.values().map(Vec::len).sum::<usize>()}),
        );
    }
    let comparing = timed();
    let grouped_pointer = if options.fragment.is_none() {
        let grouped = grouped::pointer_checks(&compiled);
        census.pointer = viewport_pointer::lower(&mut compiled);
        grouped
    } else {
        grouped::PointerChecks::default()
    };
    let pointer_local_insets = projection::styles::reads_local_inset(&census.pointer.css);
    resource::sources::omit_unread_viewport(&mut compiled);
    census.row_markup = None;
    let mut readers = markup::row::Readers::inspect(&plan::Plan::new(&compiled), map, &app)?;
    let app_data_wasm_sha256 =
        match resource::sources::preserve_viewport_rows(&mut compiled, |plan| {
            app_data::specialize(plan, map, &app, &manifest)
        })? {
            Some(app_data::Input::TypeScript(bytes)) => {
                inputs.insert(app_data::MODULE.into(), bytes);
                None
            }
            Some(app_data::Input::Wasm(digest)) => Some(digest),
            None => None,
        };
    let mut plan = plan::Plan::new(&compiled);
    readers.check_baked(&plan, map, &app)?;
    census.length_stops = bindings::stops::Stops::collect(&plan, map, &entry);
    plan.facts.development = options.development;
    if commands::selected(&plan).scheme {
        let id = manifest["app"]["id"]
            .as_str()
            .ok_or_else(|| refusal(INPUT, "setScheme needs an app id", "Set app.id in app.json"))?;
        let digest = Sha256::digest(id.as_bytes());
        census.scheme_cookie = Some(commands::SchemeCookie {
            name: format!("exact-scheme-{digest:x}"),
            path: commands::scheme_path(&plan)
                .map_err(|why| refusal(INPUT, why, "Choose a cookie-safe app base path"))?,
        });
    }
    let collected = assets::collect(
        &plan,
        &app,
        census.asset_cache.as_deref(),
        !census.edit_only,
    )
    .map_err(|why| {
        refusal(
            INPUT,
            why,
            "Restore the referenced asset inside the app directory",
        )
    })?;
    #[cfg(test)]
    {
        census.asset_work = (collected.reads, collected.hashed);
    }
    let mut assets = collected.files;
    let mut external_inputs = BTreeMap::new();
    let snapshot = snapshot::Snapshot::read(manifest.get("web"), &app, &mut external_inputs)?;
    plan.facts.drawings = drawing::Drawings::read(
        manifest.get("web_drawers"),
        &plan,
        map,
        &app,
        &mut external_inputs,
        &mut assets,
        drawing_transport,
    )
    .map_err(|why| {
        refusal(
            INPUT,
            why,
            "Rebuild the app-local drawer from the Contract call and declare its fixed memory size",
        )
    })?;
    census.drawings = plan.facts.drawings.clone();
    editable_inputs.retain(|name| !external_inputs.contains_key(name.to_string_lossy().as_ref()));
    inputs.extend(external_inputs);
    let literal_mode =
        !options.development && options.fragment.is_none() && window_mode::bare(&plan).is_some();
    let style_candidate = resource::has_live_style(&plan);
    let drag = height_drag::admit(&plan, map, &app, snapshot.is_some())?;
    admission::admit(
        &plan,
        &manifest,
        map,
        &app,
        snapshot.is_some(),
        style_candidate || drag,
        census,
    )?;
    let base_live = (drag || resource::live(&plan, snapshot.is_some())) && !literal_mode;
    grouped::admit(&plan, map, &app, census, &grouped_pointer);
    let viewport_meta = projection::props::viewport_meta(&plan, options.fragment.is_some())
        .map_err(|(site, why)| {
            let mut diagnostic = refusal(
                diagnostic::STATIC,
                why,
                "Give the standalone document one constant viewport policy",
            );
            diagnostic.range = provenance::range(map, site, &app).ok();
            diagnostic
        });
    let mut digest = Sha256::new();
    digest.update(b"exact-static-web-v1\0");
    for (name, bytes) in &inputs {
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name);
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    }
    assets::fingerprint(&mut digest, &collected.fingerprints, &inputs);
    if let Some(wasm) = &app_data_wasm_sha256 {
        digest.update(b"exact-app-data-wasm\0");
        digest.update(wasm.as_bytes());
    }
    digest.update(plan.encode());
    digest.update([u8::from(options.development)]);
    if census.session_selection {
        digest.update(b"exact-session-selection\0");
    }
    digest.update(options.fragment.as_deref().unwrap_or("").as_bytes());
    let hash = format!("{:x}", digest.finalize());
    if comparing.is_some() {
        edit_timing::finish(
            comparing,
            "plan admission and input digest",
            json!({"nodes":plan.nodes.len(),"asset_reads":collected.reads,"asset_bytes_hashed":collected.hashed}),
        );
    }
    if census.edit_only && !collected.fingerprints.is_empty() {
        census.asset_cache = Some(std::sync::Arc::new(collected.fingerprints.clone()));
    }
    if let Some(paint) = &mut census.paint {
        let mut environment = Sha256::new();
        for (name, bytes) in &inputs {
            if !editable_inputs.contains(Path::new(name)) {
                environment.update((name.len() as u64).to_le_bytes());
                environment.update(name);
                environment.update((bytes.len() as u64).to_le_bytes());
                environment.update(bytes);
            }
        }
        assets::fingerprint(&mut environment, &collected.fingerprints, &inputs);
        environment.update(app_data_wasm_sha256.as_deref().unwrap_or("").as_bytes());
        let environment = format!("{:x}", environment.finalize());
        census.edit_environment.clone_from(&environment);
        let delta = (|| {
            let current = paint.current.as_ref().ok_or("no retained paint baseline")?;
            let shift = paint
                .shift
                .take()
                .ok_or("edit does not replace one fixed literal")?;
            if snapshot.is_some() {
                return Err("snapshot inputs need settlement");
            }
            current.delta(
                &plan,
                (&environment, &census.pointer.css),
                paint.token,
                paint.author_color.as_deref(),
                shift,
                #[cfg(test)]
                paint.seed,
            )
        })();
        #[cfg(test)]
        {
            paint.fallback = delta.as_ref().err().copied();
        }
        paint.delta = delta.ok();
        paint.draft = Some((compiled.clone(), environment, census.pointer.css.clone()));
        if paint.delta.is_some() {
            return Ok(Prepared {
                inputs_sha256: hash,
                ..Prepared::default()
            });
        }
    }
    let comparing = timed();
    census.plan(&plan);
    let receipt = recording
        .map(|options| {
            build_record::Receipt::new(
                options,
                &hash,
                app.clone(),
                inputs,
                &collected.fingerprints,
                app_data_wasm_sha256.as_deref(),
            )
        })
        .transpose()?;
    let exact_paths = match manifest.get("web_host") {
        None => false,
        Some(v) if v == "exact-path" => true,
        Some(v) if v == "patterns" => false,
        Some(_) => {
            return Err(refusal(
                INPUT,
                "Unknown web_host capability",
                "Set web_host to patterns or exact-path",
            )
            .into());
        }
    };
    let routed = routes::enabled(&plan) && snapshot.is_none();
    if routed {
        regions::admit_stack_entry(&plan)?;
    }
    let (mut routes, mut route_table, shells) = if routed {
        let (routes, table, shells) = routes::documents(&plan, exact_paths)?;
        (
            routes,
            Some(table),
            shells
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>(),
        )
    } else {
        (
            routes::static_documents(&plan)?,
            None,
            std::collections::BTreeSet::new(),
        )
    };
    if let Some(table) = &mut route_table {
        head::cold_documents(&plan, &mut routes, table)
            .map_err(|why| refusal(diagnostic::STATIC, why, "Provide a finite cold URL closure"))?;
        head::entry_documents(&plan, manifest.get("web_entries"), &mut routes, table).map_err(
            |why| {
                refusal(
                    diagnostic::INPUT,
                    why,
                    "Declare canonical web_entries within the cold URL ceiling",
                )
            },
        )?;
    }
    if let Some(snapshot) = &snapshot {
        for url in &snapshot.url_states {
            if exact_route::canonical(url) != *url
                || !projection::boot(compiled.clone(), url)?.route_matches(url)
            {
                return Err(refusal(
                    INPUT,
                    format!("Unreachable snapshot URL {url}"),
                    "Declare a canonical URL in the routes table",
                )
                .into());
            }
            if !routes.iter().any(|(u, _)| u == url) {
                routes.push((url.clone(), format!("snapshots/{}.html", routes.len())));
            }
        }
    }
    #[cfg(test)]
    census.route_cases.clone_from(&routes);
    if options.fragment.is_none() {
        if let Some(site) = routes::split::unwitnessed(&plan, &routes)? {
            let mut diagnostic = refusal(
                diagnostic::STATIC,
                "navigationSplit belongs on the stack's root visit pane and must appear in a cold document",
                "Move the width to a pane that renders the stack's root visit",
            );
            diagnostic.range = provenance::range(map, site, &app).ok();
            return Err(diagnostic.into());
        }
    }
    let snapshot_data =
        snapshot.is_some() && plan.bindings.iter().any(|b| projection::props::dataset(&b));
    let development_view = options.development && !snapshot_data;
    let without_drawing = plan
        .facts
        .drawings
        .enabled()
        .then(|| plan::Plan::new(&compiled));
    census.mixed = routed && routes.iter().any(|(url, _)| !routes::varies(&plan, url));
    let mut files = assets;
    let mut elements = BTreeMap::new();
    if let Some(table) = route_table {
        files.insert("routes.json".into(), table);
    }
    if snapshot.is_some() {
        files.insert(
            "routes.json".into(),
            serde_json::to_vec(&routes.iter().cloned().collect::<BTreeMap<_, _>>()).unwrap(),
        );
    }
    if comparing.is_some() {
        edit_timing::finish(
            comparing,
            "select routes",
            json!({"nodes":plan.nodes.len(),"routes":routes.len()}),
        );
    }
    let mut statuses = BTreeMap::new();
    let all_tabs = tab_keys::select(&plan);
    plan.facts.authored_tab_keys.clone_from(&all_tabs.authored);
    let mut tabs_by_document = BTreeMap::new();
    let mut document_files = std::collections::BTreeSet::new();
    let mut document_caps = BTreeMap::new();
    let supports_regions = options.fragment.is_none()
        && snapshot.is_none()
        && !routes::split::selected(&plan)
        && !plan.facts.drawings.enabled();
    let literal_regions = supports_regions
        && routed
        && matches!(cold_entries, ColdEntries::Automatic)
        && regions::literal::admitted(&plan, &routes, census, &all_tabs);
    let request_regions = supports_regions
        && match cold_entries {
            ColdEntries::Automatic => regions::eligible(&plan) && regions::can_defer(&plan),
            ColdEntries::Full => false,
            ColdEntries::CompareDeferred => regions::eligible(&plan),
        };
    census.split_regions = !options.development && (request_regions || literal_regions);
    census.literal_regions = literal_regions;
    let baked_stack = census.split_regions && !regions::stack_views(&plan).is_empty();
    census.route_launch = options.fragment.is_none() && snapshot.is_none();
    let mut control_needs = BTreeMap::new();
    let mut route_records = Vec::new();
    let mut long_list_hints = BTreeMap::new();
    let mut readonly_sites = std::collections::BTreeSet::new();
    let mut region_links = BTreeMap::new();
    let mut region_scripts = BTreeMap::new();
    if route_batch::eligible(
        &plan,
        options,
        census,
        routes.len(),
        snapshot.is_none() && readers.is_empty() && !all_tabs.enabled && viewport_meta.is_ok(),
    ) {
        let cfg = route_batch::BatchConfig::new(
            (&compiled, map, &app, &entry, &routes, &shells),
            (
                routed,
                request_regions,
                literal_regions,
                baked_stack,
                base_live,
                style_candidate,
                pointer_local_insets,
            ),
            (title, lang, viewport_meta.as_ref().unwrap()),
            census,
        );
        route_batch::run(
            &cfg,
            route_batch::BatchTarget {
                files: &mut files,
                document_files: &mut document_files,
                document_caps: &mut document_caps,
                statuses: &mut statuses,
                route_records: &mut route_records,
                region_links: &mut region_links,
                region_scripts: &mut region_scripts,
                control_needs: &mut control_needs,
                readonly_sites: &mut readonly_sites,
                elements: &mut elements,
                long_list_hints: &mut long_list_hints,
                census,
            },
        )?;
    } else {
        for (url, file) in &routes {
            census.mode_css.clear();
            let pattern_shell = shells.contains(file) || file == "404.html";
            census.pattern_cover =
                pattern_shell || !plan.query_params.is_empty() && !url.contains('?');
            census.defer_cover =
                !routed || request_regions && (!baked_stack || census.pattern_cover);
            census.ink_order = "";
            let previous = census
                .refusals
                .keys()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>();
            let starting = timed();
            let runner = projection::boot(compiled.clone(), url);
            if starting.is_some() {
                edit_timing::finish(
                    starting,
                    "boot route",
                    json!({"route":url,"nodes":plan.nodes.len()}),
                );
            }
            let projecting = timed();
            let (mut page, route_proof, route_draws, visible_sites) = runner
                .and_then(|mut runner| {
                    if !readers.is_empty() {
                        let bake = markup::row::Bake::prepare(
                            &plan,
                            &runner,
                            std::mem::take(&mut readers),
                        )
                        .map_err(projection::unsupported)?;
                        census.row_markup = Some(std::rc::Rc::new(bake));
                    }
                    if let Some(snapshot) = &snapshot {
                        if snapshot_data {
                            admission::snapshot_data(&plan, &runner, url, map, &app)?;
                        }
                        snapshot.settle(&mut runner, census)?;
                        if snapshot_data && options.development {
                            for id in 0..plan.resources.len() {
                                census.record(format!("resource {id}"), "build");
                            }
                        }
                    }
                    let route_draws = plan.facts.drawings.on_route(&plan, &runner);
                    let proof = (routed
                        && options.fragment.is_none()
                        && (!options.development || all_tabs.enabled)
                        && snapshot.is_none()
                        && !window_mode::enabled(&plan)
                        && !route_draws)
                        .then(|| {
                            native_route::prove_with_runner(&plan, Some(&runner), map, &app, url)
                        });
                    let native = proof.as_ref().is_some_and(native_route::Proof::is_static);
                    census.native = native && !options.development;
                    census.mixed |= census.native;
                    let independent = census.native || !routed && !options.development;
                    let drawless_plan = without_drawing
                        .as_ref()
                        .filter(|_| independent && !route_draws);
                    let document_plan = drawless_plan.unwrap_or(&plan);
                    document_caps.insert(
                        file.clone(),
                        chunk_api::ChunkCapabilities {
                            links_wasm: document_plan.facts.drawings.enabled(),
                            links_verified_workers: document_plan.facts.drawings.uses_worker(),
                        },
                    );
                    census.drawings.clone_from(&document_plan.facts.drawings);
                    let base_live = drawless_plan.map_or(base_live, |plan| {
                        (drag || resource::live(plan, snapshot.is_some())) && !literal_mode
                    });
                    let publishes_runtime = !routed
                        || routes::varies(document_plan, url)
                        || resource::sources::platforms(&plan)
                        || window_mode::enabled(&plan);
                    let activates = !census.native && publishes_runtime;
                    let grouped = grouped::selected(document_plan);
                    let can_change_route = (all_tabs.enabled || grouped)
                        && plan.router.is_some()
                        && !native
                        && publishes_runtime
                        && base_live
                        && (routes::input(&plan) || request_regions)
                        && (!request_regions
                            || pattern_shell
                            || regions::continues(&plan, &runner)
                                .map_err(projection::unsupported)?);
                    let current;
                    let tabs = if all_tabs.enabled && plan.router.is_some() {
                        if can_change_route {
                            &all_tabs
                        } else {
                            current = tab_keys::applies(&plan, &runner)
                                .map_err(projection::unsupported)?;
                            &current
                        }
                    } else {
                        &all_tabs
                    };
                    census.authored_tab_keys.clone_from(&tabs.authored);
                    if tabs.enabled {
                        tabs_by_document.insert(file.clone(), !tabs.authored.is_empty());
                    }
                    let mut page = projection::project_with_plan(
                        document_plan,
                        &runner,
                        map,
                        &app,
                        &routes,
                        census,
                        development_view || activates && base_live,
                        style_candidate && (development_view || activates && snapshot.is_none()),
                    )?;
                    if grouped {
                        let writes_router = (options.development || activates && base_live)
                            && document_plan
                                .router
                                .is_some_and(|id| active::writable(document_plan).contains(&id.0));
                        // The development surface can open any declared route in place.
                        let development_open =
                            options.development && document_plan.router.is_some();
                        page.grouped_style = grouped::document_sheet(
                            document_plan,
                            &runner,
                            can_change_route || writes_router || development_open,
                        );
                    }
                    if !options.development && options.fragment.is_none() {
                        list_hint::collect(&plan, &runner, map, &app, file, &mut long_list_hints);
                    }
                    let visible_sites = if census.split_regions {
                        regions::visible_sites(&runner).map_err(projection::unsupported)?
                    } else {
                        Vec::new()
                    };
                    Ok((page, proof, route_draws, visible_sites))
                })
                .map_err(|mut d| {
                    if file == "404.html" {
                        d.message = format!("Authored notfound route: {}", d.message);
                    }
                    d
                })?;
            if projecting.is_some() {
                edit_timing::finish(
                    projecting,
                    "project route",
                    json!({
                        "route":url,"scratch_html":page.html.len(),"ranges":page.elements.len(),
                        "sites":census.sites.len(),"style_records":census.styles.len()
                    }),
                );
            }
            let comparing = timed();
            if file == "404.html" {
                for (key, d) in &mut census.refusals {
                    if !previous.contains(key) {
                        d.message = format!("Authored notfound route: {}", d.message);
                    }
                }
            }
            if let Some(status) = page.head.status {
                statuses.insert(file.clone(), status);
            }
            let root_css = if page.root_height {
                projection::styles::ROOT_CHAIN
            } else if routes::joined(&plan) {
                "html,body{height:100%}"
            } else {
                ""
            };
            if page.paired_paint && census.edit_scripts.is_some() {
                census.paired_documents.insert(file.clone());
            }
            let scheme =
                (page.paired_paint || !page.grouped_style.is_empty()).then_some(census.edit_scheme);
            let mode_css = census.mode_css.values().cloned().collect::<String>();
            if census.edit_scripts.is_some() && !mode_css.is_empty() {
                census.edit_mode_css.insert(file.clone(), mode_css.clone());
            }
            let viewport = if page.viewport_activation {
                resource::sources::paint_guard(
                    &plan,
                    census.fragment.is_none(),
                    page.viewport_reads.as_ref(),
                )
                .map_err(|why| {
                    refusal(
                        diagnostic::STATIC,
                        why,
                        "Preserve the platform activation guard",
                    )
                })?
            } else {
                String::new()
            };
            let viewport_meta = viewport_meta.as_ref().map_err(Clone::clone)?;
            if let Some(scripts) = &mut census.edit_scripts {
                scripts.route(
                    file,
                    [
                        &viewport,
                        viewport_meta,
                        &page.request_head.html,
                        &page.shape_data,
                        page.edit_activation.as_deref().unwrap_or(&page.activation),
                    ],
                    tabs_by_document.get(file).copied(),
                );
            }
            use projection::styles::{html_css, local_insets, HtmlCss};
            let mut layout_css = census.layout_defaults.css()
                + html_css(&mode_css, HtmlCss::StyleElement).as_ref()
                + html_css(&census.pointer.css, HtmlCss::StyleElement).as_ref()
                + html_css(&page.grouped_style, HtmlCss::StyleElement).as_ref();
            layout_css.push_str(html_css(&page.drag_style, HtmlCss::StyleElement).as_ref());
            if page.destructive_ink {
                let button_scheme = (scheme.is_none() && census.scheme_cookie.is_none())
                    .then_some(census.edit_scheme);
                layout_css.push_str(&projection::props::destructive::stylesheet(button_scheme));
            }
            if census.local_insets
                || pointer_local_insets
                || projection::styles::reads_local_inset(&page.grouped_style)
            {
                local_insets(
                    &mut layout_css,
                    if options.fragment.is_some() {
                        ":scope"
                    } else {
                        ":root"
                    },
                );
            }
            let covering = if page.covered && page.split_style.is_empty() {
                output::COVERING_CSS
            } else {
                ""
            };
            let mut root_css = format!("{root_css}{layout_css}{covering}{}", page.split_style);
            if let Some(scheme) = scheme {
                output::append_scheme(&mut root_css, scheme);
            }
            let editable_sheet = census.edit_scripts.is_some() && options.fragment.is_none();
            if editable_sheet {
                census.edit_sheets.insert(file.clone(), root_css.clone());
            }
            if census.edit_only {
                if comparing.is_some() {
                    edit_timing::finish(
                        comparing,
                        "collect script parts and viewport policy",
                        json!({"route":url}),
                    );
                }
                continue;
            }
            if !viewport.is_empty() {
                page.html.insert_str(0, &viewport);
            }
            let html = match &options.fragment {
                None => output::open_document(
                    title,
                    lang,
                    &page,
                    (census.ink_order, &root_css),
                    viewport_meta,
                    editable_sheet,
                ),
                Some(root) => {
                    let scheme = scheme
                        .map(|scheme| format!(";color-scheme:{scheme}"))
                        .unwrap_or_default();
                    const SHEET: &str = " data-exact-mode-sheet";
                    let sheet = if mode_css.is_empty() { "" } else { SHEET };
                    let style_body = crate::sanitize::escape_inline_style(&format!(
                    "@scope (#{root}){{:scope{{font:1rem system-ui,sans-serif{scheme}}}{layout_css}}}"
                ));
                    format!("<style{sheet}>{style_body}</style>{}", page.html)
                }
            };

            if !options.development && options.fragment.is_none() && snapshot.is_none() {
                route_records.push(native_route::RouteRecord::new(
                    url.clone(),
                    file.clone(),
                    route_proof,
                    route_draws,
                    window_mode::enabled(&plan),
                    &page,
                    !viewport.is_empty(),
                ));
            }
            if page
                .control_hooks
                .as_ref()
                .is_some_and(|h| h.event_dispatch().is_some())
            {
                readonly_sites.extend(page.control_needs.readonly_sites());
            }
            if page.control_needs.early_input.is_some() || !page.control_needs.union.is_empty() {
                control_needs.insert(file.clone(), page.control_needs);
            }
            for (path, range) in page.elements {
                elements.insert(format!("{url}#{path}"), range);
            }
            if !page.region_links.is_empty() {
                region_links.insert(file.clone(), page.region_links);
            }
            if census.split_regions {
                if let Some(view) = page.activation_view {
                    region_scripts.insert(
                        file.clone(),
                        regions::Document {
                            cold: page.cold,
                            rebind_controls: page.rebind_controls,
                            activation: html.len() - page.activation.len()..html.len(),
                            shape_bytes: if literal_regions {
                                page.shape_data.len()
                            } else {
                                0
                            },
                            view,
                            edits: page.region_edits,
                            sites: page.region_sites,
                            visible: visible_sites,
                            covered: page.covered,
                            pattern_shell,
                            early_controls: page
                                .control_hooks
                                .as_ref()
                                .is_some_and(|hooks| hooks.activates_early()),
                        },
                    );
                }
            }
            document_files.insert(file.clone());
            files.insert(file.clone(), html.into_bytes());
        }
    }
    if !statuses.is_empty() {
        if let Some(bytes) = files.get_mut("routes.json") {
            let mut rows: serde_json::Value = serde_json::from_slice(bytes)
                .map_err(|e| refusal(INPUT, e.to_string(), "Restore the route table"))?;
            if let Some(rows) = rows.as_array_mut() {
                if let Some(status) = statuses.get("404.html") {
                    rows.push(json!({"notfound":true,"document":"404.html","status":status}));
                }
                for row in rows {
                    if row.get("redirect").is_none() {
                        if let Some(status) = row["document"].as_str().and_then(|f| statuses.get(f))
                        {
                            row["status"] = json!(status);
                        }
                    }
                }
            }
            *bytes = serde_json::to_vec(&rows).unwrap();
        }
    }
    let mut split = native_route::SplitOutcome::default();
    if census.split_regions {
        split = regions::split(
            &plan,
            literal_regions,
            &routes,
            &region_links,
            &region_scripts,
            &mut files,
            census,
        )
        .map_err(|why| {
            refusal(
                diagnostic::STATIC,
                why,
                "Restore the region emission boundary",
            )
        })?;
        if all_tabs.enabled {
            tabs_by_document.extend(
                split
                    .shells
                    .iter()
                    .map(|(_, file)| (file.clone(), !all_tabs.authored.is_empty())),
            );
        }
        for (source, shell) in &split.shells {
            if let Some(&caps) = document_caps.get(source) {
                document_caps.insert(shell.clone(), caps);
            }
        }
        document_files.extend(split.shells.iter().map(|(_, file)| file.clone()));
    }
    let mut tab_scripted = std::collections::BTreeSet::new();
    for file in &document_files {
        let bytes = files.get_mut(file).expect("a published document exists");
        if let Some(authored) = tabs_by_document.remove(file) {
            tab_scripted.insert(file.clone());
            tab_keys::emit(bytes, options.fragment.as_deref(), authored);
        }
        if options.fragment.is_none() {
            bytes.extend_from_slice(output::DOCUMENT_END.as_bytes());
        }
    }
    if let Some(regions) = census.regions.as_mut() {
        regions["policies"] = chunk_api::policies(&split.scripted, &files, &document_caps)
            .map_err(|why| refusal(diagnostic::STATIC, why, "Restore the region boot"))?;
    }
    let static_route_reasons = native_route::settle_reasons(
        &plan,
        map,
        &app,
        route_records,
        &split,
        &tab_scripted,
        literal_regions,
    );
    if !census.edit_only {
        files
            .entry("404.html".into())
            .or_insert_with(|| output::default_not_found(lang));
    }
    if options.fragment.is_none() && !census.edit_only {
        chunk_api::emit_build_csp(&document_files, &mut files, &document_caps)
            .map_err(|why| refusal(diagnostic::STATIC, why, "Restore the document CSP head"))?;
    }
    if options.development && !census.edit_only {
        let table = provenance::Provenance {
            version: 1,
            inputs_sha256: hash.clone(),
            elements,
        };
        files.insert(
            "provenance.json".into(),
            serde_json::to_vec(&table)
                .map_err(|e| refusal(diagnostic::IO, e.to_string(), "Rebuild the site"))?,
        );
    }
    if style_candidate && snapshot.is_none() && !base_live && !census.live_style {
        admission::admit_static(&plan, map, &app, census)?;
    }
    if census.refusals.is_empty() {
        census.finish(&plan, base_live || census.live_style)?;
    }
    let mut warnings: Vec<_> = readonly_sites
        .into_iter()
        .map(|site| control::readonly_diagnostic(site, map, &app))
        .collect();
    if census.emitted_live && (options.development || routes::enabled(&plan)) {
        warnings.extend(routes::kept_values_note(&plan, map, &app));
    }
    let lowering_witness = Some(witness::build_witness(
        &compiled,
        &witness::canonical_artifact_bytes(&files),
        &hash,
    ));
    Ok(Prepared {
        regions: census.regions.clone(),
        closure: json!(census.emitted),
        control_needs,
        static_route_reasons,
        long_list_hints,
        warnings,
        files,
        assets: collected.fingerprints,
        inputs_sha256: hash,
        receipt,
        app_data_wasm_sha256,
        lowering_witness,
    })
}

fn valid_root(root: &str) -> bool {
    root.bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && root
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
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
mod mode_census_tests;
