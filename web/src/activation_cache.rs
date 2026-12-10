//! Pure-input memoization of `resource::script` across concrete documents of a publication
//! (`LLP 1243.001` D4).
//!
//! Large multi-document publications (`apps/shop`, Curve B1, Curve E2 with 256+ interactive
//! `pages="@static"` documents) project many concrete documents that share identical
//! `resource::script` inputs. This module captures the complete set of inputs that
//! `resource::script` reads from `Plan`, `Page`, and `Census` into an explicit hashable key
//! `ActivationInput`, stores the emitted `ActivationOutput`, and replays it identically on
//! cache hits.

use crate::census::Census;
use crate::plan::Plan;
use crate::projection::Page;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

/// Complete key of every input `resource::script` reads across documents of one publication.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ActivationInput {
    route_arms: Option<BTreeMap<u32, usize>>,
    pattern_cover: bool,
    defer_cover: bool,
    defer_route_links: bool,
    development: bool,
    split_regions: bool,
    data_regions: bool,
    literal_regions: bool,
    shared_region_url: bool,
    region_template: bool,
    route_launch: bool,
    cold_key: String,
    request_head_html: String,
    request_head_count: usize,
    initial_read: bool,
    window_baked: bool,
    live_shadow: bool,
    live_length: bool,
    authored_tab_keys: BTreeSet<u32>,
    fragment_mode: Option<String>,
    unreachable_destructive: BTreeSet<u32>,
    row_markup_present: bool,
    viewport_bake_keys: Vec<(u32, bool)>,
    tx_split: bool,
    release_single_session: bool,
    css_sheet_enabled: bool,
    #[cfg(test)]
    url_leak_seed: Option<String>,
}

/// Complete output written by `resource::script` onto `Page` and `Census`.
#[derive(Clone)]
pub(crate) struct ActivationOutput {
    activation: String,
    activation_view: Option<Range<usize>>,
    activation_module: bool,
    region_edits: Vec<crate::regions::Edit>,
    control_hooks: Option<crate::control::Hooks>,
    shape_data: String,
    view_helpers: crate::expr::Helpers,
    viewport_activation: bool,
    has_inline_script: bool,
    route_href: bool,
    deferred_href: bool,
    rebind_controls: bool,
    cold_control: Option<bool>,
    startup_boundary: bool,
    // Census deltas
    route_selectors: BTreeMap<(String, String), String>,
    mode_css: BTreeMap<(String, usize), String>,
    emitted: BTreeMap<String, BTreeSet<&'static str>>,
    document_handlers: BTreeMap<String, BTreeSet<&'static str>>,
    emitted_handlers: usize,
    root_height: bool,
    local_insets: bool,
    paired_paint: bool,
    input: bool,
    events_multiple: bool,
    mode_children: bool,
    editable_button_layout: bool,
    row_tables: BTreeSet<u32>,
    list_windows: crate::list_window::Selection,
    // Plan fact flags toggled during script generation
    expr_helpers: crate::expr::Helpers,
    expr_finite: bool,
    list_maximum: bool,
    flat_view: bool,
    view_each: bool,
    covered_regions: bool,
    member_collection: bool,
    member_version: bool,
    visit_resource_inputs: bool,
    binding_graph: bool,
    derive_cache: bool,
    route_href_fact: bool,
    fragment_href_fact: bool,
    route_encode_fact: bool,
    embed_non_doc_fact: bool,
    dynamic_setter_fact: bool,
    transition_css_fact: bool,
    local_insets_fact: bool,
    scoped_dialog_fact: bool,
    unscoped_dialog_fact: bool,
}

#[derive(Default)]
pub(crate) struct ActivationCache {
    entries: HashMap<ActivationInput, ActivationOutput>,
    #[cfg(test)]
    pub(crate) hits: usize,
    #[cfg(test)]
    pub(crate) misses: usize,
}

impl ActivationCache {
    /// Whether `resource::script` can be safely memoized for this build mode.
    /// Development / paint-edit / provenance / fragment-embed builds record per-document
    /// mutable site maps (`census.sites`, `census.paint`, `census.styles`), so stay uncached.
    pub(crate) fn eligible(plan: &Plan, census: &Census) -> bool {
        !census.development
            && census.paint.is_none()
            && census.edit_scripts.is_none()
            && census.sites.is_empty()
            && census.embed.is_none()
            && census.fragment.is_none()
            && plan.facts.cold_region.is_none()
            && plan.facts.tx_constant_derives.is_empty()
    }

