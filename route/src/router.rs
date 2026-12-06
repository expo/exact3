//! The six verbs spend ids only when they make visits.
//!
//! @ref LLP 1038 §3 — Router, Reads, Verbs and Laws; LLP 1153 D5.
//!
//! Open builds the declaration's chain on its declared tab. Push and replace
//! stay on the selected tab, because a person opened from Search belongs to
//! the Search visit. Go compares canonical URLs and searches the selected
//! stack from the top, so repeated visits have an unambiguous pop target.
//! A location's fragment is never compared. Open's leaf, a push, a replace
//! and a `go` that stays at the top write the location's fragment on the
//! visit, so a location that differs from the top's only after `#` changes
//! that visit in place; a `go` that returns to a visit beneath or on
//! another tab writes a fragment only when the location has one, so a
//! location without one returns to the visit as it was, as Back does.

use crate::{
    canonical, fragment_of, table::LaunchIndex, CheckError, Destination, Entry, Match, Refusal,
    Router, Tab, Table,
};
use alloc::{borrow::ToOwned, format, string::String, vec, vec::Vec};
use core::ops::Deref;

#[cfg(debug_assertions)]
use alloc::sync::Arc;
#[cfg(debug_assertions)]
use core::sync::atomic::{AtomicUsize, Ordering};

/// Development observations of one publication's checked routing work.
#[cfg(debug_assertions)]
#[derive(Default)]
pub struct TableWork {
    checks: AtomicUsize,
    visits: AtomicUsize,
}

#[cfg(debug_assertions)]
impl TableWork {
    /// Table validation attempts and matching/index visits.
    pub fn counts(&self) -> (usize, usize) {
        (
            self.checks.load(Ordering::Relaxed),
            self.visits.load(Ordering::Relaxed),
        )
    }

    fn visit(&self) {
        self.visits.fetch_add(1, Ordering::Relaxed);
    }
}

/// A validated table that can launch independent sessions without rechecking.
pub struct CheckedTable {
    table: Table,
    index: Option<LaunchIndex>,
    #[cfg(debug_assertions)]
    work: Option<Arc<TableWork>>,
}

impl CheckedTable {
    /// Validate the table before sharing it with sessions.
    pub fn new(table: Table, indexed: bool) -> Result<Self, CheckError> {
        Self::with_work(
            table,
            indexed,
            #[cfg(debug_assertions)]
            None,
        )
    }

    /// Validate and count work against the owning publication's observer.
    #[cfg(debug_assertions)]
    pub fn observed(table: Table, indexed: bool, work: Arc<TableWork>) -> Result<Self, CheckError> {
        Self::with_work(table, indexed, Some(work))
    }

    fn with_work(
        table: Table,
        indexed: bool,
        #[cfg(debug_assertions)] work: Option<Arc<TableWork>>,
    ) -> Result<Self, CheckError> {
        #[cfg(debug_assertions)]
        if let Some(work) = &work {
            work.checks.fetch_add(1, Ordering::Relaxed);
        }
        table.check()?;
        let index = indexed.then(|| {
            #[cfg(debug_assertions)]
            if let Some(work) = &work {
                return LaunchIndex::new(&table, || work.visit());
            }
            LaunchIndex::new(&table, || {})
        });
        Ok(Self {
            table,
            index,
            #[cfg(debug_assertions)]
            work,
        })
    }

    /// Launch at the requested location, optionally retaining only its screen.
    pub fn launch(&self, location: &str, rooted: bool) -> (Router, Option<Refusal>) {
        #[cfg(debug_assertions)]
        if let Some(work) = &self.work {
            return self.launch_with(location, rooted, || work.visit());
        }
        self.launch_with(location, rooted, || {})
    }

    fn launch_with(
        &self,
        location: &str,
        rooted: bool,
        visit: impl FnMut(),
    ) -> (Router, Option<Refusal>) {
        let chain = self.chain_with(location, self.index.as_ref(), visit);
        if rooted {
            root_chain(Router::default(), location, chain, None)
        } else {
            open_chain(
                self,
                Router::default(),
                location,
                chain,
                false,
                self.index.as_ref(),
            )
        }
    }

    /// Resolve a checked location, including the fallback when declared.
    pub fn matches(&self, location: &str) -> Option<Match> {
        self.indexed_match(location, true)
    }

    /// Resolve an ordinary pattern only.
    pub fn matches_pattern(&self, location: &str) -> Option<Match> {
        self.indexed_match(location, false)
    }

