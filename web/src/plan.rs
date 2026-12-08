//! A plan with the facts projection reads from all of it. Each expression
//! lowered reads them, so each is computed once per plan, not once per read.

pub(crate) use crate::plan_overlay::WebOverlay;
use exact_plan::{HandlersId, HandlersRow, TimersRow};
use exact_runner::{runner::router::RouterContext, Runner};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{BTreeMap, BTreeSet},
    ops::Deref,
};

pub(crate) struct Plan<'p> {
    plan: &'p exact_plan::Plan,
    pub(crate) idref_sources: Option<&'p contract::SourceMap>,
    pub(crate) router_cache: Option<&'p RouterCache>,
    pub(crate) timers: Timers<'p>,
    pub(crate) locations: Option<&'p dyn crate::routes::LocationLookup>,
    pub(crate) facts: Facts,
}

#[derive(Clone, Copy)]
pub(crate) struct Timers<'p> {
    rows: &'p [TimersRow],
    selected: Option<&'p [usize]>,
}

impl<'p> Timers<'p> {
    pub(crate) fn iter(&self) -> impl Iterator<Item = &'p TimersRow> + '_ {
        self.into_iter()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.selected
            .map_or(self.rows.is_empty(), <[usize]>::is_empty)
    }
}

impl std::ops::Index<usize> for Timers<'_> {
    type Output = TimersRow;

    fn index(&self, index: usize) -> &TimersRow {
        &self.rows[self.selected.map_or(index, |ids| ids[index])]
    }
}

pub(crate) enum TimerIter<'p> {
    All(std::slice::Iter<'p, TimersRow>),
    Selected(&'p [TimersRow], std::slice::Iter<'p, usize>),
}

impl<'p> Iterator for TimerIter<'p> {
    type Item = &'p TimersRow;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::All(rows) => rows.next(),
            Self::Selected(rows, ids) => ids.next().map(|&id| &rows[id]),
        }
    }
}

impl<'p> IntoIterator for &Timers<'p> {
    type Item = &'p TimersRow;
    type IntoIter = TimerIter<'p>;

    fn into_iter(self) -> Self::IntoIter {
        match self.selected {
            Some(ids) => TimerIter::Selected(self.rows, ids.iter()),
            None => TimerIter::All(self.rows.iter()),
        }
    }
}

#[derive(Default)]
pub(crate) struct RouterCache {
    key: Option<[u8; 32]>,
    context: OnceCell<Result<RouterContext, String>>,
}

impl RouterCache {
    pub(crate) fn for_publication(&mut self, key: [u8; 32]) -> &Self {
        if self.key != Some(key) {
            self.key = Some(key);
            self.context.take();
        }
        self
    }
}

