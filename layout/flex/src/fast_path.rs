//! Admission for the single-pass stack (LLP 1186 §6a).
use crate::distribution::{factor, PhaseShares, Target, ONE};
use crate::geometry::*;
use crate::item::Item;
use exact_layout::*;

/// The node owning the computed declaration and its physical CSS property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FastPathExitReason {
    pub node: NodeKey,
    pub property: &'static str,
}

pub(crate) fn in_flow(s: &BoxStyle) -> bool {
    !matches!(s.position, Position::Absolute | Position::Fixed)
}

pub(crate) struct Children(Vec<(NodeKey, usize)>);
impl Children {
    pub fn new(node: NodeKey) -> Self {
        Self(vec![(node, 0)])
    }
    /// Advance over at most one tree edge, including display:contents ancestors.
    pub fn step(&mut self, tree: &dyn LayoutTree) -> Option<Option<NodeKey>> {
        let (parent, i) = self.0.last_mut()?;
        let Some(&child) = tree.children(*parent).get(*i) else {
            self.0.pop();
            return Some(None);
        };
        *i += 1;
        match tree.style(child).display {
            Display::None => Some(None),
            Display::Contents => {
                self.0.push((child, 0));
                Some(None)
            }
            _ => Some(Some(child)),
        }
    }
}

const SIZE: [&str; 2] = ["width", "height"];
const MIN: [&str; 2] = ["min-width", "min-height"];
const MAX: [&str; 2] = ["max-width", "max-height"];
const GAP: [&str; 2] = ["column-gap", "row-gap"];
const MARGIN: [&str; 4] = ["margin-top", "margin-right", "margin-bottom", "margin-left"];
const PADDING: [&str; 4] = [
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
];

fn indefinite(v: LengthValue, basis: Option<U>, calc: &CalcTable) -> bool {
    basis.is_none()
        && match v {
            LengthValue::Percent(_) => true,
            LengthValue::Calc(id) => calc.get(id).fraction != 0.,
            _ => false,
        }
}
fn percentages(
    s: &BoxStyle,
    basis: [Option<U>; 2],
    inline: Option<U>,
    calc: &CalcTable,
) -> Option<&'static str> {
    for (a, axis_basis) in basis.into_iter().enumerate() {
        let p = physical(a, s.writing);
        for (v, name) in [
            (s.size[a], SIZE[p]),
            (s.min_size[a], MIN[p]),
            (s.max_size[a], MAX[p]),
        ] {
            if indefinite(v, axis_basis, calc) {
                return Some(name);
            }
        }
    }
    for i in 0..4 {
        for (v, name) in [(s.margin[i], MARGIN[i]), (s.padding[i], PADDING[i])] {
            if indefinite(v, inline, calc) {
                return Some(name);
            }
        }
    }
    None
}
#[derive(Clone, Copy)]
pub(crate) struct Admission {
    pub exit: Option<FastPathExitReason>,
    pub grows: i128,
    parent: NodeKey,
    grow_node: Option<NodeKey>,
}
impl Admission {
    pub fn new(
        node: NodeKey,
        s: &BoxStyle,
        c: Container,
        space: &ConstraintSpace,
        calc: &CalcTable,
    ) -> Self {
        let property = if s.flex_wrap != FlexWrap::Nowrap {
            Some("flex-wrap")
        } else if s.align_content == AlignContent::Baseline {
            Some("align-content")
        } else {
            percentages(s, space.percent_basis, space.percent_basis[0], calc).or_else(|| {
                (0..2)
                    .find(|&a| indefinite(s.gap[a], c.basis()[a], calc))
                    .map(|a| GAP[a])
            })
        };
        Self {
            exit: property.map(|property| FastPathExitReason { node, property }),
            grows: 0,
            parent: node,
            grow_node: None,
        }
    }
    pub fn item(
        &mut self,
        node: NodeKey,
        parent: &BoxStyle,
        s: &BoxStyle,
        c: Container,
        calc: &CalcTable,
    ) -> Result<(), UnitDiagnostic> {
        self.grows += factor(s.flex_grow);
        if s.flex_grow > 0. {
            self.grow_node = Some(node);
        }
        if self.exit.is_some() {
            return Ok(());
        }
        let swapped = usize::from(vertical(s.writing) != vertical(c.writing));
        let a = c.main ^ swapped;
        let p = physical(a, s.writing);
        let basis = c.basis();
        let align_prop = if s.align_self == AlignSelf::Auto {
            "align-items"
        } else {
            "align-self"
        };
        let alignment = align(parent, s);
        let property = if s.order != 0 {
            Some("order")
        } else if alignment == AlignItems::Baseline {
            Some(align_prop)
        } else if let Some(i) = s.margin.iter().position(|v| *v == LengthValue::Auto) {
            Some(MARGIN[i])
        } else if s.aspect_ratio.is_some() {
            Some("aspect-ratio")
        } else if indefinite(s.flex_basis, basis[c.main], calc) {
            Some("flex-basis")
        } else if let Some(name) =
            percentages(s, [basis[swapped], basis[1 ^ swapped]], basis[0], calc)
        {
            Some(name)
        } else if resolve_length(s.max_size[a], basis[c.main], calc)?.is_some() {
            Some(MAX[p])
        } else if resolve_length(s.min_size[a], basis[c.main], calc)? != Some(ZERO) {
            Some(MIN[p])
        } else if matches!(alignment, AlignItems::Stretch | AlignItems::Normal)
            && s.size[1 - a] == LengthValue::Auto
            && !c.definite[1 - c.main]
        {
            Some(align_prop)
        } else {
            None
        };
        self.exit = property.map(|property| FastPathExitReason {
            node: if property == "align-items" {
                self.parent
            } else {
                node
            },
            property,
        });
        Ok(())
    }
    pub fn finish(self, node: NodeKey) -> Option<FastPathExitReason> {
        self.exit.or_else(|| {
            (0 < self.grows && self.grows < ONE).then_some(FastPathExitReason {
                node: self.grow_node.unwrap_or(node),
                property: "flex-grow",
            })
        })
    }
}

