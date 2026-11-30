//! Reading a control family with one block rule left out of every block
//! frame: a seed that deletes the rule (LLP 1177.010 W1). Only a development
//! build can leave a rule out.
use super::inline::harness;
#[cfg(debug_assertions)]
use crate::geometry::Comparison;
use crate::{
    captures::{data_path, document_digest, parse_frames},
    document::Node,
    engine::{read_for, Reading},
    geometry::Frames,
};

/// The capture's frames for one control of a family, and the engine's.
pub(super) fn frames(family: &str, cases: &[(String, Node)], node: &Node) -> (Frames, Frames) {
    let capture = std::fs::read_to_string(data_path(&format!("controls-{family}.tsv"))).unwrap();
    let (_, row) = cases
        .iter()
        .zip(capture.lines())
        .find(|((_, case), _)| case == node)
        .unwrap();
    let mut fields = row.split('\t').skip(1);
    assert_eq!(fields.next().unwrap(), document_digest(harness(), node));
    let expected = parse_frames(0, fields).unwrap();
    let Reading::Frames(actual) = read_for(harness(), node).unwrap() else {
        panic!("no frames");
    };
    (expected, actual)
}

/// The engine's frames for a control with the rule left out.
#[cfg(debug_assertions)]
pub(super) fn frames_omitting(node: &Node, rule: exact_layout_block::BlockRule) -> Frames {
    let seeds = crate::engine::Seeds {
        omitted: Some(rule),
        ..Default::default()
    };
    match crate::engine::read_seeded_for(harness(), node, seeds).unwrap() {
        Reading::Frames(frames) => frames,
        _ => panic!("no frames"),
    }
}

/// The controls of a family that differ from their capture with the rule
/// left out, each with its first difference. A control the engine does not
/// read as frames with the rule left out is no witness: it fails the seed.
#[cfg(debug_assertions)]
pub(super) fn omitting(
    family: &str,
    cases: &[(String, Node)],
    rule: exact_layout_block::BlockRule,
) -> Vec<(String, Comparison)> {
    let turned = omitting_and(family, cases, rule, |_, _| {});
    turned
        .into_iter()
        .map(|(name, result, _)| (name, result))
        .collect()
}

/// `omitting`, with a change made to each control's seeded frames before
/// they are compared (the seeds this comparison is itself checked by), and
/// with each control the inline boxes the rule's absence loses: those
/// anywhere in its frame list, before or after its first difference, that
/// the engine publishes with every rule applied and not with the rule left
/// out.
#[cfg(debug_assertions)]
fn omitting_and(
    family: &str,
    cases: &[(String, Node)],
    rule: exact_layout_block::BlockRule,
    also: impl Fn(&str, &mut Frames),
) -> Vec<(String, Comparison, usize)> {
    let capture = std::fs::read_to_string(data_path(&format!("controls-{family}.tsv"))).unwrap();
    assert_eq!(capture.lines().count(), cases.len());
    let mut turned = Vec::new();
    for ((name, node), row) in cases.iter().zip(capture.lines()) {
        let mut fields = row.split('\t');
        assert_eq!(fields.next().unwrap(), name);
        assert_eq!(fields.next().unwrap(), document_digest(harness(), node));
        let expected = parse_frames(0, fields).unwrap();
        let seeds = crate::engine::Seeds {
            omitted: Some(rule),
            ..Default::default()
        };
        let (result, lost) = match crate::engine::read_seeded_for(harness(), node, seeds) {
            Ok(Reading::Frames(mut actual)) => {
                also(name, &mut actual);
                let mut lost = crate::geometry::unpublished_in(&expected, &actual);
                if !lost.is_empty() {
                    if let Ok(Reading::Frames(applied)) = read_for(harness(), node) {
                        let already = crate::geometry::unpublished_in(&expected, &applied);
                        lost.retain(|node| !already.contains(node));
                    } else {
                        lost.clear();
                    }
                }
                let result = crate::geometry::compare_all(&expected, &actual);
                (result, lost.len())
            }
            other => panic!("{name} is not read as frames with {rule:?} left out: {other:?}"),
        };
        if result.unpublished > 0 || result.difference.is_some() || lost > 0 {
            turned.push((name.clone(), result, lost));
        }
    }
    turned
}

/// Asserts that a named control turned, first differing at the box and field.
#[cfg(debug_assertions)]
pub(super) fn turns(turned: &[(String, Comparison)], name: &str, node: usize, edge: &str) {
    let (_, result) = turned
        .iter()
        .find(|(case, _)| case == name)
        .unwrap_or_else(|| panic!("{name} did not turn"));
    let difference = result.difference.as_ref().unwrap();
    assert_eq!((difference.node, difference.edge), (node, edge), "{name}");
}

/// Asserts that a seed turns exactly the controls kept in the tree for it,
/// each by the differing edge kept with its name: a row a control that
/// matches its capture with every rule applied and differs with the rule
/// left out, holding the first differing box, its field, the browser's
/// value and the seeded one. A control that loses an inline box to the
/// rule's absence fails the seed, whether or not it matches its capture
/// with every rule applied and wherever in its frame list the box stands;
/// so does a control left unpublished or unread, and a seed that turns none.
#[cfg(debug_assertions)]
pub(super) fn turns_exactly(
    family: &str,
    cases: &[(String, Node)],
    rule: exact_layout_block::BlockRule,
    file: &str,
) {
    let rows = turned_rows(family, cases, rule, |_, _| {}).unwrap_or_else(|e| panic!("{e}"));
    println!(
        "{rule:?} turns {} controls of {family}",
        rows.lines().count()
    );
    super::inline::matches_kept(&format!("block-seeds/{file}.tsv"), &rows);
}

/// The rows of a seed's kept list, or the control its frames leave
/// unpublished.
#[cfg(debug_assertions)]
pub(super) fn turned_rows(
    family: &str,
    cases: &[(String, Node)],
    rule: exact_layout_block::BlockRule,
    also: impl Fn(&str, &mut Frames),
) -> Result<String, String> {
    let differing: std::collections::HashSet<String> =
        super::inline::compare(family, cases, |_| {})
            .into_iter()
            .map(|(name, _)| name)
            .collect();
    let mut rows = String::new();
    for (name, result, lost) in omitting_and(family, cases, rule, also) {
        // Publication is read over the whole frame list, before a control
        // that differs with every rule applied is set aside.
        if lost > 0 {
            return Err(format!("{name} is left unpublished with {rule:?} left out"));
        }
        if differing.contains(&name) {
            continue;
        }
        assert_eq!(result.unpublished, 0, "{name}");
        let difference = result.difference.unwrap();
        rows.push_str(&format!("{family}\t{name}\t{difference}\n"));
    }
    if rows.is_empty() {
        return Err(format!("{rule:?} turns no control of {family}"));
    }
    Ok(rows)
}