    fn indexed_match(&self, location: &str, fallback: bool) -> Option<Match> {
        #[cfg(debug_assertions)]
        if let Some(work) = &self.work {
            return self.match_with(location, fallback, || work.visit());
        }
        self.match_with(location, fallback, || {})
    }

    fn match_with(&self, location: &str, fallback: bool, mut visit: impl FnMut()) -> Option<Match> {
        let url = canonical(location);
        let (row, params) = match &self.index {
            Some(index) => index.match_index(self, &url, fallback, visit),
            None if fallback => self.table.match_index_with(&url, &mut visit),
            None => self.table.match_pattern_index(&url, &mut visit),
        }?;
        Some(Match {
            name: self.routes[row].name.clone(),
            params,
        })
    }

    /// A declaration's row index by name.
    pub fn index_named(&self, name: &str) -> Option<usize> {
        match &self.index {
            Some(index) => {
                #[cfg(debug_assertions)]
                if let Some(work) = &self.work {
                    work.visit();
                }
                index.named(name)
            }
            None => self.routes.iter().position(|row| row.name == name),
        }
    }
}

impl Deref for CheckedTable {
    type Target = Table;

    fn deref(&self) -> &Table {
        &self.table
    }
}

impl Router {
    /// Seed every tab at its root, the location's own tab at the root visit
    /// of its chain, then open the launch location: a query on a root
    /// location changes no id. An unmatched launch returns the empty input
    /// and one refusal, just like open(empty).
    pub fn launch(table: &Table, location: &str) -> (Self, Option<Refusal>) {
        open(table, Self::default(), location)
    }

    /// A rooted launch: the location's screen alone, as [`root`] makes it.
    pub fn launch_rooted(table: &Table, location: &str) -> (Self, Option<Refusal>) {
        root(table, Self::default(), location)
    }
}

/// Make the location's screen the only visit: its declared tab selected
/// and holding that one visit, with no ancestors beneath it and no other
/// tab retained. Ids continue from `r`'s. A window opened at a route
/// launches this way, and a link that targets it elsewhere does this again
/// (LLP 1030.004 D2). Another tab is seeded at its root when it is first
/// selected or opened.
pub fn root(table: &Table, r: Router, location: &str) -> (Router, Option<Refusal>) {
    root_chain(r, location, table.chain(location), Some(table))
}

fn root_chain(
    r: Router,
    location: &str,
    chain: Vec<Destination>,
    check: Option<&Table>,
) -> (Router, Option<Refusal>) {
    let Some(leaf) = chain.last().cloned() else {
        return (r, Some(no_match(location)));
    };
    let result = (|| {
        if let Some(table) = check {
            table.check().map_err(|e| refusal(e.message))?;
        }
        let mut out = Router {
            tab: leaf.tab.clone(),
            tabs: Vec::new(),
            next: r.next,
        };
        let name = leaf.tab.clone();
        let mut entry = mint(&mut out.next, leaf)?;
        entry.fragment = fragment_of(location);
        out.tabs.push(Tab {
            name,
            stack: vec![entry],
        });
        Ok(out)
    })();
    commit(r, result)
}

/// The index of the retained tab `name`, seeding it at its root, in
/// declaration order, when it is a declared tab a rooted launch left out.
fn seated(table: &Table, r: &mut Router, name: &str) -> Result<usize, Refusal> {
    let unknown = || refusal(format!("unknown tab {name}"));
    if let Some(index) = r.tabs.iter().position(|t| t.name == name) {
        return r.tabs[index]
            .stack
            .is_empty()
            .then(unknown)
            .map_or(Ok(index), Err);
    }
    if r.tabs.is_empty() {
        return Err(unknown());
    }
    let order = table.tab_names();
    let rank = order.iter().position(|t| *t == name).ok_or_else(unknown)?;
    let route = table
        .routes
        .iter()
        .find(|route| route.name == name)
        .ok_or_else(unknown)?;
    let d = Destination {
        name: route.name.clone(),
        url: canonical(&route.pattern),
        tab: route.name.clone(),
        params: table.empty_params(),
    };
    let entry = mint(&mut r.next, d)?;
    let index = r
        .tabs
        .iter()
        .position(|t| {
            order
                .iter()
                .position(|o| *o == t.name)
                .is_some_and(|k| k > rank)
        })
        .unwrap_or(r.tabs.len());
    r.tabs.insert(
        index,
        Tab {
            name: name.to_owned(),
            stack: vec![entry],
        },
    );
    Ok(index)
}

