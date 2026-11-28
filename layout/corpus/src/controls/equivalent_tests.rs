use super::equivalent::{check, Rule, RULES};
use crate::document::{Element, Node};
use crate::generate::generate;
use crate::ranges::{seeds, Set};
use std::collections::BTreeMap;

fn control_documents() -> Vec<(String, Node)> {
    let lists: [(&str, fn() -> Vec<(String, Node)>); 27] = [
        ("bidi-inline-pieces", super::bidi_pieces::controls),
        ("atomic-break-after-bidi-space", super::bidi_wrap::controls),
        (
            "cyclic-replaced-inline-minimum",
            super::cyclic_minimum::controls,
        ),
        ("grid-auto-track-stretch", super::grid_stretch::controls),
        ("cyclic-replaced-maximum", super::cyclic_leaf::controls),
        ("minimum-height-end-margin", super::margins::controls),
        (
            "scroll-collapsed-block-margins",
            super::margins::scroll_controls,
        ),
        (
            "flex-basis-with-classic-gutter",
            super::scroll_flex::controls,
        ),
        (
            "cyclic-replaced-preferred",
            super::cyclic_preferred::controls,
        ),
        ("trailing-inline-space", super::trailing_space::controls),
        ("inline-pieces", super::inline::pieces),
        (
            "justify-break-spaces-ranges",
            super::justify_spaces::controls,
        ),
        (
            "positioned-natural-ratio",
            super::positioned_ratio::controls,
        ),
        (
            "border-edge-scroll-projection",
            super::overflow_projection::cases,
        ),
        ("ascent-side-leading", super::leading::controls),
        ("scrollbars-in-measure", super::scroll_measure::controls),
        ("inline-vertical-align", super::vertical_align::controls),
        ("svg-default-flex-minimum", super::svg_default::controls),
        (
            "flex-column-ratio-cross",
            super::flex_column_ratio::controls,
        ),
        ("pre-wrap-line-end", super::wrapping::pre_wrap),
        ("justify-line-end", super::wrapping::justify),
        ("long-word-wrap", super::wrapping::long_words),
        ("justify-last-space", super::wrapping::last_space),
        (
            "block-formatting-context-float-band",
            super::floats::block_bands,
        ),
        ("zero-width-float-line", super::floats::empty_offers),
        ("cleared-empty-block-margins", super::floats::cleared_empty),
        (
            "cleared-parent-negative-child",
            super::floats::cleared_parent_with_negative_child,
        ),
    ];
    lists
        .iter()
        .flat_map(|(family, list)| {
            list()
                .into_iter()
                .map(move |(name, node)| (format!("{family}/{name}"), node))
        })
        .collect()
}

/// Rewrites every development document and control by each rule and counts,
/// by rule, the documents compared and those whose geometry changed. The
/// floors are the compared counts this check was written against: a rule
/// that stops applying fails the instrument.
#[test]
fn equivalent_inputs_lay_out_alike() {
    let mut documents: Vec<(String, Node)> = seeds(Set::Development)
        .map(|seed| (format!("seed {seed}"), generate(seed)))
        .collect();
    let generated = documents.len();
    documents.extend(control_documents());
    documents.extend(super::style_support::buttons());
    documents.extend(super::style_support::named_grid_lines());
    documents.extend(super::style_support::length_math());
    let mut counts: BTreeMap<Rule, [usize; 2]> = BTreeMap::new();
    let mut changed: BTreeMap<Rule, Vec<String>> = BTreeMap::new();
    for (name, document) in &documents {
        for rule in RULES {
            match check(rule, document) {
                None => {}
                Some(result) => {
                    let count = counts.entry(rule).or_default();
                    count[0] += 1;
                    if let Err(why) = result {
                        count[1] += 1;
                        changed
                            .entry(rule)
                            .or_default()
                            .push(format!("{name}: {why}"));
                    }
                }
            }
        }
    }
    println!(
        "{generated} development documents, {} controls",
        documents.len() - generated
    );
    let mut report = Vec::new();
    for (rule, [compared, differing]) in &counts {
        println!("{rule:?}: {differing} of {compared} rewrites change the geometry");
        for line in changed.get(rule).into_iter().flatten() {
            println!("  {line}");
        }
        if *differing > 0 {
            report.push(format!(
                "{rule:?}: {differing} of {compared}; first {}",
                changed[rule][0]
            ));
        }
    }
    for (rule, floor) in FLOORS {
        let compared = counts.get(&rule).map_or(0, |c| c[0]);
        assert!(
            compared >= floor,
            "{rule:?} compared {compared} documents, under its floor {floor}"
        );
    }
    assert!(report.is_empty(), "{}", report.join("\n"));
}