#[derive(Default)]
pub(crate) struct Facts {
    pub(crate) early_input: OnceCell<std::rc::Rc<crate::control::admission::Admission>>,
    pub(crate) drawings: crate::drawing::Drawings,
    pub(crate) development: bool,
    pub(crate) id_declarations: OnceCell<crate::projection::props::idref::Declarations>,
    pub(crate) dialog_copies:
        OnceCell<std::rc::Rc<[crate::projection::props::idref::ComponentCopy]>>,
    pub(crate) dialog_row_ids: RefCell<BTreeMap<usize, String>>,
    pub(crate) dialog_row_handlers: RefCell<BTreeSet<u32>>,
    pub(crate) scoped_dialog: Cell<bool>,
    pub(crate) unscoped_dialog: Cell<bool>,
    pub(crate) authored_tab_keys: BTreeSet<u32>,
    pub(crate) viewport_bake: BTreeMap<u32, (exact_plan::Value, bool)>,
    pub(crate) derive_cache: Cell<bool>,
    pub(crate) shapes: OnceCell<crate::shapes::Shapes>,
    pub(crate) expr_helpers: Cell<crate::expr::Helpers>,
    pub(crate) expr_finite: Cell<bool>,
    pub(crate) list_maximum: Cell<bool>,
    pub(crate) flat_view: Cell<bool>,
    pub(crate) outer_item_reads: RefCell<BTreeSet<(exact_plan::RegionsId, exact_plan::RegionsId)>>,
    pub(crate) route_inputs: BTreeSet<usize>,
    pub(crate) visit_restored_slots: RefCell<Vec<u32>>,
    pub(crate) view_each: Cell<bool>,
    pub(crate) covered_regions: Cell<bool>,
    pub(crate) member_collection: Cell<bool>,
    pub(crate) member_version: Cell<bool>,
    pub(crate) visit_resource_inputs: Cell<bool>,
    pub(crate) leaf_slots: OnceCell<BTreeSet<u32>>,
    pub(crate) binding_graph: Cell<bool>,
    pub(crate) hatch_bindings: OnceCell<Vec<usize>>,
    pub(crate) derive_functions: RefCell<BTreeMap<u32, String>>,
    view: OnceCell<exact_plan::PlanView>,
    baked_arms: OnceCell<BTreeMap<exact_plan::RegionsId, usize>>,
    route_table: OnceCell<exact_route::Table>,
    route_index: OnceCell<exact_route::PatternIndex>,
    #[cfg(test)]
    pub(crate) route_index_work: Cell<u64>,
    #[cfg(test)]
    pub(crate) scan_route_patterns: bool,
    #[cfg(test)]
    pub(crate) publication_work: std::rc::Rc<crate::census::PublicationWork>,
    /// Guard membership is invariant across route documents.
    pub(crate) name_guards: std::rc::Rc<OnceCell<crate::regions::NameGuards>>,
    pub(crate) route_handlers: OnceCell<usize>,
    /// A route-name-only guard's selected arm; URL parameters stay live.
    pub(crate) route_arms: Option<std::collections::BTreeMap<u32, usize>>,
    /// A cold document needs URL reads, but has not activated the navigation session.
    pub(crate) cold_region: Option<ColdRegion>,
    pub(crate) route_href: Cell<bool>,
    pub(crate) fragment_href: Cell<bool>,
    pub(crate) route_encode: Cell<bool>,
    pub(crate) embed_non_doc: Cell<bool>,
    pub(crate) href_writes: OnceCell<BTreeMap<u32, Vec<exact_plan::Code>>>,
    /// Slots the page reads or writes, in id order (`resource::slots`).
    pub(crate) slots: OnceCell<Vec<u32>>,
    /// Slots a handler's action writes (`active::writable`).
    pub(crate) writable: OnceCell<BTreeSet<u32>>,
    pub(crate) length_writes: OnceCell<BTreeSet<u32>>,
    pub(crate) length_stops: OnceCell<crate::bindings::stops::Stops>,
    pub(crate) fixed_lengths: RefCell<BTreeMap<(u32, u32), Option<exact_plan::Value>>>,
    pub(crate) validation_writes: OnceCell<BTreeSet<u32>>,
    /// Whether any reachable code does arithmetic (`resource::guarded`).
    pub(crate) guarded: OnceCell<bool>,
    pub(crate) app_id: Option<String>,
    pub(crate) commands: OnceCell<crate::commands::Selection>,
    pub(crate) controlled: OnceCell<bool>,
    pub(crate) direct_form: OnceCell<bool>,
    pub(crate) derive_transaction: OnceCell<bool>,
    pub(crate) dynamic_setter: Cell<bool>,
    pub(crate) changing_mode: OnceCell<bool>,
    pub(crate) window_pins: OnceCell<bool>,
    pub(crate) list_windows: OnceCell<BTreeMap<usize, crate::list_window::Window>>,
    pub(crate) ink_boundaries: OnceCell<Result<Vec<crate::mode::Ink>, String>>,
    pub(crate) live_shadow: bool,
    pub(crate) live_length: bool,
    pub(crate) dead_length_arms: OnceCell<BTreeSet<exact_plan::ArmsId>>,
    pub(crate) height_drag: OnceCell<Option<crate::height_drag::Shape>>,
    pub(crate) transition_css: Cell<bool>,
    pub(crate) local_insets: Cell<bool>,
    pub(crate) transactional: OnceCell<bool>,
    pub(crate) joined: OnceCell<bool>,
    pub(crate) scroll_retention: OnceCell<bool>,
    pub(crate) indexed: OnceCell<bool>,
    pub(crate) url_prelude: OnceCell<String>,
}

