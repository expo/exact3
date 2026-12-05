//! Focus projection of the kernel's settled controls (LLP 1177.024).

use super::{ControlKind, Kernel, NodeRef, PropId, StyleId, ViewId};
use crate::{Display, NodeType, PropValue, RoleAxis, RoleKeys, Visibility, ROLE_KEYS};

pub use exact_scene::dom::{FocusMembers, FocusPolicy};

fn role(node: &NodeRef<'_>) -> Option<&'static RoleKeys> {
    let role = node.props.str(PropId::AccessibilityRole)?;
    ROLE_KEYS.iter().find(|row| row.role == role)
}

fn toolbar(node: &NodeRef<'_>) -> bool {
    node.props.str(PropId::AccessibilityRole) == Some("toolbar")
}

impl NodeRef<'_> {
    /// The authored sequential rank, including zero and negative ranks.
    pub fn focus_rank(&self) -> Option<i64> {
        self.props.get(PropId::TabIndex).and_then(PropValue::as_int)
    }

    /// The underlying control eligibility before rank and visibility.
    pub fn focusable(&self) -> bool {
        self.props.bool(PropId::Focusable).unwrap_or_else(|| {
            matches!(self.node_type, NodeType::Pressable | NodeType::TextInput)
                || ControlKind::of(self.node_type, self.props).is_some_and(|kind| {
                    !matches!(kind, ControlKind::Progress | ControlKind::ProgressBar)
                })
        })
    }

    /// Whether this node is unshown by its effective visibility or display.
    pub fn focus_hidden(&self) -> bool {
        self.style.display == Display::None
            || self.computed_row(StyleId::Visibility, |s| s.visibility) != Visibility::Visible
    }

    /// Whether this node closes its structural subtree to focus.
    pub fn focus_inert(&self) -> bool {
        self.style.display == Display::None || self.props.bool(PropId::Inert) == Some(true)
    }

    /// The raw checked or selected preference. Entry additionally checks eligibility.
    pub fn focus_preferred(&self) -> bool {
        if ControlKind::of(self.node_type, self.props) == Some(ControlKind::Radio) {
            return self.props.bool(PropId::Checked) == Some(true);
        }
        let role = self.props.str(PropId::AccessibilityRole).unwrap_or("");
        ROLE_KEYS.iter().any(|row| {
            row.tab_entry
                .is_some_and(|entry| self.props.bool(entry) == Some(true))
                && row.member_roles.contains(&role)
        })
    }

    /// Keyboard policy of a role owner, if this node has one.
    pub fn focus_policy(&self) -> Option<FocusPolicy> {
        let vertical = self.props.str(PropId::AccessibilityOrientation) == Some("vertical");
        let container = self
            .props
            .str(PropId::AccessibilityActiveDescendant)
            .is_some_and(|id| !id.is_empty());
        if toolbar(self) {
            let axis = if vertical {
                RoleAxis::Vertical
            } else {
                RoleAxis::Horizontal
            };
            return Some(FocusPolicy {
                axis,
                wraps: false,
                ends: true,
                press: false,
                discoverable: true,
                fallback: false,
                container,
            });
        }
        let row = role(self)?;
        Some(FocusPolicy {
            axis: role_axis(self, row),
            wraps: row.wraps,
            ends: row.ends,
            press: row.press,
            discoverable: false,
            fallback: row.role == "menu",
            container,
        })
    }
}

pub(super) fn role_axis(node: &NodeRef<'_>, row: &RoleKeys) -> RoleAxis {
    if row.orientation && node.props.str(PropId::AccessibilityOrientation) == Some("vertical") {
        RoleAxis::Vertical
    } else {
        row.axis
    }
}

impl Kernel {
    /// The painted role owner in the focus projection. A direct control group
    /// owns a member before a containing descendant group.
    pub fn role_focus_owner(&self, view: ViewId) -> Option<ViewId> {
        let node = self.node(view)?;
        if ControlKind::of(node.node_type, node.props) == Some(ControlKind::Radio) {
            return None;
        }
        let role = self
            .role_group(view, true)
            .or_else(|| self.role_group(view, false));
        if let Some((owner, _)) = role.filter(|(_, row)| row.role != "menu") {
            return Some(owner);
        }
        if let Some(parent) = node.parent.and_then(|id| self.node(id)).filter(toolbar) {
            if node.focusable() || node.focus_policy().is_some() {
                return Some(parent.id);
            }
        }
        role.map(|(owner, _)| owner)
    }

    /// The menu that handles keys the nearest exclusive group leaves open.
    pub fn role_focus_fallback(&self, view: ViewId) -> Option<ViewId> {
        self.role_group(view, false)
            .filter(|(_, row)| row.role == "menu")
            .map(|(owner, _)| owner)
    }