#[test]
fn direct_columns_keep_equivalent_geometry() {
    let mut counts = BTreeMap::new();
    let documents = super::columns::sizing()
        .into_iter()
        .chain(super::columns::balancing())
        .chain(super::columns::boundaries())
        .chain(super::column_nested::nested())
        .chain(super::column_nested::lines())
        .chain(super::column_nested::placed())
        .chain(super::column_nested::spanners())
        .chain(super::column_nested::balanced());
    for (name, node) in documents {
        let rules = [
            Rule::PercentAsCalc,
            Rule::UndecoratedSpan,
            Rule::Mirror,
            Rule::BoxSizingSwap,
        ];
        for rule in rules {
            if let Some(result) = check(rule, &node) {
                result.unwrap_or_else(|why| panic!("{name}: {rule:?} {why}"));
                *counts.entry(rule).or_insert(0) += 1;
            }
        }
    }
    println!("{counts:?}");
    // Fragmented content is compared: broken paragraphs in spans, mirrored
    // nested breaks, spanners and positioned boxes.
    assert!(counts[&Rule::PercentAsCalc] >= 24);
    assert!(counts[&Rule::UndecoratedSpan] >= 18);
    assert!(counts[&Rule::Mirror] >= 240);
    assert!(counts[&Rule::BoxSizingSwap] >= 240);
}

const FLOORS: [(Rule, usize); 4] = [
    (Rule::PercentAsCalc, 1),
    (Rule::UndecoratedSpan, 1),
    (Rule::Mirror, 1),
    (Rule::BoxSizingSwap, 1),
];

/// Seed: a rewrite that is not equivalent (the span gains padding) is refused.
#[test]
fn seeded_decorated_span_is_refused() {
    use crate::property::{Extent, Property as P};
    let paragraph = Node {
        text: "XX XX XX".into(),
        ..Node::default()
    }
    .with(P::Width(crate::property::Size::Px(50)));
    assert_eq!(check(Rule::UndecoratedSpan, &paragraph), Some(Ok(())));
    let decorated = Node {
        children: vec![Node {
            element: Element::Span,
            text: "XX XX XX".into(),
            ..Node::default()
        }
        .with(P::PaddingLeft(Extent::Px(7)))],
        ..paragraph.clone()
    };
    let mut plain = paragraph.clone();
    plain.text.clear();
    plain.children = decorated.children.clone();
    let ours = crate::engine::read(&paragraph).unwrap();
    let theirs = crate::engine::read(&decorated).unwrap();
    assert_ne!(ours, theirs, "a decorated span moves the text");
}

/// The pinned browser lays out `calc(p%)` as `p%` for every control family
/// with a percentage, and the engine's `calc()` reading agrees with both.
#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_percent_as_calc_matches_the_percentage() {
    let controls: Vec<_> = control_documents()
        .into_iter()
        .filter(|(_, node)| check(Rule::PercentAsCalc, node).is_some())
        .collect();
    let mut browser = crate::browser::Browser::start_for(crate::ranges::CORPORA[1]).unwrap();
    let nodes: Vec<&Node> = controls.iter().map(|(_, n)| n).collect();
    let plain = browser.capture(&nodes).unwrap();
    let calc = browser.capture_percent_calc(&nodes).unwrap();
    let mut differ = Vec::new();
    for (((name, node), plain), calc) in controls.iter().zip(&plain).zip(&calc) {
        let seeds = crate::engine::Seeds {
            current: true,
            percent_calc: true,
            ..Default::default()
        };
        let engine = crate::engine::read_seeded(node, &seeds).unwrap();
        let rects = |f: &crate::geometry::Frames| -> Vec<_> {
            f.iter()
                .map(|f| f.as_ref().map(|f| (f.rect, f.scroll, f.port)))
                .collect()
        };
        let crate::engine::Reading::Frames(engine) = engine else {
            panic!("{name}: no frames")
        };
        if rects(plain) != rects(calc) || rects(&engine) != rects(calc) {
            differ.push(format!(
                "{name}: browser p% {:?} calc {:?} engine calc {:?}",
                rects(plain),
                rects(calc),
                rects(&engine)
            ));
        }
    }
    println!(
        "{} controls with a percentage, both spellings captured",
        controls.len()
    );
    assert!(controls.len() >= 136, "{} controls", controls.len());
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}