    pub(crate) fn key(plan: &Plan, page: &Page, census: &Census) -> ActivationInput {
        ActivationInput {
            route_arms: plan.facts.route_arms.clone(),
            pattern_cover: census.pattern_cover,
            defer_cover: census.defer_cover,
            defer_route_links: census.defer_route_links,
            development: census.development,
            split_regions: census.split_regions,
            data_regions: census.data_regions,
            literal_regions: census.literal_regions,
            shared_region_url: census.shared_region_url,
            region_template: census.region_template,
            route_launch: census.route_launch,
            cold_key: format!(
                "{:?}|{:?}|{}",
                page.cold.activation(),
                page.cold.actions(),
                page.cold_control.map_or(2u8, u8::from)
            ),
            request_head_html: page.request_head.html.clone(),
            request_head_count: page.request_head.html.len(),
            initial_read: page.initial_read,
            window_baked: page.window_baked,
            live_shadow: plan.facts.live_shadow,
            live_length: plan.facts.live_length,
            authored_tab_keys: plan.facts.authored_tab_keys.clone(),
            fragment_mode: census.fragment_mode.clone(),
            unreachable_destructive: census.unreachable_destructive.iter().map(|n| n.0).collect(),
            row_markup_present: census.row_markup.is_some(),
            viewport_bake_keys: plan
                .facts
                .viewport_bake
                .iter()
                .map(|(&k, (_, b))| (k, *b))
                .collect(),
            tx_split: plan.facts.tx_split,
            release_single_session: plan.facts.release_single_session,
            css_sheet_enabled: census.css_sheet.enabled,
            #[cfg(test)]
            url_leak_seed: None,
        }
    }

    pub(crate) fn run(plan: &Plan, page: &mut Page, census: &mut Census) -> Result<(), String> {
        if !Self::eligible(plan, census) {
            return crate::resource::script(plan, page, census);
        }
        let key = Self::key(plan, page, census);
        let cached = census
            .activation_cache
            .as_ref()
            .and_then(|c| c.borrow().entries.get(&key).cloned());
        if let Some(output) = cached {
            #[cfg(test)]
            if let Some(c) = &census.activation_cache {
                c.borrow_mut().hits += 1;
            }
            apply_output(plan, page, census, &output);
            return Ok(());
        }
        let prev_mode_css = census.mode_css.clone();
        let prev_emitted_handlers = census.emitted_handlers;
        crate::resource::script(plan, page, census)?;
        if census.refusals.is_empty() {
            let output = capture_output(plan, page, census, &prev_mode_css, prev_emitted_handlers);
            if let Some(c) = &census.activation_cache {
                let mut cache = c.borrow_mut();
                #[cfg(test)]
                {
                    cache.misses += 1;
                }
                cache.entries.insert(key, output);
            }
        }
        Ok(())
    }
}

fn capture_output(
    plan: &Plan,
    page: &Page,
    census: &Census,
    prev_mode_css: &BTreeMap<(String, usize), String>,
    prev_emitted_handlers: usize,
) -> ActivationOutput {
    let mut mode_css = BTreeMap::new();
    for (k, v) in &census.mode_css {
        if prev_mode_css.get(k) != Some(v) {
            mode_css.insert(k.clone(), v.clone());
        }
    }
    ActivationOutput {
        activation: page.activation.clone(),
        activation_view: page.activation_view.clone(),
        activation_module: page.activation_module,
        region_edits: page.region_edits.clone(),
        control_hooks: page.control_hooks.clone(),
        shape_data: page.shape_data.clone(),
        view_helpers: page.view_helpers,
        viewport_activation: page.viewport_activation,
        has_inline_script: page.has_inline_script,
        route_href: page.route_href,
        deferred_href: page.deferred_href,
        rebind_controls: page.rebind_controls,
        cold_control: page.cold_control,
        startup_boundary: page.startup_boundary,
        route_selectors: census.route_selectors.clone(),
        mode_css,
        emitted: census.emitted.clone(),
        document_handlers: census.document_handlers.clone(),
        emitted_handlers: census
            .emitted_handlers
            .saturating_sub(prev_emitted_handlers),
        root_height: census.root_height,
        local_insets: census.local_insets,
        paired_paint: census.paired_paint,
        input: census.input,
        events_multiple: census.events_multiple,
        mode_children: census.mode_children,
        editable_button_layout: census.editable_button_layout,
        row_tables: census.row_tables.clone(),
        list_windows: census.list_windows.clone(),
        expr_helpers: plan.facts.expr_helpers.get(),
        expr_finite: plan.facts.expr_finite.get(),
        list_maximum: plan.facts.list_maximum.get(),
        flat_view: plan.facts.flat_view.get(),
        view_each: plan.facts.view_each.get(),
        covered_regions: plan.facts.covered_regions.get(),
        member_collection: plan.facts.member_collection.get(),
        member_version: plan.facts.member_version.get(),
        visit_resource_inputs: plan.facts.visit_resource_inputs.get(),
        binding_graph: plan.facts.binding_graph.get(),
        derive_cache: plan.facts.derive_cache.get(),
        route_href_fact: plan.facts.route_href.get(),
        fragment_href_fact: plan.facts.fragment_href.get(),
        route_encode_fact: plan.facts.route_encode.get(),
        embed_non_doc_fact: plan.facts.embed_non_doc.get(),
        dynamic_setter_fact: plan.facts.dynamic_setter.get(),
        transition_css_fact: plan.facts.transition_css.get(),
        local_insets_fact: plan.facts.local_insets.get(),
        scoped_dialog_fact: plan.facts.scoped_dialog.get(),
        unscoped_dialog_fact: plan.facts.unscoped_dialog.get(),
    }
}

