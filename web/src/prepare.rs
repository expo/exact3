use std::{collections::BTreeMap, path::Path};

use exact_diag::Diagnostic;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{
    address_check, admission, agent_manifest, app_data, assets, bindings, build_record, census,
    chunk_api, commands, control, delivery, diagnostic, drawing, edit_timing, grouped, head,
    height_drag, markup, native_route, output, plan, plan_overlay, projection, provenance, regions,
    resource, routes as web_routes, sdui, snapshot, tab_keys, url_inputs, window_mode, witness,
    Build, ColdEntries, Compiled, Prepared,
};

mod routes;

pub(crate) fn prepare_for_with_overlays(
    overlays: &contract::CompileOverlays,
    options: &Build,
    census: &mut census::Census,
    recording: Option<&build_record::Recording<'_>>,
    cold_entries: ColdEntries,
    drawing_transport: drawing::Transport,
    checked: Option<&Compiled>,
) -> Result<Prepared, Vec<Diagnostic>> {
    let mut router_cache = plan::RouterCache::default();
    let mut result = prepare_inner(
        overlays,
        options,
        census,
        &mut router_cache,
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
        census.agent_manifest = previous.agent_manifest;
        #[cfg(test)]
        {
            census.omit = previous.omit;
            census.first_expression_refusal = previous.first_expression_refusal;
            census.seed_release_omissions = previous.seed_release_omissions;
            census.publication_work = previous.publication_work;
            census.scan_route_patterns = previous.scan_route_patterns;
        }
        result = prepare_inner(
            overlays,
            options,
            census,
            &mut router_cache,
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
        (Ok(prepared), true) => {
            if census.edit_only && !prepared.assets.is_empty() {
                census.asset_cache = Some(std::sync::Arc::new(prepared.assets.clone()));
            }
            Ok(prepared)
        }
        (Err(d), true) => {
            let mut errors = std::mem::take(&mut census.additional_refusals);
            errors.push(*d);
            Err(errors)
        }
        (result, false) => {
            let app = options.app.canonicalize().unwrap();
            let compiled;
            let (plan, map) = if let Some(checked) = checked {
                checked
            } else {
                let mut ctx = overlays.to_ctx();
                compiled = compile_publication_in(&mut ctx, &app.join("app.contract"), census)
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

pub(crate) fn compile_publication_in(
    ctx: &mut contract::CompileCtx,
    entry: &Path,
    census: &mut census::Census,
) -> Result<(exact_plan::Plan, contract::SourceMap), Vec<contract::CompileError>> {
    let development = census.development;
    #[cfg(test)]
    let development = development || census.seed_release_omissions;
    let (plan, map) = ctx.compile_path_mapped_with_omissions(entry, development)?;
    #[cfg(test)]
    {
        census.omitted_records += map.omitted_style_record_count();
    }
    Ok((plan, map))
}

#[allow(clippy::too_many_arguments)]
fn prepare_inner(
    overlays: &contract::CompileOverlays,
    options: &Build,
    census: &mut census::Census,
    router_cache: &mut plan::RouterCache,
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
    let entry = app.join("app.contract");
    let compiled_here;
    let (compiled, map) = if let Some(checked) = checked {
        checked
    } else {
        let compiling = timed();
        let mut ctx = overlays.to_ctx();
        let (compiled, map) =
            compile_publication_in(&mut ctx, &entry, census).map_err(|errors| {
                let mut diagnostics = errors
                    .into_iter()
                    .map(|error| admission::compile_refusal(error, &entry, &app));
                census.additional_refusals.extend(&mut diagnostics);
                Box::new(
                    census
                        .additional_refusals
                        .pop()
                        .expect("compiler refused with a diagnostic"),
                )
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
    let reading = timed();
    let (admitted, manifest_bytes) = map
        .admitted_manifest()
        .expect("publication holds its admitted manifest");
    if !admitted.declared {
        return Err(refusal(
            IO,
            "Cannot read app.json",
            "Provide the app manifest with its name",
        )
        .into());
    }
    let manifest = &admitted.json;
    admission::authored_account(manifest)?;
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
        .unwrap_or(&admitted.name);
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
    if reading.is_some() {
        edit_timing::finish(
            reading,
            "select admitted manifest",
            json!({"bytes":manifest_bytes.len()}),
        );
    }
    admission::account_sources(compiled, map, &app, manifest)?;
    let mut addresses = address_check::diagnostics(compiled, map, &app)
        .map_err(|why| refusal(INPUT, why, "Repair the plan expression or URL template"))?;
    if let Some(last) = addresses.pop() {
        census.additional_refusals = addresses;
        return Err(last.into());
    }
    let stage_a = plan_overlay::lower_stage_a(compiled, manifest)?;
    let reading = timed();
    let compiled_text = map.compiled_sources().collect::<BTreeMap<_, _>>();
    // The graph also finds package manifests, strings and icons. Resolve it over
    // the same Contract texts so the import loader does not open them again.
    let mut graph_overlays = overlays.clone();
    graph_overlays.set_contract_texts(
        compiled_text
            .iter()
            .map(|(&path, &text)| (path.into(), text.into()))
            .collect(),
    );
    let graph = match graph_overlays.to_ctx().source_graph_base(&entry) {
        Ok(base) => base.tail_with_design_in(&graph_overlays, map.compiled_design()),
        Err(graph) => graph,
    };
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
    let mut inputs = BTreeMap::from([("app.json".to_string(), manifest_bytes.to_vec())]);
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
        let name = provenance::input(&app, path)?;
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
                None => provenance::read_input(path, input.key())?,
            };
            input.insert(bytes);
        }
    }
    for path in &graph.consulted {
        let name = provenance::input(&app, path)?;
        if !compiled_text.contains_key(path.as_path()) {
            editable_inputs.remove(name);
        }
        let name = name.to_string_lossy().into_owned();
        if let std::collections::btree_map::Entry::Vacant(input) = inputs.entry(name) {
            let bytes = provenance::read_input(path, input.key())?;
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
    let (grouped_pointer, stage_c) =
        plan_overlay::lower_stage_bc(&stage_a, options.fragment.is_some(), census);
    let pointer_local_insets = projection::styles::reads_local_inset(&census.pointer.css);
    census.row_markup = None;
    let mut readers = markup::row::Readers::inspect(&plan::Plan::new(&stage_c), map, &app)?;
    let (app_data_wasm_sha256, specialized) =
        match resource::sources::preserve_viewport_rows(&stage_c, |plan| {
            app_data::specialize(plan, map, &app, manifest)
        })? {
            Some((app_data::Input::TypeScript(bytes), plan)) => {
                inputs.insert(app_data::MODULE.into(), bytes);
                (None, Some(plan))
            }
            Some((app_data::Input::Wasm(digest), plan)) => (Some(digest), Some(plan)),
            None => (None, None),
        };
    let compiled: &exact_plan::Plan = specialized.as_ref().unwrap_or(&stage_c);
    let location_params = web_routes::location_params(compiled);
    let location_rows = web_routes::location_rows(compiled, &location_params);
    let locations = web_routes::CheckedLocations::new(&location_rows);
    let mut plan = plan::Plan::new(compiled);
    plan.locations = Some(&locations);
    #[cfg(test)]
    census.observe_routes(&mut plan);
    readers.check_baked(&plan, map, &app)?;
    census.length_stops = bindings::stops::Stops::collect(&plan, map, &entry);
    plan.facts.development = options.development;
    census.app_id = manifest["app"]["id"].as_str().map(str::to_owned);
    plan.facts.app_id = census.app_id.clone();
    census.web_auth = contract::web_auth(manifest).ok().flatten();
    census.webpage_origin = manifest["app"]["origin"]
        .as_str()
        .or_else(|| manifest["app"]["webpageOrigin"].as_str())
        .map(str::to_owned);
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
        manifest,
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
    let router_key = digest.clone().finalize().into();
    digest.update([u8::from(options.development)]);
    if census.session_selection {
        digest.update(b"exact-session-selection\0");
    }
    let delivery_canonical =
        delivery::prepare_for_build(&options.app, options.fragment.is_some(), &mut digest)?;
    if census.agent_manifest && options.fragment.is_none() {
        digest.update(b"exact-agent-manifest\0");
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
                assets: collected.fingerprints,
                ..Prepared::default()
            });
        }
    }
    plan.router_cache = Some(router_cache.for_publication(router_key));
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
    let routed = web_routes::enabled(&plan) && snapshot.is_none();
    if routed {
        regions::admit_stack_entry(&plan)?;
    }
    let (mut route_list, mut route_table, shells) = if census.embed.is_some() {
        (
            vec![("/".into(), "index.js".into())],
            None,
            Default::default(),
        )
    } else if routed {
        let (routes, table, shells) = web_routes::documents(&plan, exact_paths)?;
        (routes, Some(table), shells)
    } else {
        (
            web_routes::literal_documents(&plan)?,
            None,
            Default::default(),
        )
    };
    if let Some(table) = &mut route_table {
        let mut known = head::KnownUrls::new(&route_list, &shells);
        head::cold_documents(&plan, &mut route_list, table, &mut known)
            .map_err(|why| refusal(diagnostic::STATIC, why, "Provide a finite cold URL closure"))?;
        head::entry_documents(
            &plan,
            manifest.get("web_entries"),
            &mut route_list,
            table,
            &mut known,
        )
        .map_err(|why| {
            refusal(
                diagnostic::INPUT,
                why,
                "Declare canonical web_entries within the cold URL ceiling",
            )
        })?;
    }
    if let Some(snapshot) = &snapshot {
        for url in &snapshot.url_states {
            if exact_route::canonical(url) != *url || !plan.boot(url)?.route_matches(url) {
                return Err(refusal(
                    INPUT,
                    format!("Unreachable snapshot URL {url}"),
                    "Declare a canonical URL in the routes table",
                )
                .into());
            }
            if !route_list.iter().any(|(u, _)| u == url) {
                route_list.push((url.clone(), format!("snapshots/{}.html", route_list.len())));
            }
        }
    }
    #[cfg(test)]
    census.route_cases.clone_from(&route_list);
    if options.fragment.is_none() {
        if let Some(site) = web_routes::split::unwitnessed(&plan, &route_list)? {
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
        .then(|| plan::Plan::new(compiled));
    census.mixed = routed
        && route_list
            .iter()
            .any(|(url, _)| !web_routes::varies(&plan, url));
    output::check_document_assets(&route_list, &collected.fingerprints)?;
    let mut files = assets;
    if let Some(table) = route_table {
        files.insert("routes.json".into(), table);
    }
    if snapshot.is_some() {
        files.insert(
            "routes.json".into(),
            serde_json::to_vec(&route_list.iter().cloned().collect::<BTreeMap<_, _>>()).unwrap(),
        );
    }
    if comparing.is_some() {
        edit_timing::finish(
            comparing,
            "select routes",
            json!({"nodes":plan.nodes.len(),"routes":route_list.len()}),
        );
    }
    let mut document_statuses = BTreeMap::new();
    let all_tabs = tab_keys::select(&plan);
    plan.facts.authored_tab_keys.clone_from(&all_tabs.authored);
    let supports_regions = options.fragment.is_none()
        && census.embed.is_none()
        && snapshot.is_none()
        && !web_routes::split::selected(&plan)
        && !plan.facts.drawings.enabled();
    let literal_regions = supports_regions
        && routed
        && matches!(cold_entries, ColdEntries::Automatic)
        && regions::literal::admitted(&plan, &route_list, census, &all_tabs);
    let request_regions = supports_regions
        && match cold_entries {
            ColdEntries::Automatic => regions::eligible(&plan) && regions::can_defer(&plan),
            ColdEntries::Full => false,
            ColdEntries::CompareDeferred => regions::eligible(&plan),
        };
    census.split_regions = !options.development && (request_regions || literal_regions);
    census.data_regions = supports_regions
        && routed
        && !(options.development || census.split_regions || census.edit_only)
        && matches!(cold_entries, ColdEntries::Automatic)
        && regions::data_split::admitted(&plan, &route_list, map);
    census.shared_region_url = census.split_regions
        && request_regions
        && !census.edit_only
        && regions::share_url(shells.len(), route_list.len(), plan.routes.len());
    #[cfg(test)]
    if census.publication_work.share_by_shells {
        census.shared_region_url &= shells.len() >= 8;
    }
    census.deferred_route_hrefs = if census.shared_region_url {
        url_inputs::shared_hrefs(&plan)
    } else {
        Default::default()
    };
    census.literal_regions = literal_regions;
    let baked_stack = census.split_regions && !regions::stack_views(&plan).is_empty();
    census.route_launch =
        options.fragment.is_none() && census.embed.is_none() && snapshot.is_none();
    let mut projected = routes::project(
        &routes::RouteContext {
            options,
            plan: &plan,
            map,
            app: &app,
            routes: &route_list,
            shells: &shells,
            snapshot: snapshot.as_ref(),
            snapshot_data,
            development_view,
            without_drawing: without_drawing.as_ref(),
            routed,
            base_live,
            drag,
            literal_mode,
            style_candidate,
            all_tabs: &all_tabs,
            request_regions,
            literal_regions,
            baked_stack,
            pointer_local_insets,
            viewport_meta: &viewport_meta,
            title,
            lang,
        },
        &mut files,
        &mut readers,
        census,
    )?;
    if !files.contains_key("routes.json") {
        document_statuses = std::mem::take(&mut projected.statuses);
    }
    if !projected.statuses.is_empty() {
        if let Some(bytes) = files.get_mut("routes.json") {
            let mut rows: serde_json::Value = serde_json::from_slice(bytes)
                .map_err(|e| refusal(INPUT, e.to_string(), "Restore the route table"))?;
            if let Some(rows) = rows.as_array_mut() {
                if let Some(status) = projected.statuses.get("404.html") {
                    rows.push(json!({"notfound":true,"document":"404.html","status":status}));
                }
                for row in rows {
                    if row.get("redirect").is_none() {
                        if let Some(status) = row["document"]
                            .as_str()
                            .and_then(|f| projected.statuses.get(f))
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
    let mut import_map = chunk_api::ImportMap::default();
    if census.split_regions {
        split = regions::split(
            &plan,
            literal_regions,
            &route_list,
            &projected.region_links,
            &projected.region_scripts,
            &mut files,
            census,
            &mut import_map,
        )
        .map_err(|why| {
            refusal(
                diagnostic::STATIC,
                why,
                "Restore the region emission boundary",
            )
        })?;
        if all_tabs.enabled {
            projected.tabs_by_document.extend(
                split
                    .shells
                    .iter()
                    .map(|(_, file)| (file.clone(), !all_tabs.authored.is_empty())),
            );
        }
        projected
            .document_files
            .extend(split.shells.iter().map(|(_, file)| file.clone()));
    }
    if census.data_regions {
        split = regions::data_split::split(
            &plan,
            &route_list,
            &projected.data_activations,
            &mut files,
            census,
            &mut import_map,
        )
        .map_err(|why| refusal(diagnostic::STATIC, why, "Restore the data split boundary"))?;
    }
    let mut tab_scripted = std::collections::BTreeSet::new();
    for file in &projected.document_files {
        let bytes = files.get_mut(file).expect("a published document exists");
        if let Some(authored) = projected.tabs_by_document.remove(file) {
            tab_scripted.insert(file.clone());
            tab_keys::emit(bytes, options.fragment.as_deref(), authored);
        }
        if options.fragment.is_none() {
            bytes.extend_from_slice(output::DOCUMENT_END.as_bytes());
        }
    }
    let static_route_reasons = native_route::settle_reasons(
        &plan,
        map,
        &app,
        projected.route_records,
        &split,
        &tab_scripted,
        literal_regions,
    );
    regions::record_policies(&plan, census, &split, &files, &import_map)
        .map_err(|why| refusal(diagnostic::STATIC, why, "Restore the region boot"))?;
    if options.fragment.is_none() {
        sdui::publish::attach_if_used(&plan, &projected.document_files, &mut files)
            .map_err(|why| refusal(diagnostic::STATIC, why, "Restore SDUI publication"))?;
    }
    if !census.edit_only && census.embed.is_none() {
        files.entry("404.html".into()).or_insert_with(|| {
            let mut page = projection::Page::default();
            page.html.push_str("<h1>Not found</h1>");
            (output::open_document("Not found", lang, &page, ("", ""), "", false)
                + output::DOCUMENT_END)
                .into_bytes()
        });
    }
    if census.agent_manifest && options.fragment.is_none() && !census.edit_only {
        agent_manifest::attach(compiled, &mut files, &collected.fingerprints)?;
    }
    if options.development && !census.edit_only {
        let table = provenance::Provenance {
            version: 1,
            inputs_sha256: hash.clone(),
            elements: projected.elements,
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
    let mut warnings: Vec<_> = projected
        .readonly_sites
        .into_iter()
        .map(|site| control::readonly_diagnostic(site, map, &app))
        .collect();
    if census.emitted_live && (options.development || web_routes::enabled(&plan)) {
        warnings.extend(web_routes::kept_values_note(&plan, map, &app));
    }
    if let Some(canonical) = delivery_canonical {
        delivery::attach_prepared(canonical, &mut files);
    }
    let lowering_witness = Some(witness::build_witness(
        compiled,
        &witness::canonical_artifact_bytes(&files),
        &hash,
    ));
    Ok(Prepared {
        regions: census.regions.clone(),
        statuses: document_statuses,
        closure: json!(census.emitted),
        control_needs: projected.control_needs,
        static_route_reasons,
        long_list_hints: projected.long_list_hints,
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
