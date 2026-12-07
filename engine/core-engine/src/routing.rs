use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_scene::{Entry, Presentation, Rows};

#[derive(Default)]
pub(super) struct Entries {
    pub rows: Rows<Entry>,
    #[cfg(exact_native)]
    pub pushed: alloc::collections::BTreeSet<u64>,
}
/// The location table's spelling of a router's top visit, which an action may have written
/// in another spelling: `None` when the table refuses it. A router write is admitted by
/// this rule and a committed router's URL is spelled by it.
fn spelled(plan: &Plan, router: &exact_route::Router) -> Option<String> {
    #[cfg(exact_native)]
    {
        let has_tabs = plan.routes.iter().any(|r| r.tab);
        let declared = |name: &str| {
            if has_tabs {
                plan.routes
                    .iter()
                    .any(|r| r.tab && plan.str(r.name) == name)
            } else {
                plan.routes
                    .first()
                    .is_some_and(|r| plan.str(r.name) == name)
            }
        };
        if !router.tabs.iter().all(|tab| declared(&tab.name)) {
            return None;
        }
    }
    let top = exact_route::top(router)?;
    exact_engine_host::canonical_url(plan, Some(&top.location())).ok()
}

pub(super) fn viewport_geometry(
    viewport: Constraints,
    dual_screen: bool,
) -> exact_route::ViewportGeometry {
    let width_px = u32::try_from((viewport.width / 64).max(0)).unwrap_or(0);
    exact_route::ViewportGeometry::new(width_px, dual_screen)
}

pub(super) fn width_class(viewport: Constraints) -> exact_route::WidthClass {
    viewport_geometry(viewport, false).width_class()
}

/// True iff resizing between `old` and `next` crosses any `plan.route_splits` `min_width`
/// threshold (`LLP 1212.000` D2; O(S), zero work when `route_splits` is empty per P1/P9).
pub(super) fn split_thresholds_crossed(plan: &Plan, old: Constraints, next: Constraints) -> bool {
    if plan.route_splits.is_empty() {
        return false;
    }
    let old_px = viewport_geometry(old, false).width_px;
    let next_px = viewport_geometry(next, false).width_px;
    plan.route_splits
        .iter()
        .any(|s| (old_px >= s.min_width) != (next_px >= s.min_width))
}

fn scene_presentation(p: exact_route::StackPresentation) -> Presentation {
    match p {
        exact_route::StackPresentation::Push => Presentation::Push,
        exact_route::StackPresentation::Sheet | exact_route::StackPresentation::ModalOnCompact => {
            Presentation::Sheet
        }
        exact_route::StackPresentation::FullScreen => Presentation::FullScreen,
    }
}

/// A committed router has a top visit and a representable order for each entry. The URL is
/// the location table's spelling of the top visit and never the raw visit: `None` when the
/// table refuses it, as it can a launch's. A product that links no router (`ROUTES` false)
/// has none, and links none of this.
pub(super) fn projection<const DATA: bool, const ROUTES: bool, const SELECT: u32>(
    plan: &Plan,
    session: &Session<DATA, SELECT>,
    viewport: Constraints,
    dual_screen: bool,
) -> Option<(String, Entries)> {
    let route = if ROUTES { session.route() } else { None };
    let Some((routes, value)) = route else {
        return Some(("/".into(), Entries::default()));
    };
    let router = routes.router(value).expect("validated router");
    let url = routes.spelled(value, |router| spelled(plan, router))??;
    let mut entries = Entries::default();
    #[cfg(exact_native)]
    let selected = routes
        .table
        .routes
        .iter()
        .position(|r| r.tab && r.name == router.tab);
    let projected = exact_route::project_stacks_for_viewport(
        &routes.table,
        &router,
        routes.presentations(),
        routes.splits(),
        viewport_geometry(viewport, dual_screen),
    );
    let visits = router.tabs.iter().flat_map(|t| t.stack.iter());
    for (order, (item, visit)) in projected.into_iter().zip(visits).enumerate() {
        let presentation = scene_presentation(item.presentation) as u32;
        let modal_group = item.modal_group.map_or(0, |g| {
            u32::try_from(g.saturating_add(1)).unwrap_or(u32::MAX)
        });
        #[allow(unused_mut)]
        let mut row = Entry::new(
            item.visit_id,
            0,
            0,
            order as u32,
            presentation,
            item.route,
            modal_group,
            u32::from(item.column),
        );
        #[cfg(exact_native)]
        {
            if selected.is_some() {
                row.presented_stack = item.presented_stack;
                row.order = if item.presented_stack != 0 {
                    item.order
                } else {
                    0
                };
            }
            if modal_group == 0 && selected.map_or(order > 0, |_| item.order > 0) {
                entries.pushed.insert(item.visit_id);
            }
        }
        entries.rows.insert(item.visit_id, (row, visit.url.clone()));
    }
    Some((url, entries))
}