impl Facts {
    pub(crate) fn local_style_turn(&self) -> bool {
        self.live_shadow || self.live_length
    }
}

#[derive(Clone)]
pub(crate) struct ColdRegion {
    pub(crate) prelude: String,
    pub(crate) has_url: bool,
    pub(crate) module_url: bool,
    pub(crate) slots: Vec<u32>,
}

impl<'p> Plan<'p> {
    pub(crate) fn new(plan: &'p exact_plan::Plan) -> Self {
        Plan {
            plan,
            idref_sources: None,
            router_cache: None,
            timers: Timers {
                rows: &plan.timers,
                selected: None,
            },
            locations: None,
            facts: Facts::default(),
        }
    }

    pub(crate) fn selection(&self) -> Plan<'p> {
        let mut plan = Plan::new(self.plan);
        plan.router_cache = self.router_cache;
        plan.timers = self.timers;
        plan.locations = self.locations;
        plan.facts.name_guards.clone_from(&self.facts.name_guards);
        plan.facts.route_inputs.clone_from(&self.facts.route_inputs);
        #[cfg(test)]
        plan.facts
            .publication_work
            .clone_from(&self.facts.publication_work);
        plan
    }

    pub(crate) fn select_timers<'a>(&'a self, ids: &'a [usize]) -> Plan<'a> {
        let mut plan = self.selection();
        plan.timers.selected = Some(ids);
        plan
    }

    pub(crate) fn handler(&self, id: HandlersId) -> std::borrow::Cow<'_, HandlersRow> {
        let index = id.0 as usize;
        let row = &self.handlers[index];
        if self.facts.route_inputs.contains(&index) {
            std::borrow::Cow::Owned(HandlersRow {
                event: exact_plan::EventKind::Press,
                ..row.clone()
            })
        } else {
            std::borrow::Cow::Borrowed(row)
        }
    }

    pub(crate) fn copy_program(&self) -> exact_plan::Plan {
        #[cfg(test)]
        {
            let rows = &self.facts.publication_work.copied_route_rows;
            rows.set(rows.get() + self.routes.len());
        }
        self.plan.clone()
    }

    fn router_context<'a>(&self, cache: &'a RouterCache) -> Result<&'a RouterContext, String> {
        cache
            .context
            .get_or_init(|| {
                #[cfg(all(test, debug_assertions))]
                if let Some(work) = &self.facts.publication_work.routing {
                    return RouterContext::observed(self.copy_program(), work)
                        .map_err(|error| format!("{error:?}"));
                }
                RouterContext::new(self.copy_program()).map_err(|error| format!("{error:?}"))
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    pub(crate) fn evaluation_router(
        &self,
    ) -> Result<Option<Box<dyn exact_runner::runner::Routing>>, String> {
        #[cfg(test)]
        if self.facts.publication_work.rebuild_evaluation_router {
            return self
                .router_context(&RouterCache::default())
                .map(RouterContext::session);
        }
        match self.router_cache {
            Some(cache) => self.router_context(cache).map(RouterContext::session),
            None => exact_runner::runner::routing(self).map_err(|error| format!("{error:?}")),
        }
    }

    pub(crate) fn boot(&self, url: &str) -> Result<Runner<()>, Box<exact_diag::Diagnostic>> {
        let fresh = RouterCache::default();
        let cache = self.router_cache.unwrap_or(&fresh);
        #[cfg(test)]
        let cache = if self.facts.publication_work.rebuild_router {
            &fresh
        } else {
            cache
        };
        let unsupported = |error| {
            Box::new(crate::projection::unsupported(format!(
                "Static settlement failed: {error}"
            )))
        };
        self.router_context(cache)
            .map_err(unsupported)
            .and_then(|context| {
                Runner::boot_with_router(
                    context,
                    (),
                    exact_kernel::Kernel::with_monospace(),
                    Default::default(),
                    url,
                )
                .map_err(|error| unsupported(format!("{error:?}")))
            })
    }

    pub(crate) fn route_table(&self) -> &exact_route::Table {
        self.facts.route_table.get_or_init(|| exact_route::Table {
            routes: self
                .routes
                .iter()
                .map(|r| exact_route::Route {
                    name: self.str(r.name).into(),
                    pattern: self.str(r.pattern).into(),
                    parent: r.parent.map(|p| p.0 as usize),
                    tab: r.tab,
                    notfound: r.notfound,
                })
                .collect(),
        })
    }

    fn count_route_node(&self) {
        #[cfg(test)]
        self.facts
            .route_index_work
            .set(self.facts.route_index_work.get() + 1);
    }

    pub(crate) fn route_index(&self) -> &exact_route::PatternIndex {
        self.facts
            .route_index
            .get_or_init(|| self.route_table().pattern_index(|| self.count_route_node()))
    }

    pub(crate) fn route_pattern(&self, url: &str) -> Option<usize> {
        #[cfg(test)]
        if self.facts.scan_route_patterns {
            return self.scan_route_patterns(url);
        }
        self.route_index().lookup(url, || self.count_route_node())
    }

    #[cfg(test)]
    fn scan_route_patterns(&self, url: &str) -> Option<usize> {
        let url = exact_route::canonical(url);
        let path = url.split('?').next().unwrap();
        if path != "/" && path.ends_with('/') {
            return None;
        }
        let segments = |path: &str| {
            if path == "/" {
                0
            } else {
                path[1..].split('/').count()
            }
        };
        self.routes.iter().position(|row| {
            self.count_route_node();
            if row.notfound {
                return false;
            }
            let pattern = exact_route::canonical(self.str(row.pattern));
            segments(&pattern) == segments(path)
                && pattern[1..]
                    .split('/')
                    .zip(path[1..].split('/'))
                    .all(|(part, input)| {
                        if part.starts_with(':') {
                            !input.is_empty()
                        } else {
                            part == input
                        }
                    })
        })
    }

    pub(crate) fn baked_arms(&self) -> &BTreeMap<exact_plan::RegionsId, usize> {
        self.facts.baked_arms.get_or_init(|| {
            self.regions
                .iter()
                .enumerate()
                .filter(|(_, region)| region.kind == exact_plan::RegionKind::When)
                .filter_map(|(id, region)| {
                    crate::baked_arms::branch(self, region.subject)
                        .map(|branch| (exact_plan::RegionsId(id as u32), branch))
                })
                .collect()
        })
    }

    /// The arm a settled route selection takes in a region: its recorded arm, or the false
    /// arm of an indexed route-name guard that a sparse selection leaves out. Baked app-data
    /// arms stay separate, so a selection never changes which sites the plan reaches.
    pub(crate) fn route_arm(&self, region: u32) -> Option<usize> {
        let arms = self.facts.route_arms.as_ref()?;
        arms.get(&region)
            .copied()
            .or_else(|| crate::regions::unmatched_name_guard(self, region).then_some(1))
    }

    pub(crate) fn plan_view(&self) -> &exact_plan::PlanView {
        self.facts
            .view
            .get_or_init(|| exact_plan::PlanView::new(self.plan))
    }

    pub(crate) fn node_parent(&self, id: exact_plan::NodesId) -> Option<exact_plan::NodesId> {
        self.plan_view().node_parent(id)
    }

    pub(crate) fn node_arm(&self, id: exact_plan::NodesId) -> Option<exact_plan::ArmsId> {
        self.plan_view().node_arm(id)
    }

    pub(crate) fn node_order(&self, id: exact_plan::NodesId) -> u32 {
        self.plan_view().node_order(id)
    }

    pub(crate) fn region_parent(&self, id: exact_plan::RegionsId) -> Option<exact_plan::NodesId> {
        self.plan_view().region_parent(id)
    }

    pub(crate) fn region_arm(&self, id: exact_plan::RegionsId) -> Option<exact_plan::ArmsId> {
        self.plan_view().region_arm(id)
    }

    pub(crate) fn region_order(&self, id: exact_plan::RegionsId) -> u32 {
        self.plan_view().region_order(id)
    }

    pub(crate) fn region_arms(&self, id: exact_plan::RegionsId) -> &[exact_plan::ArmsId] {
        self.plan_view().region_arms(id)
    }

    pub(crate) fn baked_arm(&self, arm: exact_plan::ArmsId) -> bool {
        let region = self.arm(arm).region;
        self.baked_arms()
            .get(&region)
            .is_none_or(|&index| self.region_arms(region).get(index) == Some(&arm))
    }

    pub(crate) fn baked_site_id(&self, id: exact_plan::NodesId) -> bool {
        self.baked_path(self.node_parent(id), self.node_arm(id))
    }

    pub(crate) fn baked_path(
        &self,
        mut parent: Option<exact_plan::NodesId>,
        mut arm: Option<exact_plan::ArmsId>,
    ) -> bool {
        if self.baked_arms().is_empty() {
            return true;
        }
        loop {
            if let Some(id) = parent {
                (parent, arm) = (self.node_parent(id), self.node_arm(id));
            } else if let Some(id) = arm {
                if !self.baked_arm(id) {
                    return false;
                }
                let rid = self.arm(id).region;
                (parent, arm) = (self.region_parent(rid), self.region_arm(rid));
            } else {
                return true;
            }
        }
    }

    pub(crate) fn view_nodes(&self) -> impl Iterator<Item = (usize, exact_plan::NodesRow)> + '_ {
        self.nodes
            .iter()
            .enumerate()
            .filter(move |(i, _)| self.baked_site_id(exact_plan::NodesId(*i as u32)))
    }

    pub(crate) fn view_bindings(&self) -> impl Iterator<Item = exact_plan::BindingsRow> + '_ {
        self.view_nodes()
            .flat_map(move |(_, node)| node.bindings.iter().map(move |id| self.binding(id)))
    }

    pub(crate) fn view_handlers(
        &self,
    ) -> impl Iterator<Item = std::borrow::Cow<'_, HandlersRow>> + '_ {
        self.view_nodes()
            .flat_map(move |(_, node)| node.handlers.iter().map(move |id| self.handler(id)))
    }
    pub(crate) fn children(
        &self,
        parent: Option<exact_plan::NodesId>,
        arm: Option<exact_plan::ArmsId>,
    ) -> (&[usize], &[usize]) {
        if arm.is_some_and(|id| !self.baked_arm(id)) {
            return (&[], &[]);
        }
        self.plan_view().node_and_region_indices(parent, arm)
    }
    pub(crate) fn nodes_at(
        &self,
        parent: Option<exact_plan::NodesId>,
        arm: Option<exact_plan::ArmsId>,
    ) -> impl Iterator<Item = (usize, exact_plan::NodesRow)> + '_ {
        self.children(parent, arm)
            .0
            .iter()
            .map(|i| (*i, self.node(exact_plan::NodesId(*i as u32))))
    }
    pub(crate) fn regions_at(
        &self,
        parent: Option<exact_plan::NodesId>,
        arm: Option<exact_plan::ArmsId>,
    ) -> impl Iterator<Item = (usize, &exact_plan::RegionsRow)> {
        self.children(parent, arm)
            .1
            .iter()
            .map(|i| (*i, &self.regions[*i]))
    }
}

impl Deref for Plan<'_> {
    type Target = exact_plan::Plan;
    fn deref(&self) -> &exact_plan::Plan {
        self.plan
    }
}
