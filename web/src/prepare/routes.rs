use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::Path,
};

use exact_diag::Diagnostic;
use serde_json::json;

use crate::{
    active, admission, census, control, diagnostic, edit_timing, embed_build, grouped, list_hint,
    markup, native_route, output, plan, projection, regions, resource, route_embed, routes,
    snapshot, tab_keys, window_mode, Build,
};

#[derive(Clone, Copy)]
pub(super) struct RouteContext<'a> {
    pub(super) options: &'a Build,
    pub(super) plan: &'a plan::Plan<'a>,
    pub(super) map: &'a contract::SourceMap,
    pub(super) app: &'a Path,
    pub(super) routes: &'a [(String, String)],
    pub(super) shells: &'a BTreeSet<String>,
    pub(super) snapshot: Option<&'a snapshot::Snapshot>,
    pub(super) snapshot_data: bool,
    pub(super) development_view: bool,
    pub(super) without_drawing: Option<&'a plan::Plan<'a>>,
    pub(super) routed: bool,
    pub(super) base_live: bool,
    pub(super) drag: bool,
    pub(super) literal_mode: bool,
    pub(super) style_candidate: bool,
    pub(super) all_tabs: &'a tab_keys::Selection,
    pub(super) request_regions: bool,
    pub(super) literal_regions: bool,
    pub(super) baked_stack: bool,
    pub(super) pointer_local_insets: bool,
    pub(super) viewport_meta: &'a Result<String, Diagnostic>,
    pub(super) title: &'a str,
    pub(super) lang: &'a str,
}

#[derive(Default)]
pub(super) struct RouteOutputs {
    pub(super) elements: BTreeMap<String, exact_diag::Range>,
    pub(super) statuses: BTreeMap<String, u16>,
    pub(super) tabs_by_document: BTreeMap<String, bool>,
    pub(super) document_files: BTreeSet<String>,
    pub(super) control_needs: BTreeMap<String, control::Needs>,
    pub(super) route_records: Vec<native_route::RouteRecord>,
    pub(super) long_list_hints: BTreeMap<String, list_hint::Hint>,
    pub(super) readonly_sites: BTreeSet<usize>,
    pub(super) region_links: BTreeMap<String, Vec<String>>,
    pub(super) region_scripts: BTreeMap<String, regions::Document>,
    pub(super) data_activations: BTreeMap<String, Range<usize>>,
}