/// The orders of the selected tab's visits, where the tab is a declared one: such a stack
/// holds a visit, and an empty range is none.
#[cfg(not(exact_native))]
pub(super) fn seat<const DATA: bool, const SELECT: u32>(
    session: &Session<DATA, SELECT>,
) -> core::ops::Range<u32> {
    let Some((routes, value)) = session.route() else {
        return 0..0;
    };
    let router = routes.router(value).expect("validated router");
    let declared = &routes.table.routes;
    if !declared.iter().any(|r| r.tab && r.name == router.tab) {
        return 0..0;
    }
    let mut before = 0;
    for tab in &router.tabs {
        let visits = tab.stack.len() as u32;
        if tab.name == router.tab {
            return before..before + visits;
        }
        before += visits;
    }
    0..0
}

/// Project a committed router into `url` and `entries`. A router write is admitted only
/// when the table spells its top, so a committed router has a spelling; one without keeps
/// the URL and entries last projected, so a host is told only a spelling the table gave.
pub(super) fn reproject<const DATA: bool, const ROUTES: bool, const SELECT: u32>(
    plan: &Plan,
    session: &Session<DATA, SELECT>,
    viewport: Constraints,
    dual_screen: bool,
    url: &mut String,
    entries: &mut Entries,
    covered: &covered::Covered,
) {
    if ROUTES {
        covered.clear();
    }
    if let Some(projected) =
        projection::<DATA, ROUTES, SELECT>(plan, session, viewport, dual_screen)
    {
        (*url, *entries) = projected;
    }
}

