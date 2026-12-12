use crate::{
    document::{js_space, Document},
    model::{display_name, Case, LaidOut},
};
use exact_layout::*;
use regex::Regex;
use std::{collections::HashMap, rc::Rc, sync::LazyLock};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Metric {
    OffsetSize(usize),
    Offset(usize),
    Client(usize),
    Scroll,
    Bounds(usize),
    Total(usize),
    Display,
    Padding(usize),
    Margin(usize),
}

const ATTRIBUTES: [(&str, Metric); 21] = {
    use Metric::*;
    [
        ("data-expected-width", OffsetSize(0)),
        ("data-expected-height", OffsetSize(1)),
        ("data-offset-x", Offset(0)),
        ("data-offset-y", Offset(1)),
        ("data-expected-client-width", Client(0)),
        ("data-expected-client-height", Client(1)),
        ("data-expected-scroll-width", Scroll),
        ("data-expected-scroll-height", Scroll),
        ("data-expected-bounding-client-rect-width", Bounds(0)),
        ("data-expected-bounding-client-rect-height", Bounds(1)),
        ("data-total-x", Total(0)),
        ("data-total-y", Total(1)),
        ("data-expected-display", Display),
        ("data-expected-padding-top", Padding(0)),
        ("data-expected-padding-bottom", Padding(2)),
        ("data-expected-padding-left", Padding(3)),
        ("data-expected-padding-right", Padding(1)),
        ("data-expected-margin-top", Margin(0)),
        ("data-expected-margin-bottom", Margin(2)),
        ("data-expected-margin-left", Margin(3)),
        ("data-expected-margin-right", Margin(1)),
    ]
};

enum Expected {
    Number(f64),
    Text(String),
}
struct Assertion {
    attribute: &'static str,
    metric: Metric,
    value: Expected,
}

pub struct Checks {
    by_element: Vec<(usize, Vec<Assertion>)>,
}

/// Offsets cancel the line's translation only with a local offset parent.
/// Client sizes can depend on the pixel-snapped origin.
pub fn only_atomic_geometry(
    doc: &Document<'_>,
    body: usize,
    relative: impl Fn(usize) -> bool,
) -> bool {
    doc.checked.iter().flatten().all(|&i| {
        let node = &doc.elements[i];
        ATTRIBUTES.iter().all(|&(name, metric)| {
            !node.attrs.contains_key(name)
                || match metric {
                    Metric::OffsetSize(_) | Metric::Bounds(_) => i > body,
                    Metric::Offset(_) => node
                        .parent
                        .is_some_and(|p| doc.elements[p].parent == Some(body) && relative(p)),
                    _ => false,
                }
        })
    })
}

/// The DOM is in preorder and `leaf` has no element children. A client
/// dimension can depend on its snapped origin, unlike a border-box size.
pub fn only_later_sizes(doc: &Document<'_>, leaf: usize) -> bool {
    doc.elements.iter().enumerate().all(|(i, node)| {
        ATTRIBUTES.iter().all(|&(name, metric)| {
            (i > leaf && matches!(metric, Metric::OffsetSize(_) | Metric::Bounds(_)))
                || !node.attrs.contains_key(name)
        })
    })
}

#[derive(Clone, Debug)]
pub struct Difference {
    pub element: String,
    pub attribute: &'static str,
    pub expected: String,
    pub got: String,
}

#[derive(Clone, Debug, Default)]
pub struct Reading {
    pub harness_tests: usize,
    pub calls: usize,
    pub elements: usize,
    pub expectations: usize,
    pub difference: Option<Difference>,
}

fn raw_sides(sides: LayoutSides) -> [f64; 4] {
    [sides.top, sides.right, sides.bottom, sides.left].map(LayoutUnit::to_f64)
}

fn ancestors<'a>(doc: &'a Document<'_>, index: usize) -> impl Iterator<Item = usize> + 'a {
    std::iter::successors(doc.elements[index].parent, |&parent| {
        doc.elements[parent].parent
    })
}

