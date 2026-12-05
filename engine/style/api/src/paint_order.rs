//! Paint-order stacking rules shared across hosts (LLP 1083.000; LLP 1210.000 D1).
//!
//! Pure `#![no_std]` + `alloc` definitions of sibling rank, stacking potentials,
//! isolation decisions, and native button stacking policy.

use alloc::vec::Vec;

/// Authored `z-index` is clamped to this. The values above it are reserved
/// for the host.
pub const Z_MAX: i32 = i32::MAX - 2;

/// A node's paint facts of its own (LLP 1083.000 §2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Own {
    /// Its used `position` is not `static`; a root counts.
    pub positioned: bool,
    /// A stacking context by its own values or by host policy (D2, D3).
    pub stacks: bool,
    /// Its applicable `z-index`: authored, on a positioned box or a flex or
    /// grid item, clamped to ±[`Z_MAX`].
    pub z: Option<i32>,
    /// It stacks only by host policy, motion or structure (D2, D3), not by
    /// CSS it carries: the web writes `isolation: isolate` for it.
    pub policy: bool,
    /// Outside the box tree's painting (an element inside an `svg`, a
    /// head, a top-layer dialog or popover): no rank, no isolation, nothing
    /// escapes it into its parent.
    pub outside: bool,
}

impl Own {
    /// It paints at level 0 when it is not in flow: positioned with no
    /// non-zero `z`, or stacking with `z` 0 or none.
    pub fn level0(&self) -> bool {
        let nonzero = matches!(self.z, Some(z) if z != 0);
        (self.positioned || self.stacks) && !nonzero
    }

    fn traps(&self, isolated: bool) -> bool {
        self.stacks || isolated
    }
}

/// What a node lets escape into its parent's painting (LLP 1083.000 §2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Potentials {
    /// A non-zero `z-index` that nothing between traps.
    pub z: bool,
    /// Something at level 0 that nothing between traps, not under a
    /// positioned box within the node.
    pub level0: bool,
}

/// One child's record, once its parent's list is decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Child {
    /// Its own facts.
    pub own: Own,
    /// Whether its parent's list isolates it.
    pub isolated: bool,
    /// What its own children let escape into it.
    pub potentials: Potentials,
}

/// What `child` contributes to its parent's potentials.
pub fn contribution(child: &Child) -> Potentials {
    let Child {
        own,
        isolated,
        potentials,
    } = *child;
    if own.outside {
        return Potentials::default();
    }
    let open = !own.traps(isolated);
    Potentials {
        z: matches!(own.z, Some(z) if z != 0) || (open && potentials.z),
        // An isolated box is a stacking context at level 0 itself.
        level0: own.level0() || isolated || (open && !own.positioned && potentials.level0),
    }
}

/// A node's potentials: the OR of its children's contributions.
pub fn potentials(children: &[Child]) -> Potentials {
    children
        .iter()
        .map(contribution)
        .fold(Potentials::default(), |a, c| Potentials {
            z: a.z || c.z,
            level0: a.level0 || c.level0,
        })
}

/// Which of a parent's children the web isolates, left to right (LLP 1083.000 §2.3).
pub fn decide(children: &[(Own, Potentials)]) -> Vec<bool> {
    let mut out = Vec::with_capacity(children.len());
    let (mut layered, mut leaked) = (false, false);
    for &(own, pot) in children {
        if own.outside {
            out.push(false);
            continue;
        }
        let free = !own.stacks;
        let stat = !own.positioned;
        let isolated =
            free && (pot.z || (stat && pot.level0 && (layered || leaked)) || (stat && leaked));
        let leaks = stat && free && !isolated && pot.level0;
        layered |= own.positioned || own.stacks || isolated || leaks;
        leaked |= leaks;
        out.push(isolated);
    }
    out
}

/// A child's place among its siblings (LLP 1083.000 §2.4), as an integer twice the rank:
/// a non-zero `z` is `2z`, rank ½ is 1, in flow is 0.
pub fn rank(own: &Own, isolated: bool) -> i64 {
    match own.z {
        Some(z) if z != 0 => 2 * i64::from(z),
        _ if own.outside => 0,
        _ if own.positioned || own.stacks || isolated => 1,
        _ => 0,
    }
}

/// One node's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Placed {
    /// The web isolates it.
    pub isolated: bool,
    /// Twice its rank among its siblings ([`rank`]).
    pub rank: i64,
    /// It stacks only by policy ([`Own::policy`]).
    pub policy: bool,
}

/// Whether the platform button paints a stacking context for its look and state.
pub fn button_policy(style: &str, disabled: bool) -> bool {
    style.ends_with("glass") || disabled && !matches!(style, "bordered" | "gray")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_and_button_policy_match_rules() {
        let mut own = Own::default();
        assert_eq!(rank(&own, false), 0);
        assert_eq!(rank(&own, true), 1);
        own.positioned = true;
        assert_eq!(rank(&own, false), 1);
        own.z = Some(-2);
        assert_eq!(rank(&own, false), -4);
        own.z = None;
        own.outside = true;
        assert_eq!(rank(&own, true), 0);

        assert!(button_policy("glass", false));
        assert!(button_policy("bordered-glass", false));
        assert!(button_policy("plain", true));
        assert!(!button_policy("bordered", true));
        assert!(!button_policy("gray", true));
        assert!(!button_policy("plain", false));
    }
}
