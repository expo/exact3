//! The selection over virtual windows: where it reads a window's rows, and the windows'
//! own pass, which reads candidate windows before the retained ones.
use super::*;
use crate::state::Windows;

/// Where the selection reads a window's rows.
#[derive(Clone, Copy)]
pub(super) enum WindowFacts<'a> {
    /// The windows' own pass: the candidate windows, then those retained.
    Pass {
        candidates: &'a CandidateFacts<'a>,
        windows: &'a Windows,
    },
    /// A whole render: each window as the render's hook leaves it, so a window the render
    /// kept is read from its retained rows and none of them renders.
    Hook(&'a (dyn Sole + 'a)),
}

pub(crate) type CandidateFacts<'a> = BTreeMap<&'a str, Vec<&'a Facts>>;

impl<'a> WindowFacts<'a> {
    pub(super) fn at(self, path: &str) -> Option<Vec<&'a Facts>> {
        match self {
            Self::Pass {
                candidates,
                windows,
            } => candidates
                .get(path)
                .cloned()
                .or_else(|| windows.row_panel_facts(path)),
            Self::Hook(hook) => Some(
                (hook.window_facts(path)?.into_iter())
                    .map(|facts| facts.downcast_ref().expect("window panel facts"))
                    .collect(),
            ),
        }
    }
}

/// A window a render that collects the selection's facts kept without rendering its rows:
/// the panels its rows leave waiting stand as the rows' render would have recorded them.
pub(crate) fn kept_window(program: &dyn Any, node: &str, rows: Vec<&Facts>) {
    let Some(tabbed) = program.downcast_ref::<Tabbed>() else {
        return;
    };
    let waiting: Vec<String> = (rows.into_iter())
        .flat_map(|facts| facts.waiting.iter().cloned())
        .collect();
    if let (Some(seen), false) = (tabbed.seen.borrow_mut().as_mut(), waiting.is_empty()) {
        let facts = Facts {
            nodes: Vec::new(),
            tops: Vec::new(),
            waiting,
        };
        seen.push((node.to_owned(), String::new(), facts));
    }
}

#[derive(Clone, Copy)]
pub(crate) struct WindowLink(pub(crate) SelectWindow);

#[derive(Clone, Copy)]
pub(crate) struct WindowSelection<'a> {
    pub program: &'a dyn Any,
    pub plan: &'a Plan,
    pub windows: &'a Windows,
    pub kept: Option<&'a dyn Any>,
    pub patch: Option<&'a dyn Any>,
    pub outer: Option<&'a Facts>,
}

/// The panel sites the selection opens, and the cells it read to choose them.
type SelectWindow = fn(
    WindowSelection<'_>,
    &mut dyn Scope,
    &CandidateFacts<'_>,
) -> Result<(Vec<String>, BTreeSet<usize>), Trap>;

/// Candidate windows replace their retained facts at each port. A waiting panel
/// can belong to a port that did not itself change.
pub(super) fn window_selection(
    at: WindowSelection<'_>,
    scope: &mut dyn Scope,
    candidates: &CandidateFacts<'_>,
) -> Result<(Vec<String>, BTreeSet<usize>), Trap> {
    let tabbed = crate::lists::cells::authored(at.program)
        .downcast_ref::<Tabbed>()
        .ok_or(Trap::Malformed { pc: 0 })?;
    let fresh = BTreeMap::new();
    let mut blocks = if let Some(rows) = candidates.get("") {
        Blocks {
            top: rows.clone(),
            ..Blocks::default()
        }
    } else if let Some(rows) = at.kept.and_then(|rows| rows.downcast_ref::<TabRows>()) {
        let patch = at.patch.and_then(|patch| patch.downcast_ref::<TabPatch>());
        match patch {
            Some(patch) => rows.blocks(
                patch.replacement_facts.as_ref().unwrap_or(&patch.facts),
                Some(patch.rows.as_ref()),
            ),
            None => rows.blocks(&fresh, None),
        }
    } else {
        Blocks {
            top: at
                .outer
                .or(at.windows.panels.as_ref())
                .into_iter()
                .collect(),
            ..Blocks::default()
        }
    };
    blocks.windows = Some(WindowFacts::Pass {
        candidates,
        windows: at.windows,
    });
    let (tree, read) = tabbed.tree(at.plan, scope, &blocks, &BTreeSet::new())?;
    Ok((tree.to_open(), read))
}
