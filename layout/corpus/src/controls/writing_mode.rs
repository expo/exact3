use super::inline::{browser_matches_capture, harness};
use crate::{
    document::Node,
    engine::{read_for, Reading},
    generate::generate,
    property::Property as P,
    ranges::{Set, CORPORA},
};
use exact_layout::{Display, WritingMode};

fn visible_boxes<'a>(node: &'a mut Node, boxes: &mut Vec<&'a mut Vec<P>>) {
    if node.display() == Display::None {
        return;
    }
    if node.display() != Display::Contents {
        boxes.push(&mut node.properties);
    }
    for child in &mut node.children {
        visible_boxes(child, boxes);
    }
}

fn controls() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    for corpus in CORPORA {
        for family in corpus.families() {
            let seeds = corpus
                .seeds(Set::Development)
                .filter(|&s| crate::generate::Family::for_seed(s) == *family);
            for seed in seeds
                .filter(|&s| crate::generate::probe_refusal(&generate(s)).is_none())
                .take(8)
            {
                let mut page = generate(seed);
                let mut boxes = Vec::new();
                visible_boxes(&mut page, &mut boxes);
                if boxes.is_empty() {
                    continue;
                }
                let index = (seed.wrapping_mul(2654435761) >> 3) as usize % boxes.len();
                let mode = if seed % 2 == 0 {
                    WritingMode::SidewaysRl
                } else {
                    WritingMode::SidewaysLr
                };
                boxes[index].push(P::WritingMode(mode));
                cases.push((format!("{family:?} {seed} box {index}"), page));
            }
        }
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_vertical_writing_modes() {
    browser_matches_capture("vertical-writing", &controls());
}

#[test]
fn vertical_writing_is_refused_in_every_world() {
    let controls = controls();
    let families: usize = CORPORA.iter().map(|corpus| corpus.families().len()).sum();
    assert_eq!(controls.len(), 8 * families);
    let mut missed = Vec::new();
    for (name, page) in controls {
        if read_for(harness(), &page).unwrap() != Reading::Refused("UnsupportedWritingMode".into())
        {
            missed.push(name);
        }
    }
    assert!(missed.is_empty(), "{} missed: {missed:?}", missed.len());
}

#[test]
fn removing_the_vertical_declaration_reopens_the_same_world() {
    fn remove(node: &mut Node) {
        node.properties.retain(|p| !matches!(p, P::WritingMode(_)));
        node.children.iter_mut().for_each(remove);
    }
    let cases = controls();
    let mut accepted = 0;
    for (name, mut page) in cases {
        remove(&mut page);
        let reading = read_for(harness(), &page).unwrap();
        assert_ne!(
            reading,
            Reading::Refused("UnsupportedWritingMode".into()),
            "{name}"
        );
        accepted += usize::from(matches!(reading, Reading::Frames(_)));
    }
    println!("{accepted} horizontal controls publish geometry");
    assert!(accepted >= 100);
}
