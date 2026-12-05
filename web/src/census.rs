use crate::plan::Plan;
use crate::{
    active,
    diagnostic::{refusal, STATIC},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(PartialEq, Eq)]
pub(crate) struct CachedActivationKey {
    pub(crate) plan_ptr: usize,
    pub(crate) style_candidate: bool,
    pub(crate) native: bool,
    pub(crate) pattern_cover: bool,
    pub(crate) defer_cover: bool,
    pub(crate) cold: crate::control::ColdControls,
    pub(crate) cold_control: Option<bool>,
    pub(crate) covered: bool,
    pub(crate) authored_tab_keys: BTreeSet<u32>,
}

pub(crate) struct CachedActivation {
    pub(crate) key: CachedActivationKey,
    pub(crate) activation: String,
    pub(crate) activation_view: Option<std::ops::Range<usize>>,
    pub(crate) region_edits: Vec<crate::regions::Edit>,
    pub(crate) shape_data: String,
    pub(crate) view_helpers: crate::expr::Helpers,
    pub(crate) root_height: bool,
    pub(crate) paired_paint: bool,
    pub(crate) destructive_ink: bool,
    pub(crate) drag_style: String,
    pub(crate) control_needs: crate::control::Needs,
    pub(crate) control_hooks: Option<crate::control::Hooks>,
    pub(crate) local_insets: bool,
}

impl CachedActivation {
    pub(crate) fn apply(
        &self,
        plan: &Plan,
        page: &mut crate::projection::Page,
        local_insets: &mut bool,
    ) {
        page.activation.clone_from(&self.activation);
        page.activation_view = self.activation_view.clone();
        page.region_edits = self.region_edits.clone();
        page.shape_data.clone_from(&self.shape_data);
        page.view_helpers = self.view_helpers;
        page.root_height |= self.root_height;
        page.paired_paint |= self.paired_paint;
        page.destructive_ink |= self.destructive_ink;
        page.drag_style.clone_from(&self.drag_style);
        page.control_hooks = self.control_hooks.clone();
        let before = page.html.len();
        let retain_focus = *plan
            .facts
            .full
            .retain_focus
            .get_or_init(|| crate::control::retain_focus(plan));
        crate::control::cold_doors(
            &mut page.html,
            page.cold,
            &page.cold_unread,
            !page.activation.is_empty() || page.inline_press,
            retain_focus,
        );
        page.has_inline_script |= page.html.len() > before;
        if !page.shape_data.is_empty() {
            page.html.push_str(&page.shape_data);
        }
        page.html.push_str(&page.activation);
        page.control_needs = self.control_needs.clone();
        *local_insets |= self.local_insets;
    }