fn js_number(value: &str) -> f64 {
    static DECIMAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[+-]?(?:Infinity|(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)?)$").unwrap()
    });
    let value = value.trim_matches(js_space);
    if value.is_empty() {
        return 0.;
    }
    let radix = match value.as_bytes().get(..2) {
        Some(b"0x" | b"0X") => Some(16),
        Some(b"0o" | b"0O") => Some(8),
        Some(b"0b" | b"0B") => Some(2),
        _ => None,
    };
    if let Some(radix) = radix {
        let digits = &value[2..];
        if !digits.is_empty() {
            // Above the exact integer range every representable layout value fails.
            return digits
                .chars()
                .try_fold(0., |n, c| {
                    Some(n * f64::from(radix) + f64::from(c.to_digit(radix)?))
                })
                .unwrap_or(f64::NAN);
        }
        return f64::NAN;
    }
    if DECIMAL.is_match(value) {
        value.parse().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

fn px_string(value: f32) -> String {
    if value == 0. {
        "0".into()
    } else {
        value.to_string()
    }
}

fn integer_px(value: LengthValue) -> bool {
    matches!(value, LengthValue::Px(value) if value.fract() == 0.)
}

impl Checks {
    pub fn new(doc: &Document<'_>, case: &Case) -> Result<Self, String> {
        let empty = std::collections::BTreeMap::new();
        Self::from_visits_with_overrides(
            doc,
            case.tree(),
            &case.nodes,
            &case.hidden,
            &doc.checked,
            &empty,
        )
    }

    pub fn from_visits_with_overrides(
        doc: &Document<'_>,
        tree: &SimpleTree,
        nodes: &[NodeKey],
        hidden: &[bool],
        visit_lists: &[Vec<usize>],
        attr_overrides: &std::collections::BTreeMap<
            usize,
            std::collections::BTreeMap<String, String>,
        >,
    ) -> Result<Self, String> {
        let mut by_element = Vec::new();
        for visits in visit_lists {
            let before = by_element.len();
            Self::visit(
                doc,
                tree,
                nodes,
                hidden,
                visits,
                attr_overrides,
                &mut by_element,
            )?;
            // The checker's subtest for this target asserts nothing.
            if by_element.len() == before {
                return Err("unchecked target".into());
            }
        }
        if by_element.is_empty() {
            return Err("no checked expectations".into());
        }
        Ok(Self { by_element })
    }

    fn visit(
        doc: &Document<'_>,
        tree: &SimpleTree,
        nodes: &[NodeKey],
        hidden: &[bool],
        visits: &[usize],
        attr_overrides: &std::collections::BTreeMap<
            usize,
            std::collections::BTreeMap<String, String>,
        >,
        by_element: &mut Vec<(usize, Vec<Assertion>)>,
    ) -> Result<(), String> {
        for &index in visits {
            let node = &doc.elements[index];
            let overrides = attr_overrides.get(&index);
            for name in node
                .attrs
                .keys()
                .chain(overrides.into_iter().flat_map(|m| m.keys()))
                .filter(|name| name.starts_with("data-"))
            {
                if !name.starts_with("data-test")
                    && name != "data-anchor-polyfill"
                    && !ATTRIBUTES.iter().any(|(key, _)| key == name)
                {
                    return Err(format!("expectation {name}"));
                }
            }
            let style = tree.style(nodes[index]);
            let mut assertions = Vec::new();
            for (attribute, metric) in ATTRIBUTES {
                let raw = overrides
                    .and_then(|m| m.get(attribute))
                    .or_else(|| node.attrs.get(attribute))
                    .filter(|value| !value.is_empty());
                let Some(value) = raw else {
                    continue;
                };
                let value = match metric {
                    Metric::Display | Metric::Padding(_) | Metric::Margin(_) => {
                        Expected::Text(value.clone())
                    }
                    _ => Expected::Number(js_number(value)),
                };
                if style.display == Display::Inline
                    && !style.leaf_sizing.is_replaced()
                    && !hidden[index]
                    && !matches!(metric, Metric::Display | Metric::Client(_))
                {
                    return Err("inline CSSOM geometry".into());
                }
                if matches!(metric, Metric::Margin(side) if !integer_px(style.margin[side])) {
                    return Err("margin serialization".into());
                }
                if matches!(metric, Metric::Padding(side) if !integer_px(style.padding[side])) {
                    return Err("padding serialization".into());
                }
                if matches!(metric, Metric::Scroll) && (!hidden[index] || index == 0) {
                    return Err("scrolling area".into());
                }
                if matches!(metric, Metric::Offset(_) | Metric::Total(_))
                    && ancestors(doc, index).any(|parent| {
                        let s = tree.style(nodes[parent]);
                        s.display == Display::Inline && s.position != Position::Static
                    })
                {
                    return Err("inline offset parent".into());
                }
                assertions.push(Assertion {
                    attribute,
                    metric,
                    value,
                });
            }
            if !assertions.is_empty() {
                by_element.push((index, assertions));
            }
        }
        Ok(())
    }

    pub fn compare(
        &self,
        doc: &Document<'_>,
        nodes: &[NodeKey],
        hidden: &[bool],
        rtl: bool,
        auto_overflow: &[(NodeKey, [bool; 2])],
        laid: &LaidOut,
        select: impl Fn(&str) -> bool,
    ) -> Result<Reading, String> {
        let frames = frames(laid);
        if viewport_has_overflow(laid, &frames, rtl)
            || inner_auto_has_overflow(&frames, auto_overflow)
        {
            return Err("scrollbar geometry".into());
        }
        let mut reading = Reading {
            harness_tests: doc.harness_tests,
            calls: doc.calls,
            ..Reading::default()
        };
        for (index, checks) in &self.by_element {
            let index = *index;
            let mut count_element = false;
            for check in checks.iter().filter(|check| select(check.attribute)) {
                let actual = observe(doc, nodes, hidden, laid, &frames, index, check.metric);
                count_element = true;
                reading.expectations += 1;
                let (equal, expected) = match &check.value {
                    Expected::Number(expected) => (
                        matches!(actual, Actual::Number(number) if number == *expected || (number - *expected).abs() < 1.),
                        expected.to_string(),
                    ),
                    Expected::Text(expected) => (
                        matches!(&actual, Actual::Text(text) if text == expected),
                        expected.clone(),
                    ),
                };
                if !equal && reading.difference.is_none() {
                    let node = &doc.elements[index];
                    let element = node
                        .attrs
                        .get("id")
                        .filter(|id| !id.is_empty())
                        .map_or_else(
                            || format!("{}[{index}]", node.name),
                            |id| format!("{}#{id}[{index}]", node.name),
                        );
                    reading.difference = Some(Difference {
                        element,
                        attribute: check.attribute,
                        expected,
                        got: actual.string(),
                    });
                }
            }
            reading.elements += usize::from(count_element);
        }
        Ok(reading)
    }
}

struct BoxGeometry {
    fragment: Rc<Fragment>,
    origin: [f64; 2],
    offset_in_parent: [f64; 2],
}

fn frames(laid: &LaidOut) -> HashMap<NodeKey, BoxGeometry> {
    let mut frames = HashMap::new();
    let mut stack = vec![(laid.root, [0., 0.], [0., 0.])];
    while let Some((id, origin, offset_in_parent)) = stack.pop() {
        let fragment = laid.job.arena().get(id);
        stack.extend(fragment.children.iter().map(|child| {
            let offset_in_parent = [child.offset.x.to_f64(), child.offset.y.to_f64()];
            (
                child.fragment,
                [
                    origin[0] + offset_in_parent[0],
                    origin[1] + offset_in_parent[1],
                ],
                offset_in_parent,
            )
        }));
        frames.insert(
            fragment.node,
            BoxGeometry {
                fragment,
                origin,
                offset_in_parent,
            },
        );
    }
    frames
}

enum Actual {
    Number(f64),
    Text(String),
    Missing,
}
impl Actual {
    fn string(self) -> String {
        match self {
            Self::Number(n) => n.to_string(),
            Self::Text(text) => text,
            Self::Missing => "no published box".into(),
        }
    }
}

// CSSOM View returns integers for the offset and client properties. Pixel
// snapping for sizes rounds both edges in the containing box's coordinates.
fn round(value: f64) -> f64 {
    (value + 0.5).floor()
}

fn snap(length: f64, start: f64) -> f64 {
    round(start + length) - round(start)
}

/// The largest a margin can be: a percentage or `calc()` resolves against a
/// containing block no wider than the widest box or the viewport.
fn margin_bound(laid: &LaidOut, value: LengthValue, widest: f64) -> f64 {
    let (px, fraction) = match value {
        LengthValue::Px(px) => (f64::from(px), 0.),
        LengthValue::Percent(percent) => (0., f64::from(percent) / 100.),
        LengthValue::AuthoredPercent(percent) => (0., percent.fraction()),
        LengthValue::Calc(id) => {
            return laid.job.tree().calc.upper_bound(id, widest).max(0.);
        }
        LengthValue::Auto => (0., 0.),
        LengthValue::Keyword(k) => panic!("{} is not a margin length", k.name()),
    };
    (px + fraction.max(0.) * widest).max(0.)
}

/// Whether any box, with its end margin, reaches past the viewport on a side
/// that can be scrolled to: the right and bottom, and the left as well when
/// the viewport is right-to-left.
fn inner_auto_has_overflow(
    frames: &HashMap<NodeKey, BoxGeometry>,
    auto_overflow: &[(NodeKey, [bool; 2])],
) -> bool {
    auto_overflow.iter().any(|&(node, axes)| {
        let Some(frame) = frames.get(&node) else {
            return false;
        };
        let Some(scroll) = frame.fragment.scroll.as_deref() else {
            return false;
        };
        let x_overflow = axes[0]
            && (scroll.overflow.x < LayoutUnit::ZERO || scroll.overflow.width > scroll.port.width);
        let y_overflow = axes[1]
            && (scroll.overflow.y < LayoutUnit::ZERO
                || scroll.overflow.height > scroll.port.height);
        x_overflow || y_overflow
    })
}

fn viewport_has_overflow(
    laid: &LaidOut,
    frames: &HashMap<NodeKey, BoxGeometry>,
    rtl: bool,
) -> bool {
    let widest = frames
        .values()
        .map(|frame| frame.fragment.size.width.to_f64())
        .fold(f64::from(crate::VIEWPORT[0]), f64::max);
    frames.values().any(|frame| {
        let f = &frame.fragment;
        let o = f.overflow;
        let end = [
            f.size.width.to_f64().max(o.x.to_f64() + o.width.to_f64()),
            f.size.height.to_f64().max(o.y.to_f64() + o.height.to_f64()),
        ];
        let margin = laid.job.tree().style(f.node).margin;
        let past_end = [0, 1].into_iter().any(|axis| {
            let trailing = margin_bound(laid, margin[1 + axis], widest);
            frame.origin[axis] + end[axis] + trailing > f64::from(crate::VIEWPORT[axis])
        });
        let start = o.x.to_f64().min(0.) - margin_bound(laid, margin[3], widest);
        past_end || (rtl && frame.origin[0] + start < 0.)
    })
}

fn observe(
    doc: &Document<'_>,
    nodes: &[NodeKey],
    hidden: &[bool],
    laid: &LaidOut,
    frames: &HashMap<NodeKey, BoxGeometry>,
    index: usize,
    metric: Metric,
) -> Actual {
    let tree = laid.job.tree();
    let style = tree.style(nodes[index]);
    if metric == Metric::Display {
        return Actual::Text(display_name(style.display).into());
    }
    let frame = frames.get(&nodes[index]);
    if let Metric::Margin(side) = metric {
        let LengthValue::Px(value) = style.margin[side] else {
            unreachable!()
        };
        return Actual::Text(px_string(value));
    }
    if hidden[index] {
        return if let Metric::Padding(side) = metric {
            match style.padding[side] {
                LengthValue::Px(value) => Actual::Text(px_string(value)),
                _ => unreachable!(),
            }
        } else {
            Actual::Number(0.)
        };
    }
    if let Metric::Client(axis) = metric {
        if index == 0 {
            return Actual::Number(f64::from(crate::VIEWPORT[axis]));
        }
    }
    if matches!(metric, Metric::Client(_) | Metric::Scroll)
        && style.display == Display::Inline
        && !style.leaf_sizing.is_replaced()
    {
        // A client box excludes inlines. Non-client inline geometry is refused at admission.
        return Actual::Number(0.);
    }
    let Some(frame) = frame else {
        return Actual::Missing;
    };
    let f = &frame.fragment;
    let size = [f.size.width.to_f64(), f.size.height.to_f64()];
    let border = raw_sides(f.border);
    let edge = [border[3], border[0]];
    let client = |axis: usize| (size[axis] - edge[axis] - border[1 + axis]).max(0.);
    let offset = |axis: usize| {
        if doc.elements[index].name == "body" {
            return Some(0.);
        }
        if style.position == Position::Fixed {
            return Some(round(frame.origin[axis]));
        }
        let parent = ancestors(doc, index).find(|&parent| {
            doc.elements[parent].name == "body"
                || tree.style(nodes[parent]).position != Position::Static
        });
        let origin = match parent {
            Some(parent)
                if doc.elements[parent].name == "body"
                    && tree.style(nodes[parent]).position == Position::Static =>
            {
                0.
            }
            Some(parent) => {
                let geometry = frames.get(&nodes[parent])?;
                let edge = if doc.elements[parent].name == "body" {
                    0.
                } else {
                    raw_sides(geometry.fragment.border)[if axis == 0 { 3 } else { 0 }]
                };
                geometry.origin[axis] + edge
            }
            None => 0.,
        };
        Some(round(frame.origin[axis] - origin))
    };
    let value = match metric {
        // Blink computes `offsetWidth` / `offsetHeight` as `LayoutUnit::Round()` of the
        // border-box size (`round(size)`), matching `Element::offsetWidth` on subpixel
        // vertical-rl boxes (e.g., `x = 37.5, width = 12.5 -> offsetWidth = 13`).
        Metric::OffsetSize(axis) => round(size[axis]),
        Metric::Offset(axis) | Metric::Total(axis) => {
            let Some(offset) = offset(axis) else {
                return Actual::Missing;
            };
            offset
                + if matches!(metric, Metric::Total(_)) {
                    round(edge[axis])
                } else {
                    0.
                }
        }
        Metric::Client(axis) => snap(client(axis), frame.offset_in_parent[axis] + edge[axis]),
        Metric::Bounds(axis) => size[axis],
        Metric::Padding(side) => return Actual::Text(raw_sides(f.padding)[side].to_string()),
        Metric::Display | Metric::Margin(_) | Metric::Scroll => unreachable!(),
    };
    Actual::Number(value)
}
