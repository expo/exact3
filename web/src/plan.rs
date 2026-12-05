//! A plan with the facts projection reads from all of it. Each expression
//! lowered reads them, so each is computed once per plan, not once per read.

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{BTreeMap, BTreeSet},
    ops::Deref,
};

pub(crate) struct Plan<'p> {
    plan: &'p exact_plan::Plan,
    pub(crate) idref_sources: Option<&'p contract::SourceMap>,
    pub(crate) facts: Facts,
}

type Children = (Vec<usize>, Vec<usize>);
type ChildrenIndex = BTreeMap<(Option<u32>, Option<u32>), Children>;

/// Plan-wide facts that are invariant across route documents and `route_arms` selections.
/// Shared in O(1) via `Rc` across `fork_shared` and `fork_for_route`.
#[derive(Default)]
pub(crate) struct SharedFacts {
    pub(crate) id_declarations: OnceCell<crate::projection::props::idref::Declarations>,
    pub(crate) dialog_copies:
        OnceCell<std::rc::Rc<[crate::projection::props::idref::ComponentCopy]>>,
    pub(crate) leaf_slots: OnceCell<BTreeSet<u32>>,
    pub(crate) hatch_bindings: OnceCell<Vec<usize>>,
    children: OnceCell<ChildrenIndex>,
    component_uses_index: OnceCell<BTreeMap<(Option<u32>, Option<u32>), Vec<usize>>>,
    baked_arms: OnceCell<BTreeMap<exact_plan::RegionsId, usize>>,
    route_table: OnceCell<exact_route::Table>,
    /// Guard membership is invariant across route documents.
    pub(crate) name_guards: OnceCell<Vec<(usize, bool)>>,
    /// Pre-parsed simple `top(nav).name == / != "literal"` guard matcher (O(R) build, O(1) per route).
    pub(crate) guard_matcher: OnceCell<crate::regions::GuardMatcher>,
    /// Literal route pattern -> index in `plan.routes` for O(1) static route lookup.
    route_by_pattern: OnceCell<std::collections::HashMap<String, usize>>,
    pub(crate) href_writes: OnceCell<BTreeMap<u32, Vec<exact_plan::Code>>>,
    /// Slots the page reads or writes, in id order (`resource::slots`).
    pub(crate) slots: OnceCell<Vec<u32>>,
    /// Slots a handler's action writes (`active::writable`).
    pub(crate) writable: OnceCell<BTreeSet<u32>>,
    pub(crate) length_writes: OnceCell<BTreeSet<u32>>,
    /// Whether any reachable code does arithmetic (`resource::guarded`).
    pub(crate) guarded: OnceCell<bool>,
    pub(crate) commands: OnceCell<crate::commands::Selection>,
    pub(crate) controlled: OnceCell<bool>,
    pub(crate) direct_form: OnceCell<bool>,
    pub(crate) changing_mode: OnceCell<bool>,
    pub(crate) window_pins: OnceCell<bool>,
    pub(crate) list_windows: OnceCell<BTreeMap<usize, crate::list_window::Window>>,
    pub(crate) joined: OnceCell<bool>,
    pub(crate) scroll_retention: OnceCell<bool>,
    pub(crate) indexed: OnceCell<bool>,
    pub(crate) has_destructive: OnceCell<bool>,
    pub(crate) has_each_region: OnceCell<bool>,
    pub(crate) url_prelude: OnceCell<String>,
}

/// Whole-plan (`route_arms == None`) facts shared across per-route projections in O(1).
#[derive(Default)]
pub(crate) struct FullPlanFacts {
    pub(crate) reachable_length: OnceCell<bool>,
    pub(crate) retain_focus: OnceCell<bool>,
    pub(crate) launch_set: OnceCell<exact_plan::launch_set::LaunchSet>,
    pub(crate) control_hooks_page: OnceCell<crate::control::Hooks>,
    pub(crate) control_hooks_fragment: OnceCell<crate::control::Hooks>,
}