    pub(crate) fn capture(
        key: CachedActivationKey,
        plan: &Plan,
        page: &crate::projection::Page,
    ) -> Self {
        Self {
            key,
            activation: page.activation.clone(),
            activation_view: page.activation_view.clone(),
            region_edits: page.region_edits.clone(),
            shape_data: page.shape_data.clone(),
            view_helpers: page.view_helpers,
            root_height: page.root_height,
            paired_paint: page.paired_paint,
            destructive_ink: page.destructive_ink,
            drag_style: page.drag_style.clone(),
            control_needs: crate::control::needs(plan),
            control_hooks: page.control_hooks.clone(),
            local_insets: plan.facts.local_insets.get(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Census {
    pub(crate) address_refusals: Vec<exact_diag::Diagnostic>,
    pub(crate) drawings: crate::drawing::Drawings,
    pub(crate) length_stops: crate::bindings::stops::Stops,
    pub(crate) authored_tab_keys: BTreeSet<u32>,
    pub layout_defaults: crate::projection::styles::LayoutDefaults,
    pub editable_button_layout: bool,
    pub input: bool,
    pub(crate) view_functions: crate::shapes::ViewFunctions,
    pub(crate) component_specializations: BTreeMap<String, String>,
    pub(crate) member_tables: Option<String>,
    pub(crate) literal_regions: bool,
    pub(crate) region_view_code: String,
    pub(crate) row_markup: Option<std::rc::Rc<crate::markup::row::Bake>>,
    pub(crate) row_tables: BTreeSet<u32>,
    pub events_multiple: bool,
    pub(crate) list_windows: crate::list_window::Selection,
    pub regions: Option<serde_json::Value>,
    pub split_regions: bool,
    pub route_launch: bool,
    pub defer_cover: bool,
    pub pattern_cover: bool,
    pub development: bool,
    pub(crate) session_selection: bool,
    pub(crate) visit_excluded: crate::visit_writes::Excluded,
    pub emitted_live: bool,
    pub live_style: bool,
    pub refusals: BTreeMap<(String, String), exact_diag::Diagnostic>,
    pub(crate) live_activation_cache: Option<CachedActivation>,
    pub native: bool,
    pub fragment_mode: Option<String>,
    pub title: String,
    pub scheme_cookie: Option<crate::commands::SchemeCookie>,
    pub sites: Vec<serde_json::Value>,
    pub selections: crate::provenance::Selections,
    pub styles: BTreeMap<usize, String>,
    pub root_height: bool,
    pub local_insets: bool,
    pub paired_paint: bool,
    pub(crate) unreachable_destructive: BTreeSet<exact_plan::NodesId>,
    pub mounted_shadows: BTreeSet<usize>,
    pub literal_window: Option<u32>,
    pub(crate) pointer: crate::viewport_pointer::Sheet,
    pub mode_css: BTreeMap<(String, usize), String>,
    pub ink_order: &'static str,
    pub mode_children: bool,
    pub fragment: Option<String>,
    pub edit_mode_css: BTreeMap<String, String>,
    pub edit_sheets: BTreeMap<String, String>,
    pub paired_documents: BTreeSet<String>,
    pub edit_scheme: &'static str,
    pub edit_only: bool,
    pub keep_omitted_style_reader: bool,
    pub edit_environment: String,
    pub shadow_edit: Option<ShadowEdit>,
    pub paint: Option<crate::paint_edit::Preparation>,
    pub edit_scripts: Option<crate::tokens::EditScripts>,
    pub asset_cache: Option<std::sync::Arc<crate::assets::Cache>>,
    #[cfg(test)]
    pub asset_work: (usize, usize),
    /// Some documents of this publication are static and others live, so an item may be markup in one and script in another.
    pub mixed: bool,
    expected: BTreeSet<String>,
    pub emitted_handlers: usize,
    pub emitted: BTreeMap<String, BTreeSet<&'static str>>,
    #[cfg(test)]
    pub omit: Option<String>,
    #[cfg(test)]
    pub first_expression_refusal: bool,
    #[cfg(test)]
    pub omitted_records: usize,
    #[cfg(test)]
    pub seed_release_omissions: bool,
    #[cfg(test)]
    pub route_cases: Vec<(String, String)>,
}
#[derive(Default)]
pub(crate) struct ShadowEdit {
    pub used: bool,
    pub alternatives: BTreeMap<u32, String>,
}

impl Census {
    pub(crate) fn has_omitted_styles(&self) -> bool {
        self.sites
            .iter()
            .any(|site| site["origins"].get("omitted").is_some())
    }

    pub(crate) fn uses_omitted_style_reader(&self) -> bool {
        self.keep_omitted_style_reader || self.has_omitted_styles()
    }

    pub fn design() -> Self {
        Self {
            edit_only: true,
            shadow_edit: Some(ShadowEdit::default()),
            edit_scripts: Some(Default::default()),
            ..Self::default()
        }
    }
    pub fn refuse(&mut self, site: impl Into<String>, message: impl Into<String>) {
        let (site, message) = (site.into(), message.into());
        self.refusals
            .entry((site.clone(), message.clone()))
            .or_insert_with(|| {
                refusal(
                    STATIC,
                    message,
                    "Remove the named requirement or add its web lowering",
                )
                .actual(site)
            });
    }
    pub(crate) fn refuse_unmapped_node(
        &mut self,
        ancestor: Option<exact_plan::NodesId>,
        mut diagnostic: exact_diag::Diagnostic,
    ) {
        let owner = ancestor.map_or_else(
            || "node".into(),
            |site| {
                let owner = format!("node:{}", site.0);
                diagnostic.actual = Some(owner.clone());
                owner
            },
        );
        self.refusals
            .entry((owner, diagnostic.message.clone()))
            .or_insert(diagnostic);
    }
    pub fn take<T>(
        &mut self,
        site: impl Into<String>,
        result: Result<T, String>,
        placeholder: T,
    ) -> T {
        match result {
            Ok(value) => value,
            Err(why) => {
                self.refuse(site, why);
                placeholder
            }
        }
    }
    pub(crate) fn expression(
        &mut self,
        plan: &Plan,
        code: exact_plan::Code,
        scope: &crate::expr::Scope,
        site: &str,
    ) -> String {
        let (value, errors) = crate::expr::collect_with_sites(plan, code, scope);
        #[cfg(test)]
        let errors = if self.first_expression_refusal {
            errors.into_iter().take(1).collect()
        } else {
            errors
        };
        for error in errors {
            if let Some((call, handler)) = error.dialog.zip(site.strip_prefix("handler:")) {
                self.refuse(format!("dialog:{handler}:{call}"), error.message);
            } else {
                self.refuse(site, error.message);
            }
        }
        value
    }

    pub fn diagnostics(
        &self,
        plan: &Plan,
        map: &contract::SourceMap,
        app: &std::path::Path,
    ) -> Vec<exact_diag::Diagnostic> {
        self.refusals
            .iter()
            .map(|((site, _), d)| {
                let mut d = d.clone();
                let (kind, id) = site.split_once(':').unwrap_or((site, ""));
                let (id, call) = id
                    .split_once(':')
                    .map_or((id, None), |(id, call)| (id, call.parse::<usize>().ok()));
                let id = id.parse::<usize>().ok();
                let node = id.and_then(|id| match kind {
                    "node" => Some(id),
                    "binding" => plan
                        .nodes
                        .iter()
                        .position(|n| n.bindings.iter().any(|b| b.0 as usize == id)),
                    "handler" | "dialog" => plan
                        .nodes
                        .iter()
                        .position(|n| n.handlers.iter().any(|h| h.0 as usize == id)),
                    _ => None,
                });
                d.range = d
                    .range
                    .or_else(|| {
                        let call = call?;
                        let handler = plan.handler(exact_plan::HandlersId(id? as u32));
                        crate::provenance::dialog_call(
                            map,
                            plan.str(plan.action(handler.action).name),
                            call,
                            app,
                        )
                    })
                    .or_else(|| node.and_then(|n| crate::provenance::range(map, n, app).ok()))
                    .or_else(|| {
                        id.and_then(|i| match kind {
                            "mutation" => plan.mutations[i].then.and_then(|id| {
                                crate::provenance::declared(
                                    map,
                                    plan.str(plan.action(id).name),
                                    app,
                                )
                                .ok()
                                .flatten()
                            }),
                            "slot" => {
                                crate::provenance::declared(map, plan.str(plan.slots[i].name), app)
                                    .ok()
                                    .flatten()
                            }
                            _ => None,
                        })
                    });
                d
            })
            .collect()
    }
    pub fn one_handler(count: u32) -> Result<(), String> {
        if count > 1 {
            Err("one handler per node is required".into())
        } else {
            Ok(())
        }
    }
    pub fn handler_count(&self, plan: &Plan, count: usize) -> Result<(), String> {
        let recorded = self
            .emitted
            .iter()
            .filter(|(k, classes)| k.starts_with("handler ") && !classes.contains("build"))
            .count();
        let planned = if plan.facts.route_arms.is_some() || !plan.baked_arms().is_empty() {
            crate::regions::handler_count(plan)
        } else {
            plan.handlers.len()
        };
        let dead = if crate::bindings::dead_length_arms(plan).is_empty() {
            0
        } else {
            plan.nodes
                .iter()
                .filter(|n| {
                    crate::bindings::dead_length_site(plan, n)
                        && crate::regions::included(plan, n.parent, n.arm)
                })
                .flat_map(|n| n.handlers.iter())
                .filter(|id| {
                    plan.facts.cold_region.is_none()
                        || plan.handler(*id).event != exact_plan::EventKind::Navigate
                })
                .count()
        };
        let planned = planned - dead;
        if count == recorded && count == planned {
            Ok(())
        } else {
            Err(format!(
                "Handler census: {count} emitted, {recorded} recorded, {planned} planned"
            ))
        }
    }

    pub fn want(&mut self, key: String) {
        self.expected.insert(key);
    }
    pub fn record(&mut self, key: String, class: &'static str) {
        self.emitted.entry(key).or_default().insert(class);
    }
    pub fn drops(&self, _key: &str) -> bool {
        #[cfg(test)]
        return self.omit.as_deref() == Some(_key);
        #[cfg(not(test))]
        false
    }
    pub fn plan(&mut self, plan: &Plan) {
        self.visit_excluded.take();
        for node in plan.nodes.iter() {
            let dead = !plan.baked_site(&node) || crate::bindings::dead_length_site(plan, &node);
            for key in node
                .handlers
                .iter()
                .map(|id| format!("handler {}", id.0))
                .chain(node.bindings.iter().map(|id| format!("binding {}", id.0)))
            {
                if dead && !self.drops(&key) {
                    self.record(key.clone(), "build");
                }
                self.want(key);
            }
        }
        for (id, _) in plan.resources.iter().enumerate() {
            self.want(format!("resource {id}"));
        }
    }
    pub fn finish(&mut self, plan: &Plan, live: bool) -> Result<(), Box<exact_diag::Diagnostic>> {
        for node in plan.nodes.iter() {
            for id in node.bindings.iter() {
                let key = format!("binding {}", id.0);
                if !live
                    && !self.emitted.contains_key(&key)
                    && !active::depends(plan, plan.binding(id).expr)
                {
                    self.record(key, "build");
                }
            }
        }
        let failures: Vec<_> = self
            .expected
            .iter()
            .filter(|key| {
                self.emitted.get(*key).is_none_or(|c| {
                    c.len() != 1 && !(self.mixed && c.iter().eq(["markup", "script"].iter()))
                })
            })
            .cloned()
            .collect();
        if failures.is_empty() {
            return Ok(());
        }
        Err(refusal(
            STATIC,
            format!("Unaccounted plan items: {}", failures.join(", ")),
            "Emit or settle every named item, or refuse its unsupported feature before publication",
        )
        .into())
    }
}