/// The selected stack, root first. An empty/uninitialized value reads empty.
pub fn stack(r: &Router) -> &[Entry] {
    r.tabs
        .iter()
        .find(|t| t.name == r.tab)
        .map(|t| t.stack.as_slice())
        .unwrap_or(&[])
}

/// The selected visit, absent before launch.
pub fn top(r: &Router) -> Option<&Entry> {
    stack(r).last()
}

/// The number of visits on the selected stack.
pub fn depth(r: &Router) -> usize {
    stack(r).len()
}

/// A parameter's non-empty values over the selected stack, duplicates kept.
pub fn params<'a>(r: &'a Router, name: &str) -> Vec<&'a str> {
    stack(r)
        .iter()
        .filter_map(|entry| entry.params.get(name))
        .filter(|value| !value.is_empty())
        .map(String::as_str)
        .collect()
}

fn refusal(message: impl Into<String>) -> Refusal {
    Refusal {
        message: message.into(),
    }
}

fn no_match(location: &str) -> Refusal {
    refusal(format!("no route matches {}", canonical(location)))
}

fn selected(r: &Router) -> Result<usize, Refusal> {
    r.tabs
        .iter()
        .position(|t| t.name == r.tab && !t.stack.is_empty())
        .ok_or_else(|| refusal("router has no selected stack"))
}

fn mint(next: &mut u64, d: Destination) -> Result<Entry, Refusal> {
    let id = *next;
    // Values will also be JavaScript/plan numbers. Refuse before losing exact
    // integer identity; even the counter itself must cross that seam unchanged.
    if id >= (1u64 << 53) - 1 {
        return Err(refusal("router entry ids exhausted"));
    }
    *next += 1;
    Ok(Entry {
        id,
        name: d.name,
        url: d.url,
        tab: d.tab,
        params: d.params,
        fragment: String::new(),
    })
}

/// Select the declared tab (or `_context` tab) and replace its chain. Same URL at the
/// same position keeps its id (and, above the leaf, its fragment); every other visit is
/// fresh. The leaf takes the location's fragment. Other tabs are retained.
pub fn open(table: &Table, r: Router, location: &str) -> (Router, Option<Refusal>) {
    open_chain(table, r, location, table.chain(location), true, None)
}

fn open_chain(
    table: &Table,
    r: Router,
    location: &str,
    chain: Vec<Destination>,
    check: bool,
    launch: Option<&LaunchIndex>,
) -> (Router, Option<Refusal>) {
    let Some(target) = chain.first().map(|d| d.tab.clone()) else {
        return (r, Some(no_match(location)));
    };
    let leaf = chain.len() - 1;
    let result = (|| {
        let mut out = r.clone();
        if out.tabs.is_empty() {
            if check {
                table.check().map_err(|e| refusal(e.message))?;
            }
            let roots = launch.map_or_else(|| table.roots(), |_| Vec::new());
            for &root in launch.map_or(roots.as_slice(), |launch| &launch.roots) {
                let route = &table.routes[root];
                // The location's own tab is seeded at its chain's root visit,
                // so a launch at `/?q=a` spends the ids a launch at `/` does
                // and a document rendered at either is the other's.
                let d = match chain.first().filter(|d| d.name == route.name) {
                    Some(d) => d.clone(),
                    None => Destination {
                        name: route.name.clone(),
                        url: canonical(&route.pattern),
                        tab: route.name.clone(),
                        params: launch
                            .map_or_else(|| table.empty_params(), |launch| launch.params.clone()),
                    },
                };
                let entry = mint(&mut out.next, d)?;
                out.tabs.push(Tab {
                    name: route.name.clone(),
                    stack: vec![entry],
                });
            }
        }
        let index = seated(table, &mut out, &target)?;
        let mut entries = Vec::with_capacity(chain.len());
        for (position, d) in chain.into_iter().enumerate() {
            let mut entry = match out.tabs[index]
                .stack
                .get(position)
                .filter(|old| old.url == d.url)
            {
                Some(old) => Entry {
                    id: old.id,
                    name: d.name,
                    url: d.url,
                    tab: d.tab,
                    params: d.params,
                    fragment: old.fragment.clone(),
                },
                None => mint(&mut out.next, d)?,
            };
            if position == leaf {
                entry.fragment = fragment_of(location);
            }
            entries.push(entry);
        }
        out.tabs[index].stack = entries;
        out.tab = target;
        Ok(out)
    })();
    commit(r, result)
}

