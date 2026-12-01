//! Supplementary browser fields for an incomplete source assertion.
use super::{
    agreements::{self, Field, Fields, Judge},
    corpus::{self, RecordedCase},
    departures::digest,
    engine::Frames,
    Available, ComparisonRule, Outcome,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt::Write,
    path::{Path, PathBuf},
};

const SCRIPT: &str = concat!(
    include_str!("../../fixture-geometry.mjs"),
    include_str!("../../browser-page.mjs")
);
type Port = ([f64; 4], [f64; 2]);

#[derive(Serialize, Deserialize)]
pub struct BoxReading(u32, [f64; 4], Option<Port>);

pub struct Capture {
    binding: u64,
    boxes: Vec<BoxReading>,
}

fn path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixture-geometry.tsv")
}

fn input(case: &RecordedCase) -> String {
    let offer = case.offer.map(|axis| match axis {
        Available::Definite(value) => value.to_f64(),
        _ => panic!("a measured viewport needs a definite offer"),
    });
    let nodes: Vec<_> = case.nodes.iter().map(|n| {
        let native = case.native.get(&n.id);
        let props = native.map(|s| s.properties()).unwrap_or_default();
        serde_json::json!({"id":n.id,"parent":n.parent,"kind":n.kind,"css":n.css,"text":n.text,
            "intrinsic":native.and_then(|s|s.intrinsic),"viewBox":props.str(exact_kernel::PropId::ViewBox),
            "popover":case.hosts.top_layer.contains_key(&n.id)})
    }).collect();
    serde_json::json!({"nodes":nodes,"offer":offer}).to_string()
}

// These fixtures record border boxes and sometimes scroll extents. A
// scrolling box still lacks a measured port even when its rectangle is complete.
fn needs_capture(case: &RecordedCase) -> bool {
    matches!(super::engine::context(case), "block" | "replaced")
        && case.nodes.iter().any(|node| {
            let frame = case.expected.iter().find(|(id, _)| *id == node.id);
            if frame.is_none_or(|(_, edges)| edges[..4].iter().any(Option::is_none)) {
                return true;
            }
            let overflow = node
                .css
                .split(';')
                .filter(|d| {
                    matches!(
                        d.split_once(':'),
                        Some(("overflow" | "overflow-x" | "overflow-y", _))
                    )
                })
                .collect::<Vec<_>>()
                .join(";");
            super::style::compute_for_node(
                &overflow,
                None,
                &mut Default::default(),
                super::style::default_overflow(&node.kind),
            )
            .expect("source overflow")
            .style
            .is_scroll_container()
        })
}

impl Capture {
    pub fn bind(self, id: &str, case: &RecordedCase) -> Self {
        assert_eq!(self.binding, digest(&input(case)), "recapture {id}");
        let mut nodes: Vec<_> = case.nodes.iter().map(|n| n.id).collect();
        let mut captured: Vec<_> = self.boxes.iter().map(|b| b.0).collect();
        nodes.sort_unstable();
        captured.sort_unstable();
        assert_eq!(
            nodes, captured,
            "{id}: capture must name every box exactly once"
        );
        self
    }

    fn check_source(&self, fixture: &str, case: &RecordedCase) -> (usize, usize) {
        let boxes: BTreeMap<_, _> = self.boxes.iter().map(|b| (b.0, b)).collect();
        let (mut rectangles, mut extents) = (0, 0);
        for (id, edges) in &case.expected {
            let BoxReading(_, rect, scroll) = boxes[id];
            for (axis, recorded) in edges[..4].iter().enumerate() {
                let Some(want) = recorded else { continue };
                let origin = case
                    .relative_pair
                    .filter(|&(child, _)| child == *id && axis < 2)
                    .map_or(0., |(_, parent)| boxes[&parent].1[axis]);
                assert_eq!(
                    rect[axis] - origin,
                    *want,
                    "{fixture} #{id} {}",
                    agreements::EDGES[axis]
                );
                rectangles += 1;
            }
            for (axis, recorded) in edges[4..].iter().enumerate() {
                let Some(want) = recorded else { continue };
                if case.raw_content.contains(id) {
                    continue;
                }
                let (_, getters) = scroll.as_ref().unwrap_or_else(|| {
                    panic!("{fixture} #{id} has a recorded extent but no captured scrollport")
                });
                assert_eq!(
                    getters[axis],
                    want.round(),
                    "{fixture} #{id} {}",
                    agreements::EDGES[4 + axis]
                );
                extents += 1;
            }
        }
        (rectangles, extents)
    }