#[derive(Default)]
pub(crate) struct Facts {
    pub(crate) shared: std::rc::Rc<SharedFacts>,
    pub(crate) full: std::rc::Rc<FullPlanFacts>,
    pub(crate) early_input: OnceCell<std::rc::Rc<crate::control::admission::Admission>>,
    pub(crate) drawings: crate::drawing::Drawings,
    pub(crate) development: bool,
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
    pub(crate) binding_graph: Cell<bool>,
    pub(crate) derive_functions: RefCell<BTreeMap<u32, String>>,
    pub(crate) route_handlers: OnceCell<usize>,
    /// A route-name-only guard's selected arm; URL parameters stay live.
    pub(crate) route_arms: Option<std::collections::BTreeMap<u32, usize>>,
    /// A cold document needs URL reads, but has not activated the navigation session.
    pub(crate) cold_region: Option<ColdRegion>,
    pub(crate) route_href: Cell<bool>,
    pub(crate) fragment_href: Cell<bool>,
    pub(crate) route_encode: Cell<bool>,
    pub(crate) length_stops: OnceCell<crate::bindings::stops::Stops>,
    pub(crate) fixed_lengths: RefCell<BTreeMap<(u32, u32), Option<exact_plan::Value>>>,
    pub(crate) validation_writes: OnceCell<BTreeSet<u32>>,
    pub(crate) derive_transaction: OnceCell<bool>,
    pub(crate) dynamic_setter: Cell<bool>,
    pub(crate) ink_boundaries: OnceCell<Result<Vec<crate::mode::Ink>, String>>,
    pub(crate) live_shadow: bool,
    pub(crate) live_length: bool,
    pub(crate) dead_length_arms: OnceCell<BTreeSet<exact_plan::ArmsId>>,
    pub(crate) height_drag: OnceCell<Option<crate::height_drag::Shape>>,
    pub(crate) transition_css: Cell<bool>,
    pub(crate) local_insets: Cell<bool>,
    pub(crate) transactional: OnceCell<bool>,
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
    pub(crate) slots: Vec<u32>,
}