/// Append one fresh visit to the selected stack, regardless of its declared
/// tab, unless the location is already on top: then only its fragment
/// changes.
pub fn push(table: &Table, r: Router, location: &str) -> (Router, Option<Refusal>) {
    if r.tabs.is_empty() {
        return open(table, r, location);
    }
    let result = (|| {
        let d = destination(table, &r, location)?;
        let index = selected(&r)?;
        let fragment = fragment_of(location);
        // A push of the location already on top is no new visit: as HTML
        // replaces the entry for a same-URL navigation (LLP 1038), and
        // navigates within the document for a new fragment (LLP 1153 D5).
        if let Some(top) = r.tabs[index].stack.last().filter(|top| top.url == d.url) {
            if top.fragment == fragment {
                return Ok(r.clone());
            }
            let mut out = r.clone();
            if let Some(top) = out.tabs[index].stack.last_mut() {
                top.fragment = fragment;
            }
            return Ok(out);
        }
        let mut out = r.clone();
        let mut entry = mint(&mut out.next, d)?;
        entry.fragment = fragment;
        out.tabs[index].stack.push(entry);
        Ok(out)
    })();
    commit(r, result)
}

/// Rewrite the top visit at the same stack depth, minting a fresh visit id
/// when the route or any path parameter changes and keeping `old.id` on
/// ordinary query-only or fragment-only updates (LLP 1209 D1). At depth one
/// only a location matching the stack's own root route can replace it.
pub fn replace(table: &Table, r: Router, location: &str) -> (Router, Option<Refusal>) {
    replace_entity(table, r, location, &[])
}

/// Rewrite the top visit at the same stack depth, minting a fresh visit id
/// when the destination entity changes (route name, any path parameter, or any
/// declared identity query parameter) and keeping `old.id` on ordinary
/// query-only or fragment-only updates (LLP 1209 D1).
pub fn replace_entity(
    table: &Table,
    r: Router,
    location: &str,
    identity_queries: &[&str],
) -> (Router, Option<Refusal>) {
    if r.tabs.is_empty() {
        return open(table, r, location);
    }
    let result = (|| {
        let d = destination(table, &r, location)?;
        let index = selected(&r)?;
        if r.tabs[index].stack.len() == 1 && d.name != r.tabs[index].stack[0].name {
            return Err(refusal("replace cannot change the tab's root route"));
        }
        let mut out = r.clone();
        let old = out.tabs[index]
            .stack
            .last()
            .ok_or_else(|| refusal("router has no top"))?;
        let same_entity = same_entity(old, &d, identity_queries);
        let fragment = fragment_of(location);
        let replacement = if same_entity {
            Entry {
                id: old.id,
                name: d.name,
                url: d.url,
                tab: d.tab,
                params: d.params,
                fragment,
            }
        } else {
            let mut minted = mint(&mut out.next, d)?;
            minted.fragment = fragment;
            minted
        };
        if let Some(slot) = out.tabs[index].stack.last_mut() {
            *slot = replacement;
        }
        Ok(out)
    })();
    commit(r, result)
}

/// Atomically discard every retained tab stack and open `location` with fresh
/// visit ids continuing strictly above `r.next` (LLP 1172.007 step 3, LLP 1209 D1).
/// If `location` is refused, `r` is returned unchanged.
pub fn reset(table: &Table, r: Router, location: &str) -> (Router, Option<Refusal>) {
    let fresh = Router {
        tab: String::new(),
        tabs: Vec::new(),
        next: r.next,
    };
    let (out, refusal) = open(table, fresh, location);
    if refusal.is_some() {
        (r, refusal)
    } else {
        (out, None)
    }
}

/// Pop the selected stack. A root (or uninitialized value) is unchanged.
pub fn back(_table: &Table, mut r: Router) -> (Router, Option<Refusal>) {
    if let Ok(index) = selected(&r) {
        if r.tabs[index].stack.len() > 1 {
            r.tabs[index].stack.pop();
        }
    }
    (r, None)
}

/// Atomically dismiss a modal group starting at `modal_root_visit` on the selected stack,
/// popping `modal_root_visit` and every pushed descendant above it in one step (LLP 1212 D3).
/// If `modal_root_visit` is the tab root (`position == 0`) or absent from the selected stack,
/// returns `r` unchanged with a refusal.
pub fn dismiss_group(
    _table: &Table,
    mut r: Router,
    modal_root_visit: u64,
) -> (Router, Option<Refusal>) {
    let Ok(index) = selected(&r) else {
        return (r, Some(refusal("router has no selected tab")));
    };
    let stack = &mut r.tabs[index].stack;
    let Some(pos) = stack.iter().rposition(|e| e.id == modal_root_visit) else {
        return (
            r,
            Some(refusal("modal root visit not on the selected stack")),
        );
    };
    if pos == 0 {
        return (r, Some(refusal("cannot dismiss the tab root visit")));
    }
    stack.truncate(pos);
    (r, None)
}