    pub fn compare(&self, frames: &Frames, fields: &mut Fields) -> Outcome {
        let mut judge = Judge::new(fields);
        for BoxReading(id, rect, scroll) in &self.boxes {
            let frame = frames.fixture_box(*id);
            judge.compare(
                ComparisonRule::Exact,
                *id,
                0,
                Field::BrowserFrameCount,
                1.,
                Some(frame.count as f64),
            );
            for (i, &want) in rect.iter().enumerate() {
                judge.compare(
                    ComparisonRule::Exact,
                    *id,
                    0,
                    agreements::BROWSER_RECT[i],
                    want,
                    frame.rect.map(|r| r[i]),
                );
            }
            judge.compare(
                ComparisonRule::Exact,
                *id,
                0,
                Field::BrowserScrollPresence,
                u8::from(scroll.is_some()).into(),
                Some(u8::from(frame.scroll.is_some()).into()),
            );
            if let Some((port, extents)) = scroll {
                for (i, &want) in port.iter().enumerate() {
                    judge.compare(
                        ComparisonRule::Exact,
                        *id,
                        0,
                        agreements::PORT[i],
                        want,
                        frame.scroll.map(|(p, _)| p[i]),
                    );
                }
                for (i, &want) in extents.iter().enumerate() {
                    judge.compare(
                        ComparisonRule::Exact,
                        *id,
                        0,
                        [Field::ScrollWidth, Field::ScrollHeight][i],
                        want,
                        frame.scroll.map(|(_, e)| e[i].round()),
                    );
                }
            }
        }
        judge.finish()
    }
}

pub fn load() -> BTreeMap<String, Capture> {
    let text = std::fs::read_to_string(path()).unwrap();
    let mut lines = text.lines();
    assert_eq!(
        lines.next().unwrap(),
        format!("# fixture-geometry.mjs {:016x}", digest(SCRIPT))
    );
    let mut captures = BTreeMap::new();
    for row in lines {
        let mut fields = row.splitn(3, '\t');
        let id = fields.next().unwrap();
        let binding = u64::from_str_radix(fields.next().unwrap(), 16).unwrap();
        let boxes = serde_json::from_str(fields.next().unwrap()).unwrap();
        assert!(
            captures
                .insert(id.to_owned(), Capture { binding, boxes })
                .is_none(),
            "{id}: duplicate capture"
        );
    }
    captures
}

#[test]
#[ignore = "requires the pinned browser"]
fn browser_completes_the_source_geometry() {
    use std::{
        io::Write as _,
        process::{Command, Stdio},
    };
    let mut docs = Vec::new();
    for entry in corpus::inventory() {
        let case = match entry.input {
            corpus::Input::Rust(line) => corpus::rust_case(&line),
            corpus::Input::Fixture(line, v) => corpus::fixture(&entry.file, &line, v),
            _ => continue,
        };
        if needs_capture(&case) {
            docs.push((entry.id, input(&case)));
        }
    }
    let mut output = format!("# fixture-geometry.mjs {:016x}\n", digest(SCRIPT));
    for batch in docs.chunks(24) {
        let inputs = batch
            .iter()
            .map(|(_, i)| i.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let mut child = Command::new("bun")
            .arg(path().with_file_name("fixture-geometry.mjs"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("[{inputs}]").as_bytes())
            .unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "browser failed for {}", batch[0].0);
        let captures: Vec<Vec<BoxReading>> = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(captures.len(), batch.len());
        for ((id, input), boxes) in batch.iter().zip(captures) {
            writeln!(
                output,
                "{id}\t{:016x}\t{}",
                digest(input),
                serde_json::to_string(&boxes).unwrap()
            )
            .unwrap();
        }
    }
    if std::env::var("EXACT_FIXTURE_CAPTURE").as_deref() == Ok("1") {
        super::floor::write(&path(), &output);
    } else {
        assert_eq!(
            output,
            std::fs::read_to_string(path()).unwrap(),
            "remeasure the source geometry"
        );
    }
}

#[test]
fn the_completed_boxes_keep_the_source_fields() {
    let mut captures = load();
    let mut counts = (0, 0, 0);
    for entry in corpus::inventory() {
        let case = match entry.input {
            corpus::Input::Rust(line) => corpus::rust_case(&line),
            corpus::Input::Fixture(line, v) => corpus::fixture(&entry.file, &line, v),
            _ => continue,
        };
        let capture = captures.remove(&entry.id);
        assert_eq!(capture.is_some(), needs_capture(&case), "{}", entry.id);
        if let Some(capture) = capture {
            let (rectangles, extents) = capture
                .bind(&entry.id, &case)
                .check_source(&entry.id, &case);
            counts.0 += 1;
            counts.1 += rectangles;
            counts.2 += extents;
        }
    }
    assert!(captures.is_empty());
    eprintln!(
        "{} captures compared directly with {} rectangle fields and {} scroll extents",
        counts.0, counts.1, counts.2
    );
}

#[test]
fn the_browser_and_the_source_each_refuse_a_changed_field() {
    let source = include_str!("../../cases/browser_replaced.cases");
    let line = source
        .lines()
        .find(|line| line.starts_with("[\"428/canvas bare\""))
        .unwrap();
    let mut case = corpus::rust_case(line);
    let id = "browser_replaced.rs/428/canvas bare";
    let mut capture = load().remove(id).unwrap().bind(id, &case);
    assert!(matches!(
        super::engine::evaluate(&case, 0.),
        Outcome::Partial(_)
    ));
    capture.boxes[0].1[3] += 1.;
    case.geometry = Some(capture);
    assert!(
        matches!(super::engine::evaluate(&case,0.),Outcome::Differs(why) if why.contains("#1 browser height"))
    );
    case.geometry.as_mut().unwrap().boxes[0].1[3] -= 1.;
    assert_eq!(super::engine::evaluate(&case, 0.), Outcome::Matched);
    case.expected[0].1[2] = Some(299.);
    assert!(
        matches!(super::engine::evaluate(&case,0.),Outcome::Differs(why) if why.contains("#2 width"))
    );
}