    fn role_candidates(&self, owner: ViewId, descendants: bool) -> Vec<NodeRef<'_>> {
        let Some(node) = self.node(owner) else {
            return vec![];
        };
        let mut stack: Vec<_> = node.child_nodes().rev().collect();
        let mut candidates = Vec::new();
        while let Some(node) = stack.pop() {
            if descendants && !role(&node).is_some_and(|row| row.descendants) {
                stack.extend(node.child_nodes().rev());
            }
            candidates.push(node);
        }
        candidates
    }

    /// Members in kernel order and the eligible named entries of this owner.
    /// The observer is called once for each candidate examined.
    pub fn role_focus_members(
        &self,
        owner: ViewId,
        mut visit: impl FnMut(),
    ) -> Option<FocusMembers> {
        let node = self.node(owner)?;
        let policy = node.focus_policy()?;
        let row = role(&node);
        let candidates = self.role_candidates(owner, row.is_some_and(|row| row.descendants));
        let mut members = Vec::new();
        let mut preferred = Vec::new();
        let mut authored = None;
        let mut structural = false;
        for candidate in candidates {
            visit();
            let candidate_owner = if policy.fallback {
                self.role_focus_fallback(candidate.id)
            } else {
                self.role_focus_owner(candidate.id)
            };
            let included = candidate_owner == Some(owner);
            if included {
                members.push(candidate.id);
                if row
                    .and_then(|row| row.tab_entry)
                    .is_some_and(|entry| candidate.props.bool(entry) == Some(true))
                {
                    authored.get_or_insert(candidate.id);
                    if candidate.focus_rank().is_none_or(|rank| rank >= 0)
                        && self.role_eligible(candidate.id)
                    {
                        preferred.push(candidate.id);
                    }
                }
            } else if candidate.parent == Some(owner) {
                structural = true;
            }
        }
        Some(FocusMembers {
            owner,
            members,
            preferred,
            authored,
            policy,
            structural,
        })
    }

    /// Equivalent to `radio_group` when given the candidates from a name
    /// index. The kernel resolves attachment, identity and order.
    pub fn radio_group_from(
        &self,
        view: ViewId,
        candidates: impl IntoIterator<Item = ViewId>,
    ) -> Vec<ViewId> {
        let Some(name) = self
            .node(view)
            .and_then(|node| radio_name(&node).map(str::to_owned))
        else {
            return vec![];
        };
        if name.is_empty() {
            return vec![view];
        }
        let mut ordered: Vec<_> = candidates
            .into_iter()
            .filter_map(|id| {
                let node = self.node(id)?;
                (radio_name(&node) == Some(name.as_str())).then_some(())?;
                let mut at = node;
                let mut path = Vec::new();
                while let Some(parent) = at.parent {
                    path.push(self.arena().child_index(at.slot));
                    at = self.node(parent)?;
                }
                let root = self
                    .arena()
                    .roots()
                    .iter()
                    .position(|&slot| slot == at.slot)?;
                path.push(root);
                path.reverse();
                Some((path, id))
            })
            .collect();
        ordered.sort_unstable();
        ordered.dedup();
        let members: Vec<_> = ordered.into_iter().map(|(_, id)| id).collect();
        if members.contains(&view) {
            members
        } else {
            vec![view]
        }
    }

    /// The selected focus carrier and preferred sequential entries of a
    /// kernel radio group, with its native arrow policy.
    pub fn radio_focus_members(&self, members: Vec<ViewId>) -> Option<FocusMembers> {
        let &first = members.first().filter(|_| members.len() > 1)?;
        let reachable = |id| {
            let Some(mut at) = self.node(id) else {
                return false;
            };
            if at.focus_rank().is_some_and(|rank| rank < 0) {
                return false;
            }
            loop {
                if at.focus_inert() {
                    return false;
                }
                let Some(parent) = at.parent else { return true };
                let Some(node) = self.node(parent) else {
                    return false;
                };
                at = node;
            }
        };
        let owner = members
            .iter()
            .copied()
            .find(|&id| reachable(id))
            .unwrap_or(first);
        let preferred = members
            .iter()
            .copied()
            .filter(|&id| {
                self.node(id).is_some_and(|node| {
                    node.focus_preferred()
                        && node.focus_rank().is_none_or(|rank| rank >= 0)
                        && self.role_eligible(id)
                })
            })
            .collect();
        let policy = FocusPolicy {
            axis: RoleAxis::Both,
            wraps: true,
            ends: false,
            press: true,
            discoverable: false,
            fallback: false,
            container: false,
        };
        Some(FocusMembers {
            owner,
            members,
            preferred,
            authored: None,
            policy,
            structural: false,
        })
    }
}

pub(super) fn radio_name<'a>(node: &NodeRef<'a>) -> Option<&'a str> {
    (ControlKind::of(node.node_type, node.props) == Some(ControlKind::Radio))
        .then(|| node.props.str(PropId::Name).unwrap_or(""))
}

mod order;
pub use order::{FocusOrder, FocusQuery};

mod gaps;
pub use gaps::{resolve_focus_gaps, FocusGap, FocusHistory, FocusIdentity, FormerFocusTree};
