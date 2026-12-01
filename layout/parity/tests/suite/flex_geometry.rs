//! Source fixtures in their authored offer, with the pinned face at the
//! source measurer's advance. The inspector supplies each anonymous item's
//! border on the same live page that supplies the authored boxes.
use super::{corpus::RecordedCase, digest, BoxReading, Capture};
use crate::{
    attribution::{self, Browser, Measured},
    corpus, definite, departures, Available, Case, Node,
};
use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write,
};

fn page(case: &RecordedCase) -> String {
    let length = |offer| match offer {
        Available::Definite(v) => format!("{}px", v.to_f64()),
        Available::MaxContent => "max-content".to_owned(),
        Available::MinContent => "min-content".to_owned(),
    };
    let [inline, block] = case.offer;
    let width = length(inline);
    // The intrinsic source places its root in a width:max-content wrapper
    // whose automatic block size supplies no percentage-height basis.
    let offer = match block {
        Available::MaxContent => format!("width:{width}"),
        _ => format!("width:{width};height:{}", length(block)),
    };
    let mut nodes = case.nodes.clone();
    let wrapper = nodes.iter().map(|n| n.id).max().unwrap() + 1;
    nodes[0].parent = Some(wrapper);
    nodes.insert(0, Node::view(wrapper, None, offer));
    let page = Case {
        nodes,
        offer: definite(800., 600.),
        ..Default::default()
    };
    departures::page_with_advance(&page, true, f64::from(case.advance))
}

pub(super) fn has_text_item(node: &Node) -> bool {
    !node.text.is_empty()
        && matches!(
            crate::extent_edge::property(&node.css, "display"),
            Some("flex" | "inline-flex")
        )
}

pub(super) fn item_owners(case: &RecordedCase) -> Vec<u32> {
    case.nodes
        .iter()
        .filter(|n| has_text_item(n))
        .map(|n| n.id)
        .collect()
}

/// What the inspector reads on the live page: each anonymous item's border
/// and each scroller's client rectangle.
#[derive(Default, serde::Deserialize)]
struct Inspected {
    items: BTreeMap<u32, [f64; 4]>,
    origins: BTreeMap<u32, [f64; 2]>,
    ports: BTreeMap<u32, [f64; 4]>,
}

