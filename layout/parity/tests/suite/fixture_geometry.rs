//! Supplementary browser fields for an incomplete source assertion.
use super::scroll_size::{self, Recorded, Site};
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
#[path = "flex_geometry.rs"]
pub(crate) mod flex;

pub(super) type Port = ([f64; 4], [f64; 2]);

#[derive(Serialize, Deserialize)]
pub struct BoxReading(
    pub(super) u32,
    pub(super) [f64; 4],
    pub(super) Option<Port>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub(super) Option<[f64; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub(super) Option<[f64; 2]>,
);

pub struct Capture {
    pub(super) binding: u64,
    pub(super) boxes: Vec<BoxReading>,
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
            "intrinsic":native.and_then(|s|s.intrinsic),"viewBox":props.str(exact_kernel_style::PropId::ViewBox),
            "popover":case.hosts.top_layer.contains_key(&n.id)})
    }).collect();
    serde_json::json!({"nodes":nodes,"offer":offer}).to_string()
}

// These fixtures record border boxes and sometimes scroll extents. A
// scrolling box still lacks a measured port even when its rectangle is complete.
fn needs_capture(case: &RecordedCase) -> bool {
    let context = super::engine::context(case);
    matches!(context, "block" | "replaced" | "flex")
        && case.nodes.iter().any(|node| {
            let frame = case.expected.iter().find(|(id, _)| *id == node.id);
            let missing_item = context == "flex"
                && flex::has_text_item(node)
                && case
                    .anonymous
                    .get(&node.id)
                    .is_none_or(|a| a.item.is_none());
            if missing_item || frame.is_none_or(|(_, edges)| edges[..4].iter().any(Option::is_none))
            {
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
        let binding = if super::engine::context(case) == "flex" {
            assert!(
                flex::item_owners(case).into_iter().eq(self
                    .boxes
                    .iter()
                    .filter(|b| b.3.is_some())
                    .map(|b| b.0)),
                "{id}: recapture every anonymous item"
            );
            flex::binding(case)
        } else {
            digest(&input(case))
        };
        assert_eq!(self.binding, binding, "recapture {id}");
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

    pub(super) fn check_source(&self, fixture: &str, case: &RecordedCase) -> (usize, usize) {
        let boxes: BTreeMap<_, _> = self.boxes.iter().map(|b| (b.0, b)).collect();
        let (mut rectangles, mut extents) = (0, 0);
        for (id, edges) in &case.expected {
            let BoxReading(_, rect, scroll, _, _) = boxes[id];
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
                // The captured getter is the browser's reading of the
                // recording's own document: the recording agrees with it
                // when one of the layout units it stands for reads so.
                let read = getters[axis];
                let reads = read.fract() == 0. && {
                    let read = read as i64;
                    let verdicts = scroll_size::judge(
                        Site::FixtureSource,
                        Recorded::Extent(*want),
                        read * scroll_size::UNIT,
                        Some(read),
                    );
                    verdicts.scroll == scroll_size::Scroll::Agrees
                };
                assert!(
                    reads,
                    "{fixture} #{id} {}: recorded {want}, browser getter {read}",
                    agreements::EDGES[4 + axis]
                );
                extents += 1;
            }
        }
        for (&id, source) in &case.anonymous {
            let Some(want) = source.item else { continue };
            let BoxReading(_, _, _, Some(mut item), origin) = boxes[&id] else {
                continue;
            };
            let [x, y] = origin.expect("capture the anonymous item owner's content origin");
            item[0] -= x;
            item[1] -= y;
            assert_eq!(item, want, "{fixture} #{id} anonymous item");
            rectangles += 4;
        }
        (rectangles, extents)
    }

    pub fn compare(&self, frames: &Frames, fields: &mut Fields) -> Outcome {
        let mut judge = Judge::new(fields);
        for BoxReading(id, rect, scroll, item, _) in &self.boxes {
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
                judge.captured(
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
                    judge.captured(
                        *id,
                        0,
                        agreements::PORT[i],
                        want,
                        frame.scroll.map(|(p, _)| p[i]),
                    );
                }
                for (i, &want) in extents.iter().enumerate() {
                    let field = [Field::ScrollWidth, Field::ScrollHeight][i];
                    let Some((_, got)) = frame.scroll else {
                        judge.compare(ComparisonRule::Exact, *id, 0, field, want, None);
                        continue;
                    };
                    // A captured getter is an integer, compared as one.
                    assert_eq!(
                        want.fract(),
                        0.,
                        "#{id} {field}: a getter reads whole pixels"
                    );
                    let extent =
                        scroll_size::units(got[i]).expect("an engine extent is on the grid");
                    let verdicts = scroll_size::judge(
                        Site::FixtureGetter,
                        Recorded::Getter(want as i64),
                        extent,
                        None,
                    );
                    let difference = || {
                        let got = scroll_size::getter(extent);
                        format!("#{id} {field} expected {want} got {got}")
                    };
                    assert!(judge.scroll((*id, 0, field), verdicts, difference));
                }
            }
            let got = frames.fixture_item(*id);
            if item.is_none() && got.is_some() {
                judge
                    .difference
                    .get_or_insert_with(|| format!("#{id} unexpected anonymous item"));
            }
            if let Some(rect) = item {
                // Source item coordinates use the content origin. The
                // independent observation uses page coordinates at index 1.
                for (i, &want) in rect.iter().enumerate() {
                    judge.captured(*id, 1, agreements::ITEM[i], want, got.map(|r| r[i]));
                }
            }
        }
        judge.finish()
    }
}

pub fn load() -> BTreeMap<String, Capture> {
    let mut captures = BTreeMap::new();
    for (path, header) in [
        (
            path(),
            format!("# fixture-geometry.mjs {:016x}", digest(SCRIPT)),
        ),
        (flex::path(), flex::header()),
    ] {
        let text = std::fs::read_to_string(path).unwrap();
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some(header.as_str()));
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
        if super::engine::context(&case) != "flex" && needs_capture(&case) {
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

/// A captured `scrollWidth` is a getter integer. The supplementary-fixture
/// judge used to narrow both getters to binary32, where 16,777,216 and
/// 16,777,217 are one value and the field was kept; it now compares the
/// integers and refuses. A getter reading has no finer extent, so no
/// off-grid midpoint can be recorded here.
#[test]
fn the_fixture_judge_compares_getter_integers() {
    use super::Node;
    let case = super::Case {
        nodes: vec![
            Node::view(
                1,
                None,
                "display:flex;width:220px;height:110px;overflow:auto".into(),
            ),
            Node::view(
                2,
                Some(1),
                "width:16777216px;height:10px;flex-shrink:0".into(),
            ),
            Node::view(3, Some(1), "width:1px;height:10px;flex-shrink:0".into()),
        ],
        ..Default::default()
    };
    let frames = super::engine::frames(&case).unwrap();
    let frame = frames.fixture_box(1);
    let (port, extents) = frame.scroll.unwrap();
    assert_eq!(extents[0], 16_777_217.);
    let capture = |width| Capture {
        binding: 0,
        boxes: vec![BoxReading(
            1,
            frame.rect.unwrap(),
            Some((port, [width, extents[1]])),
            None,
            None,
        )],
    };
    let mut earlier = Fields::default();
    let mut judge = Judge::new(&mut earlier);
    let field = Field::ScrollWidth;
    judge.compare(
        ComparisonRule::Exact,
        1,
        0,
        field,
        16_777_216.,
        Some(16_777_217.),
    );
    assert_eq!(judge.finish(), Outcome::Matched);
    assert!(earlier.contains(1, 0, "scroll width"));
    let mut fields = Fields::default();
    assert_eq!(
        capture(16_777_217.).compare(&frames, &mut fields),
        Outcome::Matched
    );
    assert!(fields.contains(1, 0, "scroll width"));
    let mut fields = Fields::default();
    assert_eq!(
        capture(16_777_216.).compare(&frames, &mut fields),
        Outcome::Differs("#1 scroll width expected 16777216 got 16777217".into())
    );
    assert!(!fields.contains(1, 0, "scroll width"));
}

/// The source check reads a recorded extent through the one comparison,
/// with the captured getter as the browser's reading of the recording's own
/// document. A recorded 68.4843978881836 px lies between 68.484375 and
/// 68.5 px, which read 68 and 69: the pinned browser reads 69, and either is
/// the recording's. Rounding the recording itself refused 69; 67 and 70 are
/// neither.
#[test]
fn the_source_check_reads_a_recorded_extent_by_the_comparison() {
    let mut case = RecordedCase::default();
    case.nodes.push(super::Node::view(1, None, String::new()));
    let mut edges = [None; 6];
    edges[4] = Some(68.484_397_888_183_6);
    case.expected.push((1, edges));
    for (getter, reads) in [(67., false), (68., true), (69., true), (70., false)] {
        let capture = Capture {
            binding: 0,
            boxes: vec![BoxReading(
                1,
                [0.; 4],
                Some(([0.; 4], [getter, 0.])),
                None,
                None,
            )],
        };
        let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            capture.check_source("source", &case)
        }));
        assert_eq!(checked.ok(), reads.then_some((0, 1)), "{getter}");
    }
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

#[test]
fn the_source_item_is_measured_from_the_owners_content_origin() {
    let mut case = RecordedCase::default();
    case.anonymous.insert(
        1,
        crate::Anonymous {
            item: Some([5., 2., 10., 8.]),
            line_y: None,
        },
    );
    let capture = Capture {
        binding: 0,
        boxes: vec![BoxReading(
            1,
            [7., 8., 50., 20.],
            None,
            Some([17., 13., 10., 8.]),
            Some([12., 11.]),
        )],
    };
    assert_eq!(capture.check_source("item", &case), (4, 0));
    case.anonymous.get_mut(&1).unwrap().item.as_mut().unwrap()[2] = 11.;
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || capture.check_source("item", &case)
    ))
    .is_err());
}
