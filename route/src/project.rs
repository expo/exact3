//! O(V + R) live-stack structural projection with modal boundary splitting (LLP 1209 D1/D3).

use crate::{Router, Table};
use alloc::vec::Vec;

/// Presentation of a route row inside a live session stack.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StackPresentation {
    /// Ordinary push onto the enclosing stack (or active modal stack).
    #[default]
    Push,
    /// Sheet presentation starting a new modal stack over what sits beneath.
    Sheet,
    /// Full-screen modal presentation starting a new modal stack.
    FullScreen,
    /// Sheet on compact width classes, ordinary push on regular width classes (`LLP 1209` D1/D3).
    ModalOnCompact,
}

/// Host width class governing responsive presentations (`ModalOnCompact`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WidthClass {
    /// Phone / compact container: `ModalOnCompact` resolves to `Sheet`.
    #[default]
    Compact,
    /// Tablet / desktop regular container: `ModalOnCompact` resolves to `Push`.
    Regular,
}

/// One projected live visit emitted by [`project_stacks`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedVisit {
    /// Visit identity.
    pub visit_id: u64,
    /// One-based declared route index (0 when unmatched).
    pub route: u32,
    /// One-based selected tab index for visits on the selected tab's stack; 0 for inactive tabs.
    pub presented_stack: u32,
    /// Zero-based position within its presented group (base stack or modal stack).
    pub order: u32,
    /// `None` for the base stack; `Some(modal_root_visit_id)` for a modal root and its pushed descendants.
    pub modal_group: Option<u64>,
    /// Presentation of this visit row (`Push` for ordinary descendants even inside a modal group).
    pub presentation: StackPresentation,
    /// True only for the single topmost visit of the selected tab.
    pub is_top: bool,
    /// True for any visit covered by a later visit on the same stack, beneath a modal, or on an inactive tab.
    pub inert: bool,
}

/// Fold the router's live tab stacks into O(V + R) projected rows without reordering session visits.
///
/// `presentations` maps each declared route index in `table.routes` to its [`StackPresentation`]
/// (defaulting to [`StackPresentation::Push`] when shorter than `table.routes`).
/// Resolves [`StackPresentation::ModalOnCompact`] using [`WidthClass::Compact`].
pub fn project_stacks(
    table: &Table,
    router: &Router,
    presentations: &[StackPresentation],
) -> Vec<ProjectedVisit> {
    project_stacks_for_width(table, router, presentations, WidthClass::Compact)
}

