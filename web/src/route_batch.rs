//! Parallel static-route boot and projection for large multi-route builds
//! (LLP 1177.022 §4.3, LLP 1210.004 D3). Each worker thread owns its own
//! `Plan` and `Census` so zero `!Send` `Runner` state crosses threads, and
//! results are merged in deterministic route order.

use crate::{
    census::Census, chunk_api::ChunkCapabilities, list_hint, native_route, output, plan::Plan,
    projection, regions, routes,
};
use exact_diag::{Diagnostic, Range};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

pub(crate) struct BatchConfig<'a> {
    pub compiled: &'a exact_plan::Plan,
    pub map: &'a contract::SourceMap,
    pub app: &'a Path,
    pub entry: &'a Path,
    pub routes: &'a [(String, String)],
    pub shells: &'a BTreeSet<String>,
    pub routed: bool,
    pub request_regions: bool,
    pub literal_regions: bool,
    pub split_regions: bool,
    pub route_launch: bool,
    pub baked_stack: bool,
    pub base_live: bool,
    pub style_candidate: bool,
    pub title: &'a str,
    pub lang: &'a str,
    pub viewport_meta: &'a str,
    pub pointer_css: String,
    pub pointer_local_insets: bool,
    pub edit_scheme: &'static str,
    pub scheme_cookie: Option<crate::commands::SchemeCookie>,
    pub census_title: String,
    pub keep_omitted_style_reader: bool,
}

impl<'a> BatchConfig<'a> {
    #[allow(clippy::type_complexity)]
    pub(crate) fn new(
        inputs: (
            &'a exact_plan::Plan,
            &'a contract::SourceMap,
            &'a Path,
            &'a Path,
            &'a [(String, String)],
            &'a BTreeSet<String>,
        ),
        flags: (bool, bool, bool, bool, bool, bool, bool),
        head: (&'a str, &'a str, &'a str),
        census: &Census,
    ) -> Self {
        let (compiled, map, app, entry, routes, shells) = inputs;
        let (
            routed,
            request_regions,
            literal_regions,
            baked_stack,
            base_live,
            style_candidate,
            pointer_local_insets,
        ) = flags;
        let (title, lang, viewport_meta) = head;
        Self {
            compiled,
            map,
            app,
            entry,
            routes,
            shells,
            routed,
            request_regions,
            literal_regions,
            split_regions: census.split_regions,
            route_launch: census.route_launch,
            baked_stack,
            base_live,
            style_candidate,
            title,
            lang,
            viewport_meta,
            pointer_css: census.pointer.css.clone(),
            pointer_local_insets,
            edit_scheme: census.edit_scheme,
            scheme_cookie: census.scheme_cookie.clone(),
            census_title: census.title.clone(),
            keep_omitted_style_reader: census.keep_omitted_style_reader,
        }
    }
}

pub(crate) struct RouteOutput {
    pub index: usize,
    pub file: String,
    pub html: Vec<u8>,
    pub status: Option<u16>,
    pub route_record: native_route::RouteRecord,
    pub region_links: Vec<String>,
    pub region_document: Option<regions::Document>,
    pub control_needs: Option<crate::control::Needs>,
    pub readonly_sites: Vec<usize>,
    pub elements: Vec<(String, Range)>,
    pub long_list_hints: BTreeMap<String, list_hint::Hint>,
    pub refusals: BTreeMap<(String, String), Diagnostic>,
    pub native: bool,
    pub live_style: bool,
    pub local_insets: bool,
    pub emitted_handlers: usize,
    pub emitted: BTreeMap<String, BTreeSet<&'static str>>,
}

pub(crate) struct BatchTarget<'a> {
    pub files: &'a mut BTreeMap<String, Vec<u8>>,
    pub document_files: &'a mut BTreeSet<String>,
    pub document_caps: &'a mut BTreeMap<String, ChunkCapabilities>,
    pub statuses: &'a mut BTreeMap<String, u16>,
    pub route_records: &'a mut Vec<native_route::RouteRecord>,
    pub region_links: &'a mut BTreeMap<String, Vec<String>>,
    pub region_scripts: &'a mut BTreeMap<String, regions::Document>,
    pub control_needs: &'a mut BTreeMap<String, crate::control::Needs>,
    pub readonly_sites: &'a mut BTreeSet<usize>,
    pub elements: &'a mut BTreeMap<String, Range>,
    pub long_list_hints: &'a mut BTreeMap<String, list_hint::Hint>,
    pub census: &'a mut Census,
}

