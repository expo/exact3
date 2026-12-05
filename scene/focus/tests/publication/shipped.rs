//! Shipped kernel queries, with their original bodies (LLP 1177.024).

use super::dom_focus::{DomFocusExt, RoleStep, RoleStop};
use exact_engine_api::host_seams::web_runtime::WebDom as Kernel;
use exact_scene::dom::SceneDom;
use exact_scene_schema::controls::ControlKind;
use exact_scene_schema::dom::ViewId;
use exact_scene_schema::{NodeType, PropId, RoleAxis, RoleKeys, ROLE_KEYS};
use exact_style_api::{Direction, Display, StyleId, Visibility};
use std::ops::Deref;

pub(super) struct Shipped<'a>(pub &'a Kernel);

impl Deref for Shipped<'_> {
    type Target = Kernel;

    fn deref(&self) -> &Kernel {
        self.0
    }
}

#[rustfmt::skip]
impl Shipped<'_> {
    /// A radio's group, HTML's radio button group: every attached radio of
    /// its non-empty `name`, in tree order, itself included; itself alone
    /// when its name is empty or it is not attached. Empty for a node that
    /// is not a radio.
    pub fn radio_group(&self, view: ViewId) -> Vec<ViewId> {
        let Some(radio) = self.node(view) else {
            return Vec::new();
        };
        if ControlKind::of(radio.node_type, radio.props) != Some(ControlKind::Radio) {
            return Vec::new();
        }
        let name = radio.props.str(PropId::Name).unwrap_or("");
        if name.is_empty() {
            return vec![view];
        }
        let mut group = Vec::new();
        let mut stack: Vec<ViewId> = SceneDom::roots(self.0).into_iter().rev().collect();
        while let Some(id) = stack.pop() {
            let Some(node) = self.node(id) else { continue };
            if ControlKind::of(node.node_type, node.props) == Some(ControlKind::Radio)
                && node.props.str(PropId::Name) == Some(name)
            {
                group.push(id);
            }
            stack.extend(node.children().into_iter().rev());
        }
        if !group.contains(&view) {
            return vec![view];
        }
        group
    }

    /// The radio an arrow key moves the check to from `view` (HTML: the
    /// next or previous enabled radio of its group, wrapping): `None` when
    /// no other enabled radio is in its group.
    pub fn radio_step(&self, view: ViewId, forward: bool) -> Option<ViewId> {
        let group = self.radio_group(view);
        let at = group.iter().position(|id| *id == view)?;
        let n = group.len();
        (1..n)
            .map(|i| {
                group[if forward {
                    (at + i) % n
                } else {
                    (at + n - i) % n
                }]
            })
            .find(|id| {
                self.node(*id)
                    .is_some_and(|r| r.props.bool(PropId::Disabled) != Some(true))
            })
    }

    fn role_member(&self, view: ViewId, row: &RoleKeys) -> bool {
        let Some(node) = self.node(view) else {
            return false;
        };
        // A native radio's role is the lowering's; its group is HTML's, by
        // `name` (`radio_group`), and its keys `radio_step`'s.
        if ControlKind::of(node.node_type, node.props) == Some(ControlKind::Radio) {
            return false;
        }
        let role = node.props.str(PropId::AccessibilityRole).unwrap_or("");
        // A member tag names the element the web makes of the node
        // (`host/web/src/element.rs`, `element`): a pressable or an inline
        // run with an `href` is an `a`; any other pressable, and a native
        // button, a `button`.
        let link = node.props.str(PropId::Href).is_some()
            && (node.node_type == NodeType::Pressable || node.is_inline_run());
        row.member_roles.iter().any(|member| {
            member
                .strip_suffix('*')
                .map_or(role == *member, |prefix| role.starts_with(prefix))
        }) || row.member_tags.iter().any(|tag| match *tag {
            "button" => {
                !link
                    && (node.node_type == NodeType::Pressable
                        && node
                            .props
                            .str(PropId::SemanticTag)
                            .is_none_or(|t| t == "button")
                        || ControlKind::of(node.node_type, node.props) == Some(ControlKind::Button))
            }
            "a[href]" => link,
            _ => false,
        })
    }

    pub(super) fn role_group(
        &self,
        view: ViewId,
        children: bool,
    ) -> Option<(ViewId, &'static RoleKeys)> {
        let member = self.node(view)?;
        let mut at = member.parent;
        if children {
            let parent = at.and_then(|id| self.node(id))?;
            return ROLE_KEYS
                .iter()
                .find(|r| {
                    !r.descendants
                        && parent.props.str(PropId::AccessibilityRole) == Some(r.role)
                        && self.role_member(view, r)
                })
                .map(|row| (parent.id, row));
        }
        if ROLE_KEYS
            .iter()
            .any(|r| r.descendants && member.props.str(PropId::AccessibilityRole) == Some(r.role))
        {
            return None;
        }
        while let Some(id) = at {
            let node = self.node(id)?;
            if let Some(row) = ROLE_KEYS.iter().find(|r| {
                r.descendants && node.props.str(PropId::AccessibilityRole) == Some(r.role)
            }) {
                return self.role_member(view, row).then_some((id, row));
            }
            at = node.parent;
        }
        None
    }

    pub(super) fn role_members(&self, group: ViewId, row: &RoleKeys) -> Vec<ViewId> {
        let Some(node) = self.node(group) else {
            return Vec::new();
        };
        let candidates = if row.descendants {
            self.preorder_where(&node.children(), |_, _| true)
        } else {
            node.children()
        };
        candidates
            .into_iter()
            .filter(|id| {
                self.role_group(*id, !row.descendants)
                    .is_some_and(|(owner, _)| owner == group)
            })
            .collect()
    }

    /// Eligibility from what the kernel holds (LLP 1166.000 D1); the host's
    /// "can focus" is applied to the orders below.
    pub(super) fn role_eligible(&self, view: ViewId) -> bool {
        let Some(node) = self.node(view) else {
            return false;
        };
        if node.props.bool(PropId::Disabled) == Some(true)
            || node.props.bool(PropId::AccessibilityDisabled) == Some(true)
            || node.computed_row(StyleId::Visibility, |s| s.visibility)
                != Visibility::Visible
        {
            return false;
        }
        let mut at = Some(view);
        while let Some(id) = at {
            let Some(node) = self.node(id) else {
                return false;
            };
            if node.style.display == Display::None
                || node.props.bool(PropId::Inert) == Some(true)
            {
                return false;
            }
            at = node.parent;
        }
        true
    }

    /// A painted group's key destination and whether to press it (LLP 1166.000 D2).
    /// `axis` overrides orientation for a host's sidebar. Direction is the group's
    /// computed CSS direction. `None` means the view or key is not the group's;
    /// a destination equal to `view` consumes the key without a press.
    pub fn role_step(
        &self,
        view: ViewId,
        key: &str,
        axis: Option<RoleAxis>,
        mut can_focus: impl FnMut(ViewId) -> bool,
    ) -> Option<(ViewId, bool)> {
        let step = self.role_step_order(view, key, axis)?;
        let to = step
            .order
            .into_iter()
            .find(|id| can_focus(*id))
            .unwrap_or(view);
        Some((to, step.press && to != view))
    }

    /// `role_step` for a host that applies its "can focus" itself: the
    /// eligible members the key moves to, in the order they are tried.
    pub fn role_step_order(
        &self,
        view: ViewId,
        key: &str,
        axis: Option<RoleAxis>,
    ) -> Option<RoleStep> {
        let (group, row, forward) = [true, false].into_iter().find_map(|children| {
            let (group, row) = self.role_group(view, children)?;
            let node = self.node(group)?;
            let vertical = row.orientation
                && node.props.str(PropId::AccessibilityOrientation) == Some("vertical");
            let axis = axis.unwrap_or(if vertical {
                RoleAxis::Vertical
            } else {
                row.axis
            });
            let rtl = node.computed_row(StyleId::Direction, |s| s.direction) == Direction::Rtl;
            let forward = match key {
                "ArrowDown" if axis != RoleAxis::Horizontal => Some(true),
                "ArrowUp" if axis != RoleAxis::Horizontal => Some(false),
                "ArrowRight" if axis != RoleAxis::Vertical => Some(!rtl),
                "ArrowLeft" if axis != RoleAxis::Vertical => Some(rtl),
                "Home" | "End" if row.ends => None,
                _ => return None,
            };
            Some((group, row, forward))
        })?;
        let members = self.role_members(group, row);
        let at = members.iter().position(|id| *id == view)?;
        let (before, after) = (&members[..at], &members[at + 1..]);
        // Past one end, around from the other when the row wraps.
        let around = |part: &[ViewId]| if row.wraps { part.to_vec() } else { Vec::new() };
        let order: Vec<ViewId> = match forward {
            Some(true) => after.iter().copied().chain(around(before)).collect(),
            Some(false) => before
                .iter()
                .rev()
                .copied()
                .chain(around(after).into_iter().rev())
                .collect(),
            // Home and End go to the first and last eligible member the host
            // can focus (D1), which only the host's predicate settles: every
            // member from that end, the focused one in its place. Reached
            // first, it is that end and the key moves nothing.
            None if key == "Home" => members,
            None => members.into_iter().rev().collect(),
        };
        Some(RoleStep {
            group,
            role: row.role,
            order: order
                .into_iter()
                .filter(|id| self.role_eligible(*id))
                .collect(),
            press: row.press && forward.is_some(),
        })
    }

    /// Whether a painted member is its group's one Tab stop (LLP 1166.000 D2).
    /// `None` leaves the Tab rule to the host: for a nonmember, and for a
    /// member of a group that sets no stop (a menu).
    /// A focused member suppresses the others even when it is ineligible or
    /// has an authored negative `tabindex`, which never becomes a stop.
    pub fn role_tab_stop(
        &self,
        view: ViewId,
        focused: Option<ViewId>,
        mut can_focus: impl FnMut(ViewId) -> bool,
    ) -> Option<bool> {
        let stop = self.role_tab_order(view, focused)?;
        let stop = if stop.held {
            stop.order.first().copied()
        } else {
            stop.order.into_iter().find(|id| can_focus(*id))
        };
        Some(stop == Some(view))
    }

    /// `role_tab_stop` for a host that applies its "can focus" itself:
    /// `view`'s group and the members that can be its stop, in the order
    /// they are tried.
    pub fn role_tab_order(&self, view: ViewId, focused: Option<ViewId>) -> Option<RoleStop> {
        let (group, row) = self
            .role_group(view, true)
            .or_else(|| self.role_group(view, false))?;
        let stop = |held, order| RoleStop {
            group,
            role: row.role,
            held,
            order,
        };
        // A row with no entry (a menu) sets no stop: its members keep the host's rule.
        let entry = row.tab_entry?;
        let allowed = |id| {
            self.node(id).is_some_and(|n| {
                n.props
                    .get(PropId::TabIndex)
                    .and_then(|v| v.as_int())
                    .is_none_or(|i| i >= 0)
            })
        };
        let all = self.role_members(group, row);
        if let Some(at) = focused.filter(|at| all.contains(at)) {
            return Some(stop(true, allowed(at).then_some(at).into_iter().collect()));
        }
        // The named member first, then the rest in tree order.
        let (named, rest): (Vec<_>, Vec<_>) = all
            .into_iter()
            .filter(|id| allowed(*id) && self.role_eligible(*id))
            .partition(|id| {
                self.node(*id)
                    .is_some_and(|n| n.props.bool(entry) == Some(true))
            });
        Some(stop(false, named.into_iter().chain(rest).collect()))
    }

    /// A radio's value, HTML's: its `value`, or `on` when it has none.
    pub fn radio_value(&self, view: ViewId) -> String {
        self.node(view)
            .and_then(|r| r.props.str(PropId::Value).map(str::to_owned))
            .unwrap_or_else(|| "on".into())
    }
}