fn inspect(directory: &std::path::Path, owners: &[u32], scrollers: &[u32]) -> Inspected {
    if owners.is_empty() && scrollers.is_empty() {
        return Inspected::default();
    }
    let output = std::process::Command::new("bun")
        .arg(path().with_file_name("flex-item-borders.mjs"))
        .arg(directory)
        .args(owners.iter().map(u32::to_string))
        .arg("--ports")
        .args(scrollers.iter().map(u32::to_string))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "flex item borders: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

pub(super) fn binding(case: &RecordedCase) -> u64 {
    digest(&page(case))
}

pub(crate) fn client_reads(getter: f64, length: f64) -> bool {
    use crate::scroll_size::{judge, units, Recorded, Scroll, Site};
    getter.fract() == 0.
        && units(length).is_some_and(|count| {
            judge(
                Site::ClientPort,
                Recorded::Getter(getter as i64),
                count,
                None,
            )
            .scroll
                == Scroll::Agrees
        })
}

/// The client getters verify the port at whole-pixel precision. The border
/// rectangle and computed borders supply its edges in layout units.
fn boxes(case: &RecordedCase, reads: &HashMap<u32, Measured>, read: &Inspected) -> Vec<BoxReading> {
    case.nodes
        .iter()
        .map(|node| {
            let b = &reads[&node.id];
            assert_eq!(b.rects, 1, "#{} needs a single rectangle", node.id);
            let rect = b.frame.unwrap();
            let scroll = b.minimum.map(|_| {
                let port = read.ports[&node.id];
                let [t, r, bottom, l] = b.border;
                let inside = [l, t, rect[2] - l - r, rect[3] - t - bottom];
                assert!(
                    port.into_iter()
                        .zip(inside)
                        .all(|(getter, edge)| client_reads(getter, edge)),
                    "#{} client rectangle {port:?}, inside {inside:?}",
                    node.id
                );
                (inside, b.scroll)
            });
            let origin = case
                .anonymous
                .get(&node.id)
                .and_then(|a| a.item)
                .and_then(|_| read.origins.get(&node.id).copied());
            BoxReading(
                node.id,
                rect,
                scroll,
                read.items.get(&node.id).copied(),
                origin,
            )
        })
        .collect()
}

pub(super) fn path() -> std::path::PathBuf {
    super::path().with_file_name("flex-geometry.tsv")
}

pub(super) fn header() -> String {
    let version = include_str!("../../attribution.mjs")
        .lines()
        .find_map(|line| line.strip_prefix("const pin = \"Google Chrome for Testing "))
        .and_then(|rest| rest.strip_suffix("\";"))
        .expect("the measuring script pins a browser");
    format!(
        "# Chrome {version}; attribution.mjs {:016x}; flex-item-borders.mjs {:016x}",
        attribution::script_digest(),
        digest(include_str!("../../flex-item-borders.mjs"))
    )
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_completes_the_flex_geometry() {
    let directory = tempfile::tempdir().unwrap();
    let mut browser =
        Browser::in_directory(&["--fixture-viewport"], Some(directory.path())).unwrap();
    let mut output = header() + "\n";
    for entry in corpus::inventory() {
        let c = match entry.input {
            corpus::Input::Rust(line) => corpus::rust_case(&line),
            corpus::Input::Fixture(line, v) => corpus::fixture(&entry.file, &line, v),
            _ => continue,
        };
        if crate::engine::context(&c) != "flex" || !super::needs_capture(&c) {
            continue;
        }
        let page = page(&c);
        let reads = browser.measure(std::slice::from_ref(&page)).unwrap();
        let scrollers: Vec<_> = c
            .nodes
            .iter()
            .map(|n| n.id)
            .filter(|id| reads[0][id].minimum.is_some())
            .collect();
        let read = inspect(directory.path(), &item_owners(&c), &scrollers);
        let boxes = boxes(&c, &reads[0], &read);
        let capture = Capture {
            binding: digest(&page),
            boxes,
        };
        capture.check_source(&entry.id, &c);
        writeln!(
            output,
            "{}\t{:016x}\t{}",
            entry.id,
            capture.binding,
            serde_json::to_string(&capture.boxes).unwrap()
        )
        .unwrap();
    }
    if std::env::var("EXACT_FIXTURE_CAPTURE").as_deref() == Ok("1") {
        crate::floor::write(&path(), &output);
    } else {
        assert_eq!(output, std::fs::read_to_string(path()).unwrap());
    }
}

#[test]
fn the_anonymous_item_has_its_own_measured_border() {
    let ports = include_str!("../../cases/browser_flex.cases");
    let row = ports
        .lines()
        .find(|line| line.starts_with(r#"["18/display:flex;align-items:center","#))
        .unwrap();
    let mut case = corpus::rust_case(row);
    let id = "browser_flex.rs/18/display:flex;align-items:center";
    let capture = super::load().remove(id).unwrap().bind(id, &case);
    // Even a full set of authored boxes still needs the anonymous border.
    case.expected = capture
        .boxes
        .iter()
        .map(|b| (b.0, std::array::from_fn(|i| b.1.get(i).copied())))
        .collect();
    assert!(super::needs_capture(&case));
    case.geometry = Some(capture);
    assert_eq!(crate::engine::evaluate(&case, 0.), crate::Outcome::Matched);
    let owner = case
        .geometry
        .as_mut()
        .unwrap()
        .boxes
        .iter_mut()
        .find(|b| b.0 == 2)
        .unwrap();
    owner.3.as_mut().unwrap()[2] += 1.;
    assert_eq!(
        crate::engine::evaluate(&case, 0.),
        crate::Outcome::Differs("#2 item width expected 11 got 10".into())
    );
    let capture = case.geometry.as_mut().unwrap();
    capture.boxes.iter_mut().find(|b| b.0 == 2).unwrap().3 = None;
    assert_eq!(
        crate::engine::evaluate(&case, 0.),
        crate::Outcome::Differs("#2 unexpected anonymous item".into())
    );
}

/// A fixture the source left partial, with neither #2's rectangle nor its
/// port recorded, matches on its captured fields alone. Moving the captured
/// rectangle or port by one layout unit is a difference.
#[test]
fn a_captured_flex_box_moved_one_layout_unit_differs() {
    let declarations = "display:flex;align-items:center;padding-bottom:20px;overflow:auto";
    let row = include_str!("../../cases/browser_flex.cases")
        .lines()
        .find(|line| line.starts_with(&format!(r#"["104/{declarations}","#)))
        .unwrap();
    let mut case = corpus::rust_case(row);
    let id = format!("browser_flex.rs/104/{declarations}");
    assert!(matches!(
        crate::engine::evaluate(&case, 0.),
        crate::Outcome::Partial(why) if why.contains("unrecorded #1 (all edges), #2 (all edges), #2 scrollport")
    ));
    case.geometry = Some(super::load().remove(&id).unwrap().bind(&id, &case));
    assert_eq!(crate::engine::evaluate(&case, 0.), crate::Outcome::Matched);
    let unit = 1. / 64.;
    let mut moved = |edit: &dyn Fn(&mut BoxReading, f64), why: &str| {
        let geometry = case.geometry.as_mut().unwrap();
        let owner = geometry.boxes.iter_mut().find(|b| b.0 == 2).unwrap();
        edit(owner, unit);
        let outcome = crate::engine::evaluate(&case, 0.);
        let geometry = case.geometry.as_mut().unwrap();
        edit(geometry.boxes.iter_mut().find(|b| b.0 == 2).unwrap(), -unit);
        assert_eq!(outcome, crate::Outcome::Differs(why.into()));
        assert_eq!(crate::engine::evaluate(&case, 0.), crate::Outcome::Matched);
    };
    moved(
        &|b, by| b.1[0] += by,
        "#2 browser x expected 0.015625 got 0",
    );
    moved(
        &|b, by| b.2.as_mut().unwrap().0[2] += by,
        "#2 scrollport width expected 100.015625 got 100",
    );
    let mut large = RecordedCase::default();
    large.nodes.push(Node::view(
        1,
        None,
        "width:262144px;height:20px;overflow:hidden".into(),
    ));
    let frames = crate::engine::frames(&large).unwrap();
    let frame = frames.fixture_box(1);
    let mut capture = Capture {
        binding: 0,
        boxes: vec![BoxReading(1, frame.rect.unwrap(), frame.scroll, None, None)],
    };
    assert_eq!(
        capture.compare(&frames, &mut Default::default()),
        crate::Outcome::Matched
    );
    capture.boxes[0].2.as_mut().unwrap().0[2] += unit;
    assert_eq!(
        capture.compare(&frames, &mut Default::default()),
        crate::Outcome::Differs("#1 scrollport width expected 262144.015625 got 262144".into())
    );
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn fractional_client_width_keeps_its_layout_units() {
    let directory = tempfile::tempdir().unwrap();
    let mut browser =
        Browser::in_directory(&["--fixture-viewport"], Some(directory.path())).unwrap();
    let mut case = RecordedCase::default();
    case.nodes.push(Node::view(
        1,
        None,
        "display:flex;width:100.25px;height:20px;overflow:hidden".into(),
    ));
    let reads = browser.measure(&[page(&case)]).unwrap();
    let inspected = inspect(directory.path(), &[], &[1]);
    assert_eq!(inspected.ports[&1][2], 100.);
    let capture = boxes(&case, &reads[0], &inspected);
    assert_eq!(capture[0].2.unwrap().0[2], 100.25);
}