pub(super) fn project(
    ctx: &RouteContext<'_>,
    files: &mut BTreeMap<String, Vec<u8>>,
    readers: &mut markup::row::Readers,
    census: &mut census::Census,
) -> Result<RouteOutputs, Box<Diagnostic>> {
    use diagnostic::refusal;
    let edit_measure = census.edit_only;
    let timed = || edit_measure.then(edit_timing::start).flatten();
    let mut out = RouteOutputs::default();
    let RouteContext {
        options,
        plan,
        map,
        app,
        routes,
        shells,
        snapshot,
        snapshot_data,
        development_view,
        without_drawing,
        routed,
        base_live,
        drag,
        literal_mode,
        style_candidate,
        all_tabs,
        request_regions,
        literal_regions,
        baked_stack,
        pointer_local_insets,
        viewport_meta,
        title,
        lang,
    } = *ctx;

    for (url, file) in routes {
        census.mode_css.clear();
        let pattern_shell = shells.contains(file) || file == "404.html";
        census.defer_route_links = pattern_shell && census.shared_region_url;
        census.pattern_cover = pattern_shell || !plan.query_params.is_empty() && !url.contains('?');
        census.defer_cover = !routed || request_regions && (!baked_stack || census.pattern_cover);
        census.ink_order = "";
        let previous = census.refusals.keys().cloned().collect::<BTreeSet<_>>();
        let starting = timed();
        let runner = plan.boot(url);
        if starting.is_some() {
            edit_timing::finish(
                starting,
                "boot route",
                json!({"route":url,"nodes":plan.nodes.len()}),
            );
        }
        let projecting = timed();
        let mut own_selection = false;
        let (mut page, route_proof, route_draws) = runner
            .and_then(|mut runner| {
                if !readers.is_empty() {
                    let bake = markup::row::Bake::prepare(plan, &runner, std::mem::take(readers))
                        .map_err(projection::unsupported)?;
                    census.row_markup = Some(std::rc::Rc::new(bake));
                }
                if let Some(snapshot) = snapshot {
                    if snapshot_data {
                        admission::snapshot_data(plan, &runner, url, map, app)?;
                    }
                    snapshot.settle(&mut runner, census)?;
                    if snapshot_data && options.development {
                        for id in 0..plan.resources.len() {
                            census.record(format!("resource {id}"), "build");
                        }
                    }
                }
                let route_draws = plan.facts.drawings.on_route(plan, &runner);
                let proof = (routed
                    && options.fragment.is_none()
                    && census.embed.is_none()
                    && (!options.development || all_tabs.enabled)
                    && snapshot.is_none()
                    && !window_mode::enabled(plan)
                    && !route_draws)
                    .then(|| native_route::prove(plan, map, app, url));
                let native = proof.as_ref().is_some_and(native_route::Proof::is_static);
                census.native = native && !options.development;
                census.mixed |= census.native;
                let independent = census.native || !routed && !options.development;
                let drawless_plan = without_drawing.filter(|_| independent && !route_draws);
                let document_plan = drawless_plan.unwrap_or(plan);
                census.drawings.clone_from(&document_plan.facts.drawings);
                let base_live = drawless_plan.map_or(base_live, |plan| {
                    (drag || resource::live(plan, snapshot.is_some())) && !literal_mode
                });
                let publishes_runtime = !routed
                    || routes::varies(document_plan, url)
                    || resource::sources::platforms(plan)
                    || window_mode::enabled(plan);
                let activates = !census.native && publishes_runtime;
                let grouped = grouped::selected(document_plan);
                let can_change_route = (all_tabs.enabled || grouped)
                    && plan.router.is_some()
                    && !native
                    && publishes_runtime
                    && base_live
                    && (routes::input(plan) || request_regions)
                    && (!request_regions
                        || pattern_shell
                        || regions::continues(plan, &runner).map_err(projection::unsupported)?);
                let current;
                let tabs = if all_tabs.enabled && plan.router.is_some() {
                    if can_change_route {
                        all_tabs
                    } else {
                        current =
                            tab_keys::applies(plan, &runner).map_err(projection::unsupported)?;
                        &current
                    }
                } else {
                    all_tabs
                };
                census.authored_tab_keys.clone_from(&tabs.authored);
                if tabs.enabled {
                    out.tabs_by_document
                        .insert(file.clone(), !tabs.authored.is_empty());
                }
                let mut projection_plan = plan::Plan::new(runner.plan());
                projection_plan.locations = plan.locations;
                projection_plan.facts.embed_non_doc.set(
                    census
                        .embed
                        .as_ref()
                        .is_some_and(|e| e.history != route_embed::HistoryMode::Document),
                );
                // A later document of a shared publication that the split replaces needs
                // only its own route's guards; the first, which the continuation is built
                // from, and each document the split keeps whole need every route's.
                let arms = (census.shared_region_url && !out.region_scripts.is_empty())
                    .then(|| regions::own_selection(plan, &runner))
                    .flatten();
                own_selection = arms.is_some();
                if let Some(arms) = arms {
                    projection_plan.facts.route_arms = Some(arms);
                    projection_plan
                        .facts
                        .name_guards
                        .clone_from(&plan.facts.name_guards);
                }
                let mut page = projection::project_plan(
                    projection_plan,
                    &runner,
                    map,
                    app,
                    routes,
                    census,
                    (
                        development_view || activates && base_live,
                        style_candidate && (development_view || activates && snapshot.is_none()),
                    ),
                )?;
                if census.shared_region_url && pattern_shell && page.activation_view.is_some() {
                    page.region_draft = Some(
                        regions::Draft::settled(plan, &runner).map_err(projection::unsupported)?,
                    );
                }
                if grouped {
                    let writes_router = (options.development || activates && base_live)
                        && document_plan
                            .router
                            .is_some_and(|id| active::writable(document_plan).contains(&id.0));
                    // The development surface can open any declared route in place.
                    let development_open = options.development && document_plan.router.is_some();
                    page.grouped_style = grouped::document_sheet(
                        document_plan,
                        &runner,
                        can_change_route || writes_router || development_open,
                    );
                }
                if !options.development && options.fragment.is_none() {
                    list_hint::collect(plan, &runner, map, app, file, &mut out.long_list_hints);
                }
                Ok((page, proof, route_draws))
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
            out.statuses.insert(file.clone(), status);
        }
        let root_css = if page.root_height {
            projection::styles::ROOT_CHAIN
        } else if routes::joined(plan) {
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
                plan,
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
                out.tabs_by_document.get(file).copied(),
            );
        }
        use projection::styles::{html_css, local_insets, HtmlCss};
        let mut layout_css = census.layout_defaults.css()
            + html_css(&mode_css, HtmlCss::StyleElement).as_ref()
            + html_css(&census.pointer.css, HtmlCss::StyleElement).as_ref()
            + html_css(&page.grouped_style, HtmlCss::StyleElement).as_ref();
        layout_css.push_str(html_css(&page.drag_style, HtmlCss::StyleElement).as_ref());
        if page.destructive_ink {
            let button_scheme =
                (scheme.is_none() && census.scheme_cookie.is_none()).then_some(census.edit_scheme);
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
        let html = if let Some(embed) = &census.embed {
            embed_build::bundle_module(plan, &page, &root_css, embed, census.app_id.as_deref())
        } else if let Some(root) = &options.fragment {
            embed_build::fragment_document(root, scheme, &mode_css, &layout_css, &page.html)
        } else {
            output::open_document(
                title,
                lang,
                &page,
                (census.ink_order, &root_css),
                viewport_meta,
                editable_sheet,
            )
        };

        if !options.development && options.fragment.is_none() && snapshot.is_none() {
            out.route_records.push(native_route::RouteRecord::new(
                url.clone(),
                file.clone(),
                route_proof,
                route_draws,
                window_mode::enabled(plan),
                &page,
                !viewport.is_empty(),
            ));
        }
        if page
            .control_hooks
            .as_ref()
            .is_some_and(|h| h.event_dispatch().is_some())
        {
            out.readonly_sites
                .extend(page.control_needs.readonly_sites());
        }
        if page.control_needs.early_input.is_some() || !page.control_needs.union.is_empty() {
            out.control_needs.insert(file.clone(), page.control_needs);
        }
        for (path, range) in page.elements {
            out.elements.insert(format!("{url}#{path}"), range);
        }
        if !page.region_links.is_empty() {
            out.region_links.insert(file.clone(), page.region_links);
        }
        if page.activation_module {
            out.data_activations
                .insert(file.clone(), html.len() - page.activation.len()..html.len());
        }
        if census.split_regions {
            if let Some(view) = page.activation_view {
                out.region_scripts.insert(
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
                        covered: page.covered,
                        pattern_shell,
                        deferred_href: page.deferred_href,
                        draft: page.region_draft,
                        own_selection,
                        early_controls: page
                            .control_hooks
                            .as_ref()
                            .is_some_and(|hooks| hooks.activates_early()),
                    },
                );
            }
        }
        out.document_files.insert(file.clone());
        files.insert(file.clone(), html.into_bytes());
    }
    Ok(out)
}