fn apply_output(plan: &Plan, page: &mut Page, census: &mut Census, out: &ActivationOutput) {
    page.activation.clone_from(&out.activation);
    census.css_sheet.replay_tokens(&out.activation);
    page.activation_view.clone_from(&out.activation_view);
    page.activation_module = out.activation_module;
    page.region_edits.clone_from(&out.region_edits);
    page.control_hooks.clone_from(&out.control_hooks);
    page.shape_data.clone_from(&out.shape_data);
    page.view_helpers = out.view_helpers;
    page.viewport_activation |= out.viewport_activation;
    page.has_inline_script |= out.has_inline_script;
    page.route_href |= out.route_href;
    page.deferred_href |= out.deferred_href;
    page.rebind_controls |= out.rebind_controls;
    page.cold_control = out.cold_control;
    page.startup_boundary |= out.startup_boundary;

    for (k, v) in &out.route_selectors {
        census.route_selectors.insert(k.clone(), v.clone());
    }
    for (k, v) in &out.mode_css {
        census.mode_css.insert(k.clone(), v.clone());
    }
    for (k, set) in &out.emitted {
        census
            .emitted
            .entry(k.clone())
            .or_default()
            .extend(set.iter().copied());
    }
    for (k, set) in &out.document_handlers {
        census
            .document_handlers
            .entry(k.clone())
            .or_default()
            .extend(set.iter().copied());
    }
    census.emitted_handlers += out.emitted_handlers;
    census.root_height |= out.root_height;
    census.local_insets |= out.local_insets;
    census.paired_paint |= out.paired_paint;
    census.input |= out.input;
    census.events_multiple |= out.events_multiple;
    census.mode_children |= out.mode_children;
    census.editable_button_layout |= out.editable_button_layout;
    census.row_tables.extend(out.row_tables.iter().copied());
    census.list_windows.merge_from(&out.list_windows);

    plan.facts.expr_helpers.set(out.expr_helpers);
    plan.facts
        .expr_finite
        .set(plan.facts.expr_finite.get() || out.expr_finite);
    plan.facts
        .list_maximum
        .set(plan.facts.list_maximum.get() || out.list_maximum);
    plan.facts
        .flat_view
        .set(plan.facts.flat_view.get() || out.flat_view);
    plan.facts
        .view_each
        .set(plan.facts.view_each.get() || out.view_each);
    plan.facts
        .covered_regions
        .set(plan.facts.covered_regions.get() || out.covered_regions);
    plan.facts
        .member_collection
        .set(plan.facts.member_collection.get() || out.member_collection);
    plan.facts
        .member_version
        .set(plan.facts.member_version.get() || out.member_version);
    plan.facts
        .visit_resource_inputs
        .set(plan.facts.visit_resource_inputs.get() || out.visit_resource_inputs);
    plan.facts
        .binding_graph
        .set(plan.facts.binding_graph.get() || out.binding_graph);
    plan.facts
        .derive_cache
        .set(plan.facts.derive_cache.get() || out.derive_cache);
    plan.facts
        .route_href
        .set(plan.facts.route_href.get() || out.route_href_fact);
    plan.facts
        .fragment_href
        .set(plan.facts.fragment_href.get() || out.fragment_href_fact);
    plan.facts
        .route_encode
        .set(plan.facts.route_encode.get() || out.route_encode_fact);
    plan.facts
        .embed_non_doc
        .set(plan.facts.embed_non_doc.get() || out.embed_non_doc_fact);
    plan.facts
        .dynamic_setter
        .set(plan.facts.dynamic_setter.get() || out.dynamic_setter_fact);
    plan.facts
        .transition_css
        .set(plan.facts.transition_css.get() || out.transition_css_fact);
    plan.facts
        .local_insets
        .set(plan.facts.local_insets.get() || out.local_insets_fact);
    plan.facts
        .scoped_dialog
        .set(plan.facts.scoped_dialog.get() || out.scoped_dialog_fact);
    plan.facts
        .unscoped_dialog
        .set(plan.facts.unscoped_dialog.get() || out.unscoped_dialog_fact);
}
