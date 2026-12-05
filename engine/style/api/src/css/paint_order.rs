//! Pure paint-order rules shared across every host (LLP 1083.000).

use super::clip::ClipPath;
use super::gradient::BackgroundImage;
use super::node_facts::top_layer_position;
use super::StyleProps;
use crate::{Display, Isolation, MixBlendMode, PositionType, StyleId};
use exact_scene_schema::dom::PropList;
use exact_scene_schema::{NodeType, PropId};

/// Authored `z-index` is clamped to this. Values above it are reserved for the host.
pub const Z_MAX: i32 = i32::MAX - 2;

/// A node's paint facts of its own (§2.1).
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

/// What a node lets escape into its parent's painting (§2.2).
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

/// Which of a parent's children the web isolates, left to right (§2.3).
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

/// A child's place among its siblings (§2.4), as an integer twice the rank.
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

fn stacking_property(p: exact_motion::Property) -> bool {
    use exact_motion::Property as P;
    matches!(
        p,
        P::Translate | P::Scale | P::Rotate | P::Opacity | P::Layout
    )
}

fn motion_stacks(s: &StyleProps) -> bool {
    let m = &s.mask;
    let transition = s.transition.0.iter().any(|t| {
        use exact_motion::TransitionProperty as T;
        match t.property {
            T::All => true,
            T::Property(p) => stacking_property(p),
            T::BorderColor => false,
        }
    });
    let animation = s.animation.0.iter().any(|a| {
        a.keyframes
            .0
            .iter()
            .any(|k| k.values.iter().any(|(p, _)| stacking_property(*p)))
    });
    (m.has(StyleId::Transition) && transition)
        || (m.has(StyleId::Animation) && animation)
        || m.has(StyleId::LayoutTransition)
        || m.has(StyleId::ExitAnimation)
}

/// What [`own_from`] reads of one node: its rows, props and type, and three
/// surrounding facts.
#[derive(Clone, Copy)]
pub struct Facts<'a> {
    /// Its style rows.
    pub style: &'a StyleProps,
    /// Its props.
    pub props: &'a PropList,
    /// Its node type.
    pub kind: NodeType,
    /// It is a root.
    pub root: bool,
    /// Its parent's `display`, when it has a parent.
    pub parent_display: Option<Display>,
    /// A sibling is a text-flow exclusion.
    pub beside_exclusion: bool,
    /// A child has a `-exact-layout-transition` row.
    pub holds_layout_transition: bool,
}

/// Whether the platform button paints a stacking context for its look and state.
pub fn button_policy(style: &str, disabled: bool) -> bool {
    style.ends_with("glass") || disabled && !matches!(style, "bordered" | "gray")
}

/// A node's own facts from its rows, props and structure (§2.1, D2, D3).
pub fn own_from(f: Facts<'_>) -> Own {
    let s = f.style;
    let m = &s.mask;
    let props = f.props;
    let kind = f.kind;
    let outside = kind.is_svg_element()
        || kind.is_metadata()
        || props.str(PropId::SemanticTag) == Some("dialog")
        || props.str(PropId::Popover).is_some();
    let position = top_layer_position(s, props);
    let positioned = position != PositionType::Static || f.root;
    let item = matches!(f.parent_display, Some(Display::Flex | Display::Grid));
    let z = (m.has(StyleId::ZIndex) && (positioned || item))
        .then_some(s.z_index)
        .flatten()
        .map(|z| z.clamp(-Z_MAX, Z_MAX));
    let authored = (m.has(StyleId::Opacity) && s.opacity < 1.0)
        || m.has(StyleId::Translate)
        || m.has(StyleId::Scale)
        || m.has(StyleId::Rotate)
        || (m.has(StyleId::Transform) && !s.transform.0.is_empty())
        || (m.has(StyleId::PressScale) && s.press_scale != 1.0)
        || (m.has(StyleId::Filter) && !s.filter.is_none())
        || (m.has(StyleId::BackdropFilter) && !s.backdrop_filter.is_none())
        || (m.has(StyleId::ClipPath) && s.rare.clip_path != ClipPath::default())
        || (m.has(StyleId::MaskImage) && s.rare.mask_image != BackgroundImage::default())
        || (m.has(StyleId::Perspective) && s.perspective > 0.0)
        || s.mix_blend_mode != MixBlendMode::Normal
        || s.isolation == Isolation::Isolate
        || position == PositionType::Sticky
        || z.is_some();
    let button = kind == NodeType::Control && props.str(PropId::Type) == Some("button");
    let style = props.str(PropId::ButtonStyle).unwrap_or("bordered");
    let host = kind == NodeType::Canvas
        || (kind == NodeType::Image
            && (m.has(StyleId::TintColor)
                || props
                    .str(PropId::ImageSource)
                    .is_some_and(|s| s.starts_with("symbol:"))))
        || (button && button_policy(style, props.bool(PropId::Disabled) == Some(true)))
        || props.str(PropId::BackgroundMaterial).is_some()
        || props.str(PropId::NavigationPresentation) == Some("modal")
        || f.root;
    let flowing = kind == NodeType::Text && f.beside_exclusion;
    let policy = host || motion_stacks(s) || flowing || f.holds_layout_transition;
    Own {
        positioned,
        stacks: authored || policy,
        policy: policy && !authored,
        z,
        outside,
    }
}