impl<'p> Plan<'p> {
    pub(crate) fn new(plan: &'p exact_plan::Plan) -> Self {
        Plan {
            plan,
            idref_sources: None,
            facts: Facts::default(),
        }
    }
    pub(crate) fn raw(&self) -> &'p exact_plan::Plan {
        self.plan
    }

    pub(crate) fn has_each_region(&self) -> bool {
        *self.facts.shared.has_each_region.get_or_init(|| {
            self.regions
                .iter()
                .any(|r| r.kind == exact_plan::RegionKind::Each)
        })
    }

    pub(crate) fn has_destructive(&self) -> bool {
        *self.facts.shared.has_destructive.get_or_init(|| {
            self.nodes.iter().enumerate().any(|(site, _)| {
                crate::projection::props::binding(
                    self,
                    site,
                    exact_scene_schema::PropId::Destructive,
                )
                .is_some()
            })
        })
    }

    /// Forks a fresh per-route `Plan` (`route_arms == None`) sharing all plan-invariant
    /// and whole-plan `OnceCell` caches in O(1).
    pub(crate) fn fork_shared(&self) -> Self {
        let forked = Plan {
            plan: self.plan,
            idref_sources: self.idref_sources,
            facts: Facts {
                shared: std::rc::Rc::clone(&self.facts.shared),
                full: std::rc::Rc::clone(&self.facts.full),
                ..Facts::default()
            },
        };
        crate::control::admission::hand(self, &forked);
        if let Some(dead) = self.facts.dead_length_arms.get() {
            let _ = forked.facts.dead_length_arms.set(dead.clone());
        }
        if let Some(&t) = self.facts.transactional.get() {
            let _ = forked.facts.transactional.set(t);
        }
        if let Some(&d) = self.facts.derive_transaction.get() {
            let _ = forked.facts.derive_transaction.set(d);
        }
        forked
    }

    /// Forks a route-specific view of `self` with `route_arms` while sharing every
    /// plan-invariant cache in O(1).
    pub(crate) fn fork_for_route(&self, route_arms: BTreeMap<u32, usize>) -> Self {
        let mut forked = Plan {
            plan: self.plan,
            idref_sources: self.idref_sources,
            facts: Facts {
                shared: std::rc::Rc::clone(&self.facts.shared),
                ..Facts::default()
            },
        };
        crate::control::admission::hand(self, &forked);
        if let Some(dead) = self.facts.dead_length_arms.get() {
            if dead.is_empty() {
                let _ = forked.facts.dead_length_arms.set(BTreeSet::new());
            }
        }
        if let Some(None) = self.facts.height_drag.get() {
            let _ = forked.facts.height_drag.set(None);
        }
        if self.facts.derive_transaction.get() == Some(&false) {
            let _ = forked.facts.derive_transaction.set(false);
        }
        if self.facts.transactional.get() == Some(&false) {
            let _ = forked.facts.transactional.set(false);
        }
        forked
            .facts
            .authored_tab_keys
            .clone_from(&self.facts.authored_tab_keys);
        forked.facts.route_arms = Some(route_arms);
        forked
    }
    pub(crate) fn route_table(&self) -> &exact_route::Table {
        self.facts
            .shared
            .route_table
            .get_or_init(|| exact_route::Table {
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
    /// O(1) lookup of a literal (non-parameterized) route pattern -> index in `self.routes`.
    pub(crate) fn literal_route_index(&self, path: &str) -> Option<usize> {
        let map = self.facts.shared.route_by_pattern.get_or_init(|| {
            let mut m = std::collections::HashMap::with_capacity(self.routes.len());
            for (i, r) in self.routes.iter().enumerate() {
                if !r.notfound {
                    let pat = self.str(r.pattern);
                    if !pat.contains(':') {
                        m.entry(pat.to_owned()).or_insert(i);
                    }
                }
            }
            m
        });
        map.get(path).copied()
    }

    pub(crate) fn baked_arms(&self) -> &BTreeMap<exact_plan::RegionsId, usize> {
        self.facts.shared.baked_arms.get_or_init(|| {
            self.regions
                .iter()
                .enumerate()
                .filter(|(id, region)| {
                    region.kind == exact_plan::RegionKind::When
                        && !self.is_component_carrier_region(exact_plan::RegionsId(*id as u32))
                })
                .filter_map(|(id, region)| {
                    crate::baked_arms::branch(self, region.subject)
                        .map(|branch| (exact_plan::RegionsId(id as u32), branch))
                })
                .collect()
        })
    }

    pub(crate) fn baked_arm(&self, arm: exact_plan::ArmsId) -> bool {
        let region = self.arm(arm).region;
        self.baked_arms()
            .get(&region)
            .is_none_or(|&index| self.region(region).arms.iter().nth(index) == Some(arm))
    }

    pub(crate) fn baked_site(&self, node: &exact_plan::NodesRow) -> bool {
        self.baked_path(node.parent, node.arm)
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
                let node = self.node(id);
                (parent, arm) = (node.parent, node.arm);
            } else if let Some(id) = arm {
                if !self.baked_arm(id) {
                    return false;
                }
                let region = self.region(self.arm(id).region);
                (parent, arm) = (region.parent, region.arm);
            } else {
                return true;
            }
        }
    }

    pub(crate) fn view_nodes(&self) -> impl Iterator<Item = (usize, exact_plan::NodesRow)> + '_ {
        self.nodes
            .iter()
            .enumerate()
            .filter(move |(_, node)| self.baked_site(node))
    }

    pub(crate) fn view_bindings(&self) -> impl Iterator<Item = exact_plan::BindingsRow> + '_ {
        self.view_nodes()
            .flat_map(move |(_, node)| node.bindings.iter().map(move |id| self.binding(id)))
    }

    pub(crate) fn view_handlers(&self) -> impl Iterator<Item = &exact_plan::HandlersRow> + '_ {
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
        self.facts
            .shared
            .children
            .get_or_init(|| {
                let mut index = ChildrenIndex::new();
                for (i, n) in self.nodes.iter().enumerate() {
                    index
                        .entry((n.parent.map(|p| p.0), n.arm.map(|a| a.0)))
                        .or_default()
                        .0
                        .push(i);
                }
                for (i, r) in self.regions.iter().enumerate() {
                    if self.is_component_carrier_region(exact_plan::RegionsId(i as u32)) {
                        continue;
                    }
                    index
                        .entry((r.parent.map(|p| p.0), r.arm.map(|a| a.0)))
                        .or_default()
                        .1
                        .push(i);
                }
                index
            })
            .get(&(parent.map(|p| p.0), arm.map(|a| a.0)))
            .map_or((&[][..], &[][..]), |(nodes, regions)| {
                (nodes.as_slice(), regions.as_slice())
            })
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
    pub(crate) fn is_route_owned_slot(&self, slot: &exact_plan::SlotsRow) -> bool {
        slot.owner.is_some() && !self.is_inside_component_def(slot.owner)
    }

    pub(crate) fn component_uses_at(
        &self,
        parent: Option<exact_plan::NodesId>,
        arm: Option<exact_plan::ArmsId>,
    ) -> &[usize] {
        if self.component_uses.is_empty() || arm.is_some_and(|id| !self.baked_arm(id)) {
            return &[];
        }
        self.facts
            .shared
            .component_uses_index
            .get_or_init(|| {
                let mut index: BTreeMap<(Option<u32>, Option<u32>), Vec<usize>> = BTreeMap::new();
                for (i, u) in self.component_uses.iter().enumerate() {
                    index
                        .entry((u.parent.map(|p| p.0), u.arm.map(|a| a.0)))
                        .or_default()
                        .push(i);
                }
                index
            })
            .get(&(parent.map(|p| p.0), arm.map(|a| a.0)))
            .map_or(&[][..], Vec::as_slice)
    }
}

impl Deref for Plan<'_> {
    type Target = exact_plan::Plan;
    fn deref(&self) -> &exact_plan::Plan {
        self.plan
    }
}
