//! A positive scroll end fixed by a measured child border (CSS Overflow 3 §2.2).
use super::scroll_size::{judge, units, Recorded, Scroll, Site};
use super::{attribution::Measured, departures::Reading, Case};
use std::collections::HashMap;

pub(super) fn property<'a>(css: &'a str, name: &str) -> Option<&'a str> {
    css.split(';')
        .rev()
        .filter_map(|s| s.split_once(':'))
        .find_map(|(k, v)| (k == name).then_some(v))
}

/// The union's near and far bounds must coincide at a border box, beyond
/// the port, or at the port when every contribution fits. A visible child's rounded getter is only an upper bound on
/// propagated contents. A clipped child can contribute only its border.
pub(super) fn measured(
    case: &Case,
    boxes: &HashMap<u32, Measured>,
    id: u32,
    axis: usize,
) -> Option<(f64, u32, Reading)> {
    let owner = case.nodes.iter().find(|n| n.id == id)?;
    let display = property(&owner.css, "display").unwrap_or("block");
    let [start, end] = [[3, 1], [0, 2]][axis];
    let end_margin = ["margin-right", "margin-bottom"][axis];
    let end_padding = ["padding-right", "padding-bottom"][axis];
    let reverse = ["row-reverse", "column-reverse"][axis];
    let columns = ["column-count", "column-width"]
        .iter()
        .any(|k| property(&owner.css, k).is_some());
    if !matches!(owner.kind.as_str(), "ScrollView" | "View")
        || !owner.text.is_empty()
        || !matches!(display, "flex" | "block")
        || (display == "block" && columns)
        || property(&owner.css, "flex-direction") == Some(reverse)
        || property(&owner.css, end_padding).is_some()
    {
        return None;
    }
    let b = boxes.get(&id)?;
    let frame = b.frame.filter(|_| b.rects == 1)?;
    let origin = frame[axis] + b.border[start];
    let port_end = frame[axis] + frame[axis + 2] - b.border[end];
    let cross_axis = 1 - axis;
    let mut lower = port_end;
    let mut at = id;
    let mut upper = port_end;
    let parents: std::collections::HashSet<_> =
        case.nodes.iter().filter_map(|n| n.parent).collect();
    let mut descendants = std::collections::HashSet::from([id]);
    for node in &case.nodes {
        if !node.parent.is_some_and(|p| descendants.contains(&p)) {
            continue;
        }
        descendants.insert(node.id);
        let child = boxes.get(&node.id)?;
        if child.rects == 0 {
            continue;
        }
        // A descendant with a different containing block can bypass a
        // child's clip. The generated tree has only static, relative and
        // absolute positions, horizontal writing and no transforms.
        let direct = node.parent == Some(id);
        if property(&node.css, "position") == Some("absolute")
            && (!direct
                || (owner.parent.is_some()
                    && matches!(property(&owner.css, "position"), None | Some("static"))))
        {
            upper = f64::INFINITY;
            continue;
        }
        if !direct {
            continue;
        }
        if property(&node.css, end_margin).is_some() {
            upper = f64::INFINITY;
        }
        if child.rects != 1 {
            upper = f64::INFINITY;
            continue;
        }
        let r = child.frame?;
        let far = r[axis] + r[axis + 2];
        upper = upper.max(far);
        if far > lower
            && r[2] > 0.
            && r[3] > 0.
            && r[cross_axis] + r[cross_axis + 2] > frame[cross_axis]
        {
            lower = far;
            at = node.id;
        }
        let has_contents = !node.text.is_empty() || parents.contains(&node.id);
        if child.minimum.is_none() && node.kind != "Image" && has_contents {
            // A block child may pass a descendant's margin through. A flex
            // item establishes its own formatting context.
            if display != "flex" {
                upper = f64::INFINITY;
                continue;
            }
            upper = upper.max(r[axis] + child.border[start] + child.scroll[axis] + 0.5 - 1. / 64.);
        }
    }
    let extent = lower - origin;
    let getter = b.scroll[axis];
    if !(0. ..=f64::from(u32::MAX)).contains(&getter) || getter.fract() != 0. {
        return None;
    }
    let read = Recorded::Getter(getter as i64);
    let verdict = judge(Site::ExtentEdge, read, units(extent)?, None).scroll;
    if verdict == Scroll::Differs(std::cmp::Ordering::Greater)
        || (lower == port_end && (upper > port_end || verdict != Scroll::Agrees))
    {
        return None;
    }
    let reading = if lower == upper && verdict == Scroll::Agrees {
        Reading::Exact
    } else {
        Reading::BorderMinimum(getter as u32)
    };
    Some((extent, at, reading))
}

#[test]
fn the_integer_getter_alone_does_not_decide_a_fractional_end() {
    use super::Node;
    fn rectangle(frame: [f64; 4], scroll: [f64; 2]) -> Measured {
        Measured {
            frame: Some(frame),
            scroll,
            minimum: None,
            offset: None,
            border: [0.; 4],
            rects: 1,
            pieces: vec![],
        }
    }
    let case = Case {
        nodes: vec![
            Node::view(1, None, "display:flex".into()),
            Node {
                kind: "Image".into(),
                ..Node::view(2, Some(1), "".into())
            },
            Node {
                kind: "Text".into(),
                text: "x".into(),
                ..Node::view(3, Some(1), "".into())
            },
        ],
        ..Default::default()
    };
    let mut boxes = HashMap::from([
        (1, rectangle([10., 0., 35., 20.], [85., 20.])),
        (2, rectangle([80., 0., 15.25, 10.], [15., 10.])),
        (3, rectangle([10., 0., 20., 10.], [20., 10.])),
    ]);
    assert_eq!(
        measured(&case, &boxes, 1, 0),
        Some((85.25, 2, Reading::Exact))
    );
    boxes.get_mut(&3).unwrap().scroll[0] = 85.;
    assert_eq!(
        measured(&case, &boxes, 1, 0),
        Some((85.25, 2, Reading::BorderMinimum(85)))
    );
    boxes.get_mut(&2).unwrap().frame.as_mut().unwrap()[2] = 15.375;
    assert_eq!(
        measured(&case, &boxes, 1, 0),
        Some((85.375, 2, Reading::BorderMinimum(85)))
    );
}

#[test]
fn the_padding_box_fixes_a_fractional_end_when_all_contributions_fit() {
    use super::Node;
    let case = Case {
        nodes: vec![
            Node::view(1, None, "display:flex".into()),
            Node::view(2, Some(1), "".into()),
        ],
        ..Default::default()
    };
    let rect = |x, w| Measured {
        frame: Some([x, 0., w, 10.]),
        scroll: [
            super::scroll_size::getter(super::scroll_size::count(w)) as f64,
            10.,
        ],
        minimum: None,
        offset: None,
        border: [0.; 4],
        rects: 1,
        pieces: vec![],
    };
    let mut boxes = HashMap::from([(1, rect(0., 44.5)), (2, rect(42.5, 2.))]);
    assert_eq!(
        measured(&case, &boxes, 1, 0),
        Some((44.5, 1, Reading::Exact))
    );
    boxes.insert(2, rect(42.75, 2.));
    assert_eq!(
        measured(&case, &boxes, 1, 0),
        Some((44.75, 2, Reading::Exact))
    );
    boxes.get_mut(&1).unwrap().scroll[0] = 46.;
    boxes.insert(2, rect(42.5, 2.));
    assert!(measured(&case, &boxes, 1, 0).is_none());
}