/// The router link an engine's session runs: the product's, and beside its check the
/// location table's check of the visit a written router selects. A turn that writes a URL
/// the table refuses (a repeated query parameter, a path parameter that encodes a
/// separator, a fragment) is a refused turn, as it is on the current engine, whose router
/// makes the same check in each commit (`engine/interim/src/checked.rs`).
pub fn checked(routes: exact_core_plan::RouteLinks) -> exact_core_plan::RouteLinks {
    exact_core_plan::RouteLinks {
        location: Some(|plan, routes, value| {
            let spelling = routes.spelled(value, |router| spelled(plan, router));
            spelling.is_some_and(|spelling| spelling.is_some())
        }),
        ..routes
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    pub(super) fn go(&mut self, location: &str, writes: &mut Vec<Write>) -> Verdict {
        self.navigate(
            |table, _, resolve, router| exact_route::go(table, router, &resolve(location)).0,
            writes,
        )
    }

    /// Replace the active visit with `location`, resolving static redirects and minting a fresh
    /// visit ID when route, path parameter, or declared identity query changes (LLP 1212 D1/D3).
    pub fn replace(&mut self, location: &str) -> Verdict {
        let mut writes = Vec::new();
        let verdict = self.navigate(
            |table, identity_queries, resolve, router| {
                let id_qs: Vec<&str> = identity_queries.iter().map(String::as_str).collect();
                exact_route::replace_entity(table, router, &resolve(location), &id_qs).0
            },
            &mut writes,
        );
        self.record(Cause::Open(self.url.clone()), verdict, writes);
        verdict
    }

    /// Atomically discard every tab stack and open `location` with fresh visit IDs
    /// strictly continuing above `router.next` (LLP 1212 D1, LLP 1172.007 step 3).
    pub fn reset(&mut self, location: &str) -> Verdict {
        let mut writes = Vec::new();
        let verdict = self.navigate(
            |table, _, resolve, router| exact_route::reset(table, router, &resolve(location)).0,
            &mut writes,
        );
        if verdict == Verdict::Accepted && !self.plan.route_guards.is_empty() {
            self.broadcast_auth_fence_if_attached();
        }
        self.record(Cause::Open(self.url.clone()), verdict, writes);
        verdict
    }

    /// Pop the selected stack; a root is unchanged.
    pub(super) fn back(&mut self, writes: &mut Vec<Write>) -> Verdict {
        #[cfg(test)]
        if self.seed == Seed::InertBack {
            return Verdict::Accepted;
        }
        self.navigate(
            |table, _, _, router| exact_route::back(table, router).0,
            writes,
        )
    }

    /// Atomically dismiss a modal presentation group rooted at `modal_root_visit`,
    /// removing the modal root and every pushed descendant above it in one turn (LLP 1212 D3).
    pub fn dismiss_modal(&mut self, modal_root_visit: u64) -> Verdict {
        let mut writes = Vec::new();
        let verdict = self.dismiss_modal_writes(modal_root_visit, &mut writes);
        self.record(Cause::Open(self.url.clone()), verdict, writes);
        verdict
    }

    pub(super) fn dismiss_modal_writes(
        &mut self,
        modal_root_visit: u64,
        writes: &mut Vec<Write>,
    ) -> Verdict {
        self.navigate(
            |table, _, _, router| exact_route::dismiss_group(table, router, modal_root_visit).0,
            writes,
        )
    }

    /// Atomically dismiss the topmost modal group for the current viewport width class,
    /// falling back to `back` when no modal is presented (LLP 1212 D3).
    pub fn dismiss(&mut self) -> Verdict {
        let width = width_class(self.viewport);
        let presentations: Vec<exact_route::StackPresentation> = self
            .plan
            .routes
            .iter()
            .map(|r| match r.presentation {
                exact_plan::RoutePresentation::Push => exact_route::StackPresentation::Push,
                exact_plan::RoutePresentation::Sheet => exact_route::StackPresentation::Sheet,
                exact_plan::RoutePresentation::FullScreen => {
                    exact_route::StackPresentation::FullScreen
                }
                exact_plan::RoutePresentation::ModalOnCompact => {
                    exact_route::StackPresentation::ModalOnCompact
                }
            })
            .collect();
        let mut writes = Vec::new();
        let verdict = self.navigate(
            |table, _, _, router| exact_route::dismiss(table, router, &presentations, width).0,
            &mut writes,
        );
        self.record(Cause::Open(self.url.clone()), verdict, writes);
        verdict
    }

    /// Set the router to `router` as one navigation turn: how a test brings a fresh session
    /// to a committed stack without the history that numbered its visits.
    #[cfg(test)]
    pub(super) fn set_router(&mut self, router: exact_route::Router) -> Verdict {
        let mut writes = Vec::new();
        let verdict = self.navigate(|_, _, _, _| router, &mut writes);
        self.record(Cause::Open(self.url.clone()), verdict, writes);
        verdict
    }

    /// Apply the router's next value through the transactional route setter.
    fn navigate(
        &mut self,
        step: impl FnOnce(
            &exact_route::Table,
            &[String],
            &dyn Fn(&str) -> String,
            exact_route::Router,
        ) -> exact_route::Router,
        writes: &mut Vec<Write>,
    ) -> Verdict {
        // Boot refuses a router a product does not link, so without one there is no route.
        if !ROUTES {
            return Verdict::CommitRefused;
        }
        let sample = self.clock.as_mut().map(|clock| clock());
        let session = self.session.as_mut().expect("open document");
        let Some((routes, current)) = session.route() else {
            return Verdict::CommitRefused;
        };
        let router = routes.router(current).expect("settled router");
        let next = step(
            &routes.table,
            routes.identity_queries(),
            &|raw| routes.resolve_redirect(raw),
            router,
        );
        let value = routes.value(&next);
        if &value != current {
            if session.set_route(value, sample).is_err() {
                return Verdict::CommitRefused;
            }
            let slot = self.plan.router.unwrap();
            writes.push(journal::write(
                &self.plan,
                slot,
                session.slot(slot).unwrap(),
            ));
            #[cfg(test)]
            if self.seed == Seed::StaleRoute {
                self.publication.changed(true);
                return Verdict::Accepted;
            }
            reproject::<DATA, ROUTES, SELECT>(
                &self.plan,
                session,
                self.viewport,
                self.dual_screen,
                &mut self.url,
                &mut self.entries,
                &self.covered,
            );
            self.publication.changed(true);
            self.sync_window_target();
        }
        Verdict::Accepted
    }

    /// Replace the router with a validated restored snapshot (`LLP 1212.000` D4,
    /// `LLP 1212.001` D2). When `force_hold` is true, forces a `set_route` turn even
    /// if the restored router equals the current one so Phase 2 guard evaluation seats
    /// `@route_hold = true` atomically.
    #[cfg(not(exact_core_no_std))]
    pub(super) fn apply_restored_router(
        &mut self,
        router: exact_route::Router,
        force_hold: bool,
    ) -> Verdict {
        let mut writes = Vec::new();
        let verdict = if force_hold && ROUTES {
            let sample = self.clock.as_mut().map(|clock| clock());
            let session = self.session.as_mut().expect("open document");
            let Some((routes, _)) = session.route() else {
                return Verdict::CommitRefused;
            };
            let value = routes.value(&router);
            if session.set_route(value, sample).is_err() {
                Verdict::CommitRefused
            } else {
                let slot = self.plan.router.unwrap();
                writes.push(journal::write(
                    &self.plan,
                    slot,
                    session.slot(slot).unwrap(),
                ));
                reproject::<DATA, ROUTES, SELECT>(
                    &self.plan,
                    session,
                    self.viewport,
                    self.dual_screen,
                    &mut self.url,
                    &mut self.entries,
                    &self.covered,
                );
                self.publication.changed(true);
                self.sync_window_target();
                Verdict::Accepted
            }
        } else {
            self.navigate(|_, _, _, _| router, &mut writes)
        };
        self.record(Cause::Open(self.url.clone()), verdict, writes);
        verdict
    }

    /// Apply a sibling auth-fence reset locally without re-broadcasting (`LLP 1212.000` D4).
    #[cfg(not(exact_core_no_std))]
    pub(super) fn apply_local_fence_reset(&mut self, location: &str) -> Verdict {
        let mut writes = Vec::new();
        let verdict = self.navigate(
            |table, _, resolve, router| exact_route::reset(table, router, &resolve(location)).0,
            &mut writes,
        );
        self.record(Cause::Open(self.url.clone()), verdict, writes);
        verdict
    }

    #[cfg(exact_core_no_std)]
    pub(crate) fn sync_window_target(&self) {}

    #[cfg(exact_core_no_std)]
    pub(crate) fn broadcast_auth_fence_if_attached(&mut self) {}

    #[cfg(exact_core_no_std)]
    pub(crate) fn sync_auth_fence(&mut self) -> bool {
        false
    }
}