/// Fold the router's live tab stacks for an explicit [`WidthClass`] (`LLP 1212` D1/D3).
pub fn project_stacks_for_width(
    table: &Table,
    router: &Router,
    presentations: &[StackPresentation],
    width_class: WidthClass,
) -> Vec<ProjectedVisit> {
    let mut route_indices: alloc::collections::BTreeMap<&str, usize> =
        alloc::collections::BTreeMap::new();
    let mut selected_tab_index: u32 = 0;
    for (i, r) in table.routes.iter().enumerate() {
        route_indices.insert(r.name.as_str(), i);
        if r.tab && r.name == router.tab {
            selected_tab_index = i as u32 + 1;
        }
    }
    let total: usize = router.tabs.iter().map(|t| t.stack.len()).sum();
    let mut out = Vec::with_capacity(total);
    for tab in &router.tabs {
        let active = tab.name == router.tab;
        let tab_presented = if active { selected_tab_index } else { 0 };
        let last_idx = tab.stack.len().saturating_sub(1);
        let mut current_modal_group: Option<u64> = None;
        let mut group_order: u32 = 0;
        for (idx, visit) in tab.stack.iter().enumerate() {
            let route_idx = route_indices.get(visit.name.as_str()).copied();
            let route = route_idx.map_or(0, |i| i as u32 + 1);
            let raw_presentation = route_idx
                .and_then(|i| presentations.get(i).copied())
                .unwrap_or(StackPresentation::Push);
            let presentation = match (raw_presentation, width_class) {
                (StackPresentation::ModalOnCompact, WidthClass::Compact) => {
                    StackPresentation::Sheet
                }
                (StackPresentation::ModalOnCompact, WidthClass::Regular) => StackPresentation::Push,
                (p, _) => p,
            };
            if matches!(
                presentation,
                StackPresentation::Sheet | StackPresentation::FullScreen
            ) {
                current_modal_group = Some(visit.id);
                group_order = 0;
            }
            let is_top = active && idx == last_idx;
            out.push(ProjectedVisit {
                visit_id: visit.id,
                route,
                presented_stack: tab_presented,
                order: if active { group_order } else { 0 },
                modal_group: current_modal_group,
                presentation,
                is_top,
                inert: !is_top,
            });
            group_order += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{push, replace_entity, reset, Route};

    fn sample_table() -> Table {
        Table {
            routes: vec![
                Route {
                    name: "notes".into(),
                    pattern: "/".into(),
                    parent: None,
                    tab: true,
                    notfound: false,
                },
                Route {
                    name: "note".into(),
                    pattern: "/notes/:id".into(),
                    parent: Some(0),
                    tab: false,
                    notfound: false,
                },
                Route {
                    name: "newNote".into(),
                    pattern: "/compose".into(),
                    parent: Some(0),
                    tab: false,
                    notfound: false,
                },
                Route {
                    name: "settings".into(),
                    pattern: "/settings".into(),
                    parent: None,
                    tab: true,
                    notfound: false,
                },
            ],
        }
    }

    #[test]
    fn seeded_reset_clears_all_stacks_and_never_reuses_ids() {
        let t = sample_table();
        let (r, err) = Router::launch(&t, "/notes/1");
        assert!(err.is_none());
        let before_next = r.next;
        let old_ids: Vec<u64> = r
            .tabs
            .iter()
            .flat_map(|tab| tab.stack.iter().map(|e| e.id))
            .collect();

        // Refused reset leaves router completely unchanged.
        let (unchanged, refused) = reset(&t, r.clone(), "/unknown");
        assert!(refused.is_some());
        assert_eq!(unchanged, r);

        // Valid reset clears stacks and mints strictly fresh ids above before_next.
        let (fresh, err) = reset(&t, r, "/settings");
        assert!(err.is_none());
        assert_eq!(fresh.tab, "settings");
        assert!(fresh.next > before_next);
        for tab in &fresh.tabs {
            assert_eq!(tab.stack.len(), 1);
            for entry in &tab.stack {
                assert!(entry.id >= before_next);
                assert!(!old_ids.contains(&entry.id));
            }
        }
    }

    #[test]
    fn seeded_replace_entity_mints_on_entity_change_and_keeps_on_query_fragment() {
        let t = sample_table();
        let (r, _) = Router::launch(&t, "/notes/1?edit=false");
        let id1 = crate::top(&r).unwrap().id;
        let depth1 = crate::depth(&r);

        // Ordinary query-only and fragment-only changes keep VisitId.
        let (r_q, err) = replace_entity(&t, r.clone(), "/notes/1?edit=true#body", &[]);
        assert!(err.is_none());
        assert_eq!(crate::depth(&r_q), depth1);
        assert_eq!(crate::top(&r_q).unwrap().id, id1);
        assert_eq!(crate::top(&r_q).unwrap().fragment, "body");

        // Identity-marked query change mints a new VisitId at the same depth.
        let (r_idq, err) = replace_entity(&t, r_q.clone(), "/notes/1?edit=false", &["edit"]);
        assert!(err.is_none());
        assert_eq!(crate::depth(&r_idq), depth1);
        assert_ne!(crate::top(&r_idq).unwrap().id, id1);

        // Cross-entity path param change (/notes/1 -> /notes/2) mints a fresh VisitId.
        let id_before = crate::top(&r_idq).unwrap().id;
        let (r_other, err) = replace_entity(&t, r_idq, "/notes/2", &[]);
        assert!(err.is_none());
        assert_eq!(crate::depth(&r_other), depth1);
        assert!(crate::top(&r_other).unwrap().id > id_before);

        // Rooted launch at depth 1 (/notes/1) allows replacing to /notes/2 (same root route)
        // with a new VisitId, and refuses replacing to a different route (/compose).
        let (rooted, err) = Router::launch_rooted(&t, "/notes/1");
        assert!(err.is_none());
        let rooted_id = crate::top(&rooted).unwrap().id;
        let (rooted_2, err) = replace_entity(&t, rooted.clone(), "/notes/2", &[]);
        assert!(err.is_none());
        assert_eq!(crate::depth(&rooted_2), 1);
        assert_ne!(crate::top(&rooted_2).unwrap().id, rooted_id);
        let (_, refused) = replace_entity(&t, rooted, "/compose", &[]);
        assert!(refused.is_some());
    }

    #[test]
    fn seeded_project_stacks_splits_modal_groups_and_preserves_session_order() {
        let t = sample_table();
        let presentations = [
            StackPresentation::Push,
            StackPresentation::Push,
            StackPresentation::Sheet,
            StackPresentation::Push,
        ];
        let (r, _) = Router::launch(&t, "/notes/1");
        let (r, _) = push(&t, r, "/compose");
        let (r, _) = push(&t, r, "/notes/2");
        let rows = project_stacks(&t, &r, &presentations);

        // Notes tab has 4 visits (notes -> note(1) -> [sheet newNote -> note(2)]), Settings has 1.
        assert_eq!(rows.len(), 5);
        // Base stack: notes (order 0, None), note(1) (order 1, None).
        assert_eq!(
            (rows[0].modal_group, rows[0].order, rows[0].inert),
            (None, 0, true)
        );
        assert_eq!(
            (rows[1].modal_group, rows[1].order, rows[1].inert),
            (None, 1, true)
        );
        // Modal stack: newNote starts group = Some(its own visit_id) (order 0); note(2) inherits it (order 1, top).
        let modal_id = rows[2].visit_id;
        assert_eq!(rows[2].presentation, StackPresentation::Sheet);
        assert_eq!(
            (rows[2].modal_group, rows[2].order, rows[2].inert),
            (Some(modal_id), 0, true)
        );
        assert_eq!(rows[3].presentation, StackPresentation::Push);
        assert_eq!(
            (
                rows[3].modal_group,
                rows[3].order,
                rows[3].is_top,
                rows[3].inert
            ),
            (Some(modal_id), 1, true, false)
        );
        // Inactive tab visit has presented_stack == 0 and inert == true.
        assert_eq!((rows[4].presented_stack, rows[4].inert), (0, true));

        // Rooted sheet with visit_id == 0 must NOT collide with base stack (`None`).
        let (rooted_sheet, err) = Router::launch_rooted(&t, "/compose");
        assert!(err.is_none());
        assert_eq!(crate::top(&rooted_sheet).unwrap().id, 0);
        let sheet_rows = project_stacks(&t, &rooted_sheet, &presentations);
        assert_eq!(sheet_rows.len(), 1);
        assert_eq!(sheet_rows[0].visit_id, 0);
        assert_eq!(sheet_rows[0].modal_group, Some(0));
        assert_eq!(sheet_rows[0].presentation, StackPresentation::Sheet);
        assert!(sheet_rows[0].is_top);
    }

    #[test]
    fn modal_on_compact_resolves_by_width_class() {
        let t = sample_table();
        let (r, err) = Router::launch(&t, "/");
        assert!(err.is_none());
        let (r, err) = push(&t, r, "/compose");
        assert!(err.is_none());
        let presentations = [
            StackPresentation::Push,
            StackPresentation::Push,
            StackPresentation::ModalOnCompact,
            StackPresentation::Push,
        ];
        let compact = project_stacks_for_width(&t, &r, &presentations, WidthClass::Compact);
        assert_eq!(compact[1].presentation, StackPresentation::Sheet);
        assert_eq!(compact[1].modal_group, Some(compact[1].visit_id));
        assert_eq!(compact[1].order, 0);

        let regular = project_stacks_for_width(&t, &r, &presentations, WidthClass::Regular);
        assert_eq!(regular[1].presentation, StackPresentation::Push);
        assert_eq!(regular[1].modal_group, None);
        assert_eq!(regular[1].order, 1);
    }

    #[test]
    fn context_query_seats_cold_open_on_context_tab() {
        let t = sample_table();
        // Default tab for `note` is `notes`. Opening with `_context=/settings` seats
        // `settings` underneath `note` on the `settings` tab!
        let (r, err) = Router::launch(&t, "/notes/42?_context=%2Fsettings");
        assert!(err.is_none(), "{err:?}");
        assert_eq!(r.tab, "settings");
        let s = crate::stack(&r);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].name, "settings");
        assert_eq!(s[0].url, "/settings");
        assert_eq!(s[1].name, "note");
        assert_eq!(s[1].url, "/notes/42?_context=%2Fsettings");
    }

    #[test]
    fn dismiss_group_pops_entire_modal_stack_atomically() {
        let t = sample_table();
        let presentations = [
            StackPresentation::Push,
            StackPresentation::Push,
            StackPresentation::Sheet,
            StackPresentation::Push,
        ];
        let (r, _) = Router::launch(&t, "/");
        let (r, _) = push(&t, r, "/notes/1");
        let (r, _) = push(&t, r, "/compose");
        let modal_root = crate::top(&r).unwrap().id;
        let (r, _) = push(&t, r, "/notes/2");
        assert_eq!(crate::stack(&r).len(), 4);

        // Single back pops only the top pushed child inside the sheet (group still exists).
        let (after_back, err) = crate::back(&t, r.clone());
        assert!(err.is_none());
        assert_eq!(crate::stack(&after_back).len(), 3);
        assert_eq!(crate::top(&after_back).unwrap().id, modal_root);

        // Atomic dismiss_group pops BOTH the modal root and its pushed child in one step.
        let (after_dismiss, err) = crate::dismiss_group(&t, r.clone(), modal_root);
        assert!(err.is_none(), "{err:?}");
        assert_eq!(crate::stack(&after_dismiss).len(), 2);
        assert_eq!(crate::top(&after_dismiss).unwrap().url, "/notes/1");

        // Presentation-aware dismiss finds the modal root automatically.
        let (after_auto, err) = crate::dismiss(&t, r, &presentations, WidthClass::Compact);
        assert!(err.is_none(), "{err:?}");
        assert_eq!(crate::stack(&after_auto).len(), 2);
        assert_eq!(crate::top(&after_auto).unwrap().url, "/notes/1");
    }
}