/// Atomically dismiss the topmost modal presentation group on the selected stack according to
/// `presentations` and `width_class` (LLP 1212 D3). Falls back to [`back`] when no modal root
/// sits above the tab root.
pub fn dismiss(
    table: &Table,
    r: Router,
    presentations: &[crate::StackPresentation],
    width_class: crate::WidthClass,
) -> (Router, Option<Refusal>) {
    let Ok(index) = selected(&r) else {
        return (r, None);
    };
    let stack = &r.tabs[index].stack;
    let modal_root = stack
        .iter()
        .enumerate()
        .skip(1)
        .rev()
        .find_map(|(_, entry)| {
            let route_idx = table.routes.iter().position(|row| row.name == entry.name)?;
            let raw = presentations
                .get(route_idx)
                .copied()
                .unwrap_or(crate::StackPresentation::Push);
            let is_modal = matches!(
                (raw, width_class),
                (crate::StackPresentation::Sheet, _)
                    | (crate::StackPresentation::FullScreen, _)
                    | (
                        crate::StackPresentation::ModalOnCompact,
                        crate::WidthClass::Compact
                    )
            );
            is_modal.then_some(entry.id)
        });
    match modal_root {
        Some(root_visit) => dismiss_group(table, r, root_visit),
        None => back(table, r),
    }
}

/// Show a retained tab; reselecting the current tab pops it to its root position.
/// A declared tab a rooted launch left out is seeded at its root.
/// An unknown tab leaves the entire value unchanged and reports one refusal.
pub fn select(table: &Table, r: Router, name: &str) -> (Router, Option<Refusal>) {
    let mut out = r.clone();
    let index = match seated(table, &mut out, name) {
        Ok(index) => index,
        Err(refusal) => return (r, Some(refusal)),
    };
    let mut r = out;
    if r.tab == name {
        r.tabs[index].stack.truncate(1);
    }
    r.tab = name.to_owned();
    (r, None)
}

/// Stay at the top, pop to the nearest selected occurrence, select another
/// tab's top, or push — in that order, comparing canonical locations. The
/// top takes the location's fragment; a visit popped to or selected takes
/// it only when the location has one.
pub fn go(table: &Table, mut r: Router, location: &str) -> (Router, Option<Refusal>) {
    let url = canonical(location);
    if table.match_index(&url).is_none() {
        return (r, Some(no_match(location)));
    }
    let fragment = fragment_of(location);
    if let Some(position) = stack(&r).iter().rposition(|entry| entry.url == url) {
        if let Ok(index) = selected(&r) {
            let stack = &mut r.tabs[index].stack;
            if position + 1 == stack.len() || !fragment.is_empty() {
                stack[position].fragment = fragment;
            }
            stack.truncate(position + 1);
        }
        return (r, None);
    }
    if let Some(index) = r
        .tabs
        .iter()
        .position(|t| t.name != r.tab && t.stack.last().is_some_and(|e| e.url == url))
    {
        if let Some(top) = r.tabs[index]
            .stack
            .last_mut()
            .filter(|_| !fragment.is_empty())
        {
            top.fragment = fragment;
        }
        let name = r.tabs[index].name.clone();
        return select(table, r, &name);
    }
    push(table, r, location)
}

fn destination(table: &Table, r: &Router, location: &str) -> Result<Destination, Refusal> {
    let url = canonical(location);
    let (index, params) = table.match_index(&url).ok_or_else(|| no_match(location))?;
    Ok(Destination {
        name: table.routes[index].name.clone(),
        params,
        url,
        tab: r.tab.clone(),
    })
}

fn same_entity(old: &Entry, d: &Destination, identity_queries: &[&str]) -> bool {
    old.name == d.name
        && old.params == d.params
        && identity_queries.iter().all(|q| {
            exact_location::search_param_url(&old.url, q)
                == exact_location::search_param_url(&d.url, q)
        })
}

fn commit(input: Router, result: Result<Router, Refusal>) -> (Router, Option<Refusal>) {
    match result {
        Ok(out) => (out, None),
        Err(message) => (input, Some(message)),
    }
}