/// Post-base admission uses the same totals as the line's distribution.
#[derive(Default)]
pub(crate) struct Bases {
    pub growing_total: i128,
    pub grows: i128,
    pub shrink: Option<NodeKey>,
    floor: Option<(NodeKey, i128, i128)>,
}
impl Bases {
    pub fn add(&mut self, node: NodeKey, base: U, s: &BoxStyle) {
        let raw = base.raw();
        let grow = factor(s.flex_grow);
        self.growing_total += i128::from(if grow == 0 { raw.max(0) } else { raw });
        self.grows += grow;
        if s.flex_shrink > 0. {
            self.shrink.get_or_insert(node);
        }
        if raw < 0 && grow > 0 {
            let deficit = -i128::from(raw);
            if self.floor.is_none_or(|(_, d, w)| deficit * w > d * grow) {
                self.floor = Some((node, deficit, grow));
            }
        }
    }
    pub fn exit(&self, capacity: i64, hypothetical: i64) -> Option<FastPathExitReason> {
        if capacity < hypothetical {
            if let Some(node) = self.shrink {
                return Some(FastPathExitReason {
                    node,
                    property: "flex-shrink",
                });
            }
        }
        // A border-box basis smaller than padding has a negative inner base.
        // Even its rounded share must reach the zero content floor.
        if let Some((node, deficit, weight)) = self.floor {
            let free = i128::from(capacity) - self.growing_total;
            if free * weight < deficit * self.grows {
                return Some(FastPathExitReason {
                    node,
                    property: "flex-basis",
                });
            }
        }
        None
    }
}

pub(crate) struct Stack {
    index: usize,
    shares: PhaseShares,
}
impl Stack {
    pub fn new(capacity: i64, bases: &Bases, items: &[Target]) -> Self {
        let free = (i128::from(capacity) - bases.growing_total).max(0);
        Self {
            index: 0,
            shares: PhaseShares::new(free, 1, bases.grows, true, items),
        }
    }
    pub fn step(&mut self, items: &mut [Target]) -> bool {
        let t = &mut items[self.index];
        let share = self.shares.next(self.index, factor(t.css.grow));
        let raw = i128::from(t.css.base.raw()) + share;
        t.size = U::from_raw(raw.clamp(0, i32::MAX.into()) as i32);
        self.index += 1;
        self.index == items.len()
    }
}

/// Report style exclusions and post-base exits inferable without measuring a child.
/// Content-dependent bases are checked by the frame when the child answers.
pub fn diagnose_fast_path_exit(
    tree: &dyn LayoutTree,
    node: NodeKey,
    space: &ConstraintSpace,
) -> Result<Option<FastPathExitReason>, UnitDiagnostic> {
    let s = tree.style(node);
    let calc = tree.calc_table();
    let c = Container::new(s, space, calc)?;
    let mut admission = Admission::new(node, s, c, space, calc);
    let mut children = Children::new(node);
    let mut known = Some(Bases::default());
    let mut outer = LayoutSum::ZERO;
    let mut extras = 0;
    let mut count = 0;
    while let Some(child) = children.step(tree) {
        if let Some(key) = child {
            let item = tree.style(key);
            if in_flow(item) {
                admission.item(key, s, item, c, calc)?;
                if let Some(bases) = known.as_mut() {
                    let metrics = Item::new(key, s, item, c, calc)?;
                    if let Some(base) = metrics.base {
                        bases.add(key, base, item);
                        let gap = if count == 0 {
                            0
                        } else {
                            i64::from(c.gap[c.main].raw())
                        };
                        extras += gap
                            + metrics.margin_sum(c, c.main)
                            + i64::from(metrics.metrics.edges[metrics.axis].raw());
                        outer = outer.add_unit(base.max(ZERO));
                    } else {
                        known = None;
                    }
                }
                count += 1;
            }
        }
    }
    Ok(admission.finish(node).or_else(|| {
        let bases = known?;
        let mut natural = unit(extras + outer.raw());
        if let (0, Available::Definite(offer)) = (c.main, space.available[c.main]) {
            natural = natural.min((offer - c.metrics.edges[c.main]).max(ZERO));
        }
        let capacity = i64::from(c.used_inner(c.main, natural).raw()) - extras;
        bases.exit(capacity, outer.raw())
    }))
}