fn process_route(
    index: usize,
    url: &str,
    file: &str,
    cfg: &BatchConfig<'_>,
    local_plan: &Plan<'_>,
    local_census: &mut Census,
) -> Result<RouteOutput, Box<Diagnostic>> {
    local_census.mode_css.clear();
    let pattern_shell = cfg.shells.contains(file) || file == "404.html";
    local_census.pattern_cover =
        pattern_shell || !local_plan.query_params.is_empty() && !url.contains('?');
    local_census.defer_cover =
        !cfg.routed || cfg.request_regions && (!cfg.baked_stack || local_census.pattern_cover);
    local_census.ink_order = "";
    local_census.refusals.clear();
    local_census.emitted.clear();
    local_census.emitted_handlers = 0;

    let runner = projection::boot(cfg.compiled.clone(), url);
    let (mut page, route_proof, visible_sites, long_list_hints) = runner
        .and_then(|runner| {
            let proof = cfg.routed.then(|| {
                native_route::prove_with_runner(local_plan, Some(&runner), cfg.map, cfg.app, url)
            });
            let native = proof.as_ref().is_some_and(native_route::Proof::is_static);
            local_census.native = native;
            local_census.mixed |= native;
            let publishes_runtime = !cfg.routed || routes::varies(local_plan, url);
            let activates = !native && publishes_runtime;
            let page = projection::project_with_plan(
                local_plan,
                &runner,
                cfg.map,
                cfg.app,
                cfg.routes,
                local_census,
                activates && cfg.base_live,
                cfg.style_candidate && activates,
            )?;
            let mut hints = BTreeMap::new();
            list_hint::collect(local_plan, &runner, cfg.map, cfg.app, file, &mut hints);
            let visible_sites = if local_census.split_regions {
                regions::visible_sites(&runner).map_err(projection::unsupported)?
            } else {
                Vec::new()
            };
            Ok((page, proof, visible_sites, hints))
        })
        .map_err(|mut d| {
            if file == "404.html" {
                d.message = format!("Authored notfound route: {}", d.message);
            }
            d
        })?;

    let mut refusals = std::mem::take(&mut local_census.refusals);
    if file == "404.html" {
        for d in refusals.values_mut() {
            d.message = format!("Authored notfound route: {}", d.message);
        }
    }
    let root_css = if page.root_height {
        projection::styles::ROOT_CHAIN
    } else if routes::joined(local_plan) {
        "html,body{height:100%}"
    } else {
        ""
    };
    let scheme =
        (page.paired_paint || !page.grouped_style.is_empty()).then_some(local_census.edit_scheme);
    let mode_css = local_census.mode_css.values().cloned().collect::<String>();
    use projection::styles::{html_css, local_insets, HtmlCss};
    let mut layout_css = local_census.layout_defaults.css()
        + html_css(&mode_css, HtmlCss::StyleElement).as_ref()
        + html_css(&cfg.pointer_css, HtmlCss::StyleElement).as_ref()
        + html_css(&page.grouped_style, HtmlCss::StyleElement).as_ref();
    layout_css.push_str(html_css(&page.drag_style, HtmlCss::StyleElement).as_ref());
    if page.destructive_ink {
        let button_scheme = (scheme.is_none() && local_census.scheme_cookie.is_none())
            .then_some(local_census.edit_scheme);
        layout_css.push_str(&projection::props::destructive::stylesheet(button_scheme));
    }
    if local_census.local_insets
        || cfg.pointer_local_insets
        || projection::styles::reads_local_inset(&page.grouped_style)
    {
        local_insets(&mut layout_css, ":root");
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
    let html = output::open_document(
        cfg.title,
        cfg.lang,
        &page,
        (local_census.ink_order, &root_css),
        cfg.viewport_meta,
        false,
    );
    let route_record = native_route::RouteRecord::new(
        url.to_owned(),
        file.to_owned(),
        route_proof,
        false,
        false,
        &page,
        false,
    );
    let readonly_sites = if page
        .control_hooks
        .as_ref()
        .is_some_and(|h| h.event_dispatch().is_some())
    {
        page.control_needs.readonly_sites().collect()
    } else {
        Vec::new()
    };
    let control_needs = (page.control_needs.early_input.is_some()
        || !page.control_needs.union.is_empty())
    .then_some(page.control_needs);
    let elements = page
        .elements
        .into_iter()
        .map(|(path, range)| (format!("{url}#{path}"), range))
        .collect();
    let region_document = if local_census.split_regions {
        page.activation_view.map(|view| regions::Document {
            cold: page.cold,
            rebind_controls: page.rebind_controls,
            activation: html.len() - page.activation.len()..html.len(),
            shape_bytes: if cfg.literal_regions {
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
        })
    } else {
        None
    };
    let status = page.head.status;
    let region_links = std::mem::take(&mut page.region_links);
    Ok(RouteOutput {
        index,
        file: file.to_owned(),
        html: html.into_bytes(),
        status,
        route_record,
        region_links,
        region_document,
        control_needs,
        readonly_sites,
        elements,
        long_list_hints,
        refusals,
        native: local_census.native,
        live_style: local_census.live_style,
        local_insets: local_census.local_insets,
        emitted_handlers: local_census.emitted_handlers,
        emitted: std::mem::take(&mut local_census.emitted),
    })
}

pub(crate) fn eligible(
    plan: &Plan<'_>,
    options: &crate::Build,
    census: &Census,
    routes_len: usize,
    no_extras: bool,
) -> bool {
    routes_len >= 16
        && no_extras
        && !options.development
        && options.fragment.is_none()
        && !crate::window_mode::enabled(plan)
        && !plan.facts.drawings.enabled()
        && !crate::grouped::selected(plan)
        && census.edit_scripts.is_none()
        && !census.edit_only
        && census.paint.is_none()
        && census.refusals.is_empty()
        && !crate::resource::sources::platforms(plan)
}

pub(crate) fn run(cfg: &BatchConfig<'_>, out: BatchTarget<'_>) -> Result<(), Box<Diagnostic>> {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(cfg.routes.len());
    let next = AtomicUsize::new(0);
    let mut batches: Vec<Result<Vec<RouteOutput>, Box<Diagnostic>>> = Vec::with_capacity(workers);
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            handles.push(scope.spawn(|| {
                let mut local_plan = Plan::new(cfg.compiled);
                local_plan.idref_sources = Some(cfg.map);
                let mut local_census = Census::default();
                local_census.length_stops =
                    crate::bindings::stops::Stops::collect(&local_plan, cfg.map, cfg.entry);
                local_census.split_regions = cfg.split_regions;
                local_census.literal_regions = cfg.literal_regions;
                local_census.route_launch = cfg.route_launch;
                local_census.edit_scheme = cfg.edit_scheme;
                local_census.scheme_cookie = cfg.scheme_cookie.clone();
                local_census.title = cfg.census_title.clone();
                local_census.keep_omitted_style_reader = cfg.keep_omitted_style_reader;
                let mut local = Vec::new();
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((url, file)) = cfg.routes.get(i) else {
                        break;
                    };
                    local.push(process_route(
                        i,
                        url,
                        file,
                        cfg,
                        &local_plan,
                        &mut local_census,
                    )?);
                }
                Ok::<_, Box<Diagnostic>>(local)
            }));
        }
        for handle in handles {
            batches.push(handle.join().expect("route batch worker panicked"));
        }
    });
    let mut all = Vec::with_capacity(cfg.routes.len());
    for batch in batches {
        all.extend(batch?);
    }
    all.sort_unstable_by_key(|item| item.index);
    for item in all {
        out.census.native = item.native;
        out.census.mixed |= item.native;
        out.census.live_style |= item.live_style;
        out.census.local_insets |= item.local_insets;
        out.census.emitted_handlers += item.emitted_handlers;
        for (k, v) in item.refusals {
            out.census.refusals.insert(k, v);
        }
        for (k, classes) in item.emitted {
            out.census.emitted.entry(k).or_default().extend(classes);
        }
        if let Some(status) = item.status {
            out.statuses.insert(item.file.clone(), status);
        }
        out.document_caps
            .insert(item.file.clone(), ChunkCapabilities::default());
        out.route_records.push(item.route_record);
        out.readonly_sites.extend(item.readonly_sites);
        if let Some(needs) = item.control_needs {
            out.control_needs.insert(item.file.clone(), needs);
        }
        for (k, range) in item.elements {
            out.elements.insert(k, range);
        }
        if !item.region_links.is_empty() {
            out.region_links
                .insert(item.file.clone(), item.region_links);
        }
        if let Some(doc) = item.region_document {
            out.region_scripts.insert(item.file.clone(), doc);
        }
        for (k, hint) in item.long_list_hints {
            out.long_list_hints.insert(k, hint);
        }
        out.document_files.insert(item.file.clone());
        out.files.insert(item.file, item.html);
    }
    Ok(())
}
