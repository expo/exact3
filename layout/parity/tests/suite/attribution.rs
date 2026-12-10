//! Attribution of recorded differences by the pinned browser. A generated
//! world's turn is drawn as its page (`departures::page`), measured by the
//! pinned browser (`attribution.mjs`) and compared three ways: browser with
//! solver, browser with recording, and solver with recording (the ledger's
//! difference). A differing case is `departs` when the browser agrees with
//! the solver and not the recording, `solver` when it agrees with the
//! recording and not the solver, `neither` when it agrees with neither, and
//! `unattributable` when the page cannot tell them apart. The browser's
//! scroll getters round the extent to a whole pixel, a half going up, and the
//! ledger compares a scroll size the same way. A box with no client rectangle (`display: none`) agrees with
//! a zero size anywhere. `attribution.tsv` stores a row a case with the
//! page's digest; the replay refuses a row whose page or difference changed.
pub use super::departures::{reads, Reading, Side};
use super::{departures, document, engine, generated, Case, Outcome};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

/// One element's measurement: border box from the page origin, scroll size
/// in whole pixels, computed border widths (top, right, bottom, left) and
/// the number of client rectangles (a box the columns divide has several,
/// and its border box is their union).
#[derive(Clone, Debug, PartialEq)]
pub struct Measured {
    pub frame: Option<[f64; 4]>,
    pub scroll: [f64; 2],
    pub minimum: Option<[f64; 2]>,
    pub offset: Option<[f64; 2]>,
    pub border: [f64; 4],
    pub rects: usize,
    pub pieces: Vec<[f64; 4]>,
}

impl Measured {
    pub fn scroll_reading(&self, axis: usize) -> Reading {
        let border = if axis == 0 {
            self.border[3]
        } else {
            self.border[0]
        };
        Reading::WholePixel(self.offset.map(|o| (o[axis] + border).rem_euclid(1.)))
    }
}

pub struct Browser {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Browser {
    pub fn start() -> Result<Self, String> {
        Self::with_args(&[])
    }

    pub(super) fn with_args(args: &[&str]) -> Result<Self, String> {
        Self::in_directory(args, None)
    }

    pub(super) fn in_directory(args: &[&str], directory: Option<&Path>) -> Result<Self, String> {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("attribution.mjs");
        let mut command = Command::new("bun");
        if let Some(directory) = directory {
            command
                .env("TMPDIR", directory)
                .env("TEMP", directory)
                .env("TMP", directory);
        }
        let mut child = command
            .arg(script)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("start Bun for the pinned browser: {e}"))?;
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut browser = Self {
            child,
            input,
            output,
        };
        match browser.line()?.as_str() {
            "ready" => Ok(browser),
            other => Err(format!("unexpected browser startup response {other:?}")),
        }
    }

    fn line(&mut self) -> Result<String, String> {
        let mut line = String::new();
        let n = self
            .output
            .read_line(&mut line)
            .map_err(|e| format!("read browser: {e}"))?;
        if n == 0 {
            return Err("browser exited before replying; see its diagnostic".into());
        }
        Ok(line.trim_end().to_owned())
    }

    pub(super) fn sticky(&mut self, cases: Vec<Value>) -> Vec<String> {
        writeln!(
            self.input.as_mut().unwrap(),
            "{}",
            serde_json::json!({"sticky": cases})
        )
        .unwrap();
        serde_json::from_str(&self.line().unwrap()).unwrap()
    }

    pub(super) fn fragments(&mut self, page: &str) -> Vec<(u32, Vec<[f64; 4]>)> {
        let request = serde_json::json!({"pages": [page], "fragments": true});
        writeln!(self.input.as_mut().unwrap(), "{request}").unwrap();
        let [rectangles] = serde_json::from_str(&self.line().unwrap()).unwrap();
        rectangles
    }

    pub(super) fn text_ranges(&mut self, pages: &[String], box_id: u32) -> Vec<Vec<Vec<[f64; 4]>>> {
        let request = serde_json::json!({"pages": pages, "textRanges": box_id});
        writeln!(self.input.as_mut().unwrap(), "{request}").unwrap();
        serde_json::from_str(&self.line().unwrap()).unwrap()
    }

    /// Each page's elements by node id.
    pub fn measure(&mut self, pages: &[String]) -> Result<Vec<HashMap<u32, Measured>>, String> {
        self.measure_advances(pages, false)
    }

    fn measure_advances(
        &mut self,
        pages: &[String],
        full: bool,
    ) -> Result<Vec<HashMap<u32, Measured>>, String> {
        let input = self.input.as_mut().unwrap();
        let request = serde_json::json!({ "pages": pages, "fullAdvance": full });
        writeln!(input, "{request}").map_err(|e| format!("write browser request: {e}"))?;
        let reply: Value = serde_json::from_str(&self.line()?)
            .map_err(|e| format!("invalid browser response: {e}"))?;
        if let Some(reason) = reply.get("error").and_then(Value::as_str) {
            return Err(reason.to_owned());
        }
        let pages_out = reply.as_array().ok_or("browser returned no page list")?;
        if pages_out.len() != pages.len() {
            return Err(format!(
                "browser returned {} of {} pages",
                pages_out.len(),
                pages.len()
            ));
        }
        let numbers = |v: &Value, n: usize| -> Result<Vec<f64>, String> {
            let list = v.as_array().ok_or("a measured field is not a list")?;
            let out: Option<Vec<f64>> = list.iter().map(Value::as_f64).collect();
            out.filter(|o| o.len() == n)
                .ok_or_else(|| format!("a measured field needs {n} numbers"))
        };
        pages_out
            .iter()
            .map(|page| {
                let boxes = page.as_array().ok_or("browser returned no box list")?;
                boxes
                    .iter()
                    .map(|b| {
                        let id = b["id"].as_u64().ok_or("a measured box has no id")? as u32;
                        let frame = match &b["f"] {
                            Value::Null => None,
                            f => Some(numbers(f, 4)?.try_into().unwrap()),
                        };
                        let offset =
                            match b.get("o").ok_or("a measured box needs an offset field")? {
                                Value::Null => None,
                                o => Some(numbers(o, 2)?.try_into().unwrap()),
                            };
                        let scroll = numbers(&b["s"], 2)?.try_into().unwrap();
                        let border = numbers(&b["b"], 4)?.try_into().unwrap();
                        let rects = b["r"].as_u64().ok_or("a measured box has no count")?;
                        Ok((
                            id,
                            Measured {
                                frame,
                                minimum: match b.get("minimum").ok_or("missing scroll minimum")? {
                                    Value::Null => None,
                                    v => Some(numbers(v, 2)?.try_into().unwrap()),
                                },
                                scroll,
                                offset,
                                border,
                                rects: rects as usize,
                                pieces: serde_json::from_value(b["pieces"].clone())
                                    .map_err(|e| e.to_string())?,
                            },
                        ))
                    })
                    .collect()
            })
            .collect()
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.wait();
    }
}

/// The values one side gives a node: border box, extents and, for a scroll
/// container, its port (`None` when the side published none).
#[derive(Clone, Debug)]
pub struct Values {
    pub pieces: Vec<[f64; 4]>,
    pub frame: [Option<f64>; 4],
    pub extents: [Option<f64>; 2],
    pub port: Option<[f64; 4]>,
    pub origin: Option<[f64; 2]>,
}

const BOX: [&str; 4] = ["x", "y", "width", "height"];
const EXTENTS: [&str; 2] = ["content-width", "content-height"];
const PORT: [&str; 4] = [
    "scrollport x",
    "scrollport y",
    "scrollport width",
    "scrollport height",
];

/// What the page reads of a case: every disagreement between the browser
/// and one side, in node order (`#id field browser B side V`), and the
/// fields the page does not read.
#[derive(Debug, Default, PartialEq)]
pub struct Compared {
    pub disagreements: Vec<String>,
    pub unresolved: Vec<String>,
}

/// Compares every field the page reads. `scrollers` are the boxes the
/// input's computed overflow makes scroll containers: each has a port to
/// compare, and a side that publishes none disagrees. A box with no client
/// rectangle (`display: none`) agrees with a zero size, and its position is
/// unresolved. For a divided box each side must supply the observed rectangles. Scroll minima are reachable element offsets at scale one.
pub fn compare(
    order: &[u32],
    browser: &HashMap<u32, Measured>,
    values: &HashMap<u32, Values>,
    scrollers: &HashSet<u32>,
    side: Side,
    name: &str,
) -> Compared {
    let mut out = Compared::default();
    for id in order {
        let Some(b) = browser.get(id) else {
            out.disagreements
                .push(format!("#{id} absent from the page"));
            continue;
        };
        let Some(v) = values.get(id) else {
            out.disagreements
                .push(format!("#{id} absent from the {name}"));
            continue;
        };
        let mut differ = |field: &str, browser: f64, value: Option<f64>| {
            out.disagreements.push(format!(
                "#{id} {field} browser {browser} {name} {}",
                value.map_or("absent".into(), |v| v.to_string())
            ))
        };
        let scroller = scrollers.contains(id);
        if b.rects > 1 && b.pieces.len() != b.rects {
            differ(
                "measured rectangles",
                b.rects as f64,
                Some(b.pieces.len() as f64),
            );
        }
        if b.rects > 1 || !v.pieces.is_empty() {
            let count = v.pieces.len().max(1);
            if b.rects != count {
                differ("fragments", b.rects as f64, Some(count as f64));
            }
            for (i, (observed, published)) in b.pieces.iter().zip(&v.pieces).enumerate() {
                for axis in 0..4 {
                    if !reads(observed[axis], published[axis], Reading::Exact, side) {
                        differ(
                            &format!("fragment {i} {}", BOX[axis]),
                            observed[axis],
                            Some(published[axis]),
                        );
                    }
                }
            }
        }
        match (b.frame, b.rects) {
            (None, _) => {
                for i in 2..4 {
                    if v.frame[i] != Some(0.) {
                        differ(BOX[i], 0., v.frame[i]);
                    }
                }
                out.unresolved
                    .push(format!("#{id} position (no client rectangle)"));
            }
            (Some(frame), 1) => {
                for i in 0..4 {
                    if !v.frame[i].is_some_and(|value| reads(frame[i], value, Reading::Exact, side))
                    {
                        differ(BOX[i], frame[i], v.frame[i]);
                    }
                }
                if scroller {
                    let [top, right, bottom, left] = b.border;
                    let port = [left, top, frame[2] - left - right, frame[3] - top - bottom];
                    match v.port {
                        Some(values) => {
                            for i in 0..4 {
                                if !reads(port[i], values[i], Reading::Exact, side) {
                                    differ(PORT[i], port[i], Some(values[i]));
                                }
                            }
                        }
                        None => differ("scrollport", port[2], None),
                    }
                }
            }
            _ => {
                if scroller {
                    out.unresolved
                        .push(format!("#{id} scrollport (fragmented)"));
                    if v.port.is_none() {
                        differ("scrollport count", 1., None);
                    }
                }
            }
        }
        if scroller {
            if let Some(minimum) = b.minimum {
                for (axis, field) in ["overflow x", "overflow y"].into_iter().enumerate() {
                    let origin = v.origin.map(|o| o[axis]);
                    if !origin
                        .is_some_and(|n| reads(minimum[axis], n, Reading::MinimumOffset, side))
                    {
                        differ(field, minimum[axis], origin);
                    }
                }
            } else {
                out.unresolved.push(format!("#{id} overflow origin"));
            }
        }
        for i in 0..2 {
            match v.extents[i] {
                Some(value) if reads(b.scroll[i], value, b.scroll_reading(i), side) => (),
                value => differ(EXTENTS[i], b.scroll[i], value),
            }
        }
    }
    out
}

/// A case's class, what the page read and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Attribution {
    pub class: &'static str,
    pub browser_solver: Vec<String>,
    pub browser_recording: Vec<String>,
    pub unresolved: Vec<String>,
    pub reason: String,
    /// A departure's `departures.tsv` row.
    pub departure: Option<String>,
    pub field: Option<(f64, Reading)>,
    pub text_control: String,
}

/// The recorded side's values: the recording's frames, with a scroll
/// container's port read as the ledger reads it (the border box less the
/// browser's borders).
pub fn recorded_values(
    expected: &super::Expected,
    scrollers: &HashSet<u32>,
    browser: &HashMap<u32, Measured>,
) -> HashMap<u32, Values> {
    expected
        .iter()
        .map(|(id, e)| {
            let port = scrollers.contains(id).then_some(()).and_then(|_| {
                let [top, right, bottom, left] = browser.get(id)?.border;
                Some([left, top, e[2]? - left - right, e[3]? - top - bottom])
            });
            let values = Values {
                pieces: Vec::new(),
                frame: [e[0], e[1], e[2], e[3]],
                extents: [e[4], e[5]],
                origin: port.map(|_| [0.; 2]),
                port,
            };
            (*id, values)
        })
        .collect()
}

pub fn solver_values(solved: &engine::Solved) -> HashMap<u32, Values> {
    solved
        .nodes
        .iter()
        .map(|(id, (e, port))| {
            let values = Values {
                pieces: solved.pieces.get(id).cloned().unwrap_or_default(),
                frame: [e[0], e[1], e[2], e[3]].map(Some),
                extents: [e[4], e[5]].map(Some),
                port: *port,
                origin: solved.scroll_origins.get(id).copied(),
            };
            (*id, values)
        })
        .collect()
}

/// The browser's reading of the ledger's differing field, or why the page
/// does not read it.
pub fn browser_value(
    difference: &str,
    browser: &HashMap<u32, Measured>,
) -> Result<(f64, Reading), &'static str> {
    let unparsed = "a difference the page cannot name";
    let rest = difference.split_once(" #").ok_or(unparsed)?.1;
    let (id, rest) = rest.split_once(' ').ok_or(unparsed)?;
    let field = rest.split(" expected ").next().ok_or(unparsed)?;
    let id: u32 = id.parse().map_err(|_| unparsed)?;
    measured_field(browser.get(&id).ok_or("a box absent from the page")?, field)
}

pub(super) fn measured_field(b: &Measured, field: &str) -> Result<(f64, Reading), &'static str> {
    if let Some((index, axis)) = fragment_field(field) {
        return b
            .pieces
            .get(index)
            .map(|r| (r[axis], Reading::Exact))
            .ok_or("an unmeasured fragment rectangle");
    }
    if field == "fragments" {
        return Ok((b.rects as f64, Reading::Exact));
    }
    if matches!(field, "overflow x" | "overflow y") {
        return b
            .minimum
            .map(|v| {
                (
                    v[usize::from(field == "overflow y")],
                    Reading::MinimumOffset,
                )
            })
            .ok_or("an overflow origin without a scrollable client rectangle");
    }
    if matches!(field, "content-width" | "content-height") {
        let axis = usize::from(field == "content-height");
        return Ok((b.scroll[axis], b.scroll_reading(axis)));
    }
    let Some(frame) = b.frame else {
        return match field {
            "width" | "height" => Ok((0., Reading::Exact)),
            "x" | "y" => {
                Err("a box with no client rectangle, whose position the page does not read")
            }
            _ => Err("a box with no client rectangle, whose scrollport the page does not read"),
        };
    };
    if b.rects > 1 {
        return Err("a box in several client rectangles, whose one frame the page does not read");
    }
    let [top, right, bottom, left] = b.border;
    let value = match field {
        "x" => frame[0],
        "y" => frame[1],
        "width" => frame[2],
        "height" => frame[3],
        "scrollport x" => left,
        "scrollport y" => top,
        "scrollport width" => frame[2] - left - right,
        "scrollport height" => frame[3] - top - bottom,
        _ => return Err("a field the page does not read"),
    };
    Ok((value, Reading::Exact))
}

pub(super) fn fragment_field(field: &str) -> Option<(usize, usize)> {
    let (index, axis) = field.strip_prefix("fragment ")?.split_once(' ')?;
    Some((
        index.parse().ok()?,
        BOX.iter().position(|&name| name == axis)?,
    ))
}

/// The two values of a ledger difference: the recording's and the solver's.
fn values(difference: &str) -> Option<(f64, f64)> {
    let (head, got) = difference.rsplit_once(" got ")?;
    let expected = head.rsplit_once(" expected ")?.1.parse().ok()?;
    Some((expected, got.parse().ok()?))
}

/// What the browser reads at the ledger's differing field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AtField {
    Unread(&'static str),
    Read {
        solver: bool,
        recording: bool,
        reading: Reading,
    },
}

pub fn at_field(difference: &str, browser: &HashMap<u32, Measured>) -> AtField {
    match (browser_value(difference, browser), values(difference)) {
        (Err(why), _) => AtField::Unread(why),
        (Ok(_), None) => AtField::Unread("a difference without two values"),
        (Ok((b, reading)), Some((recorded, solver))) => {
            let s = reads(b, solver, reading, Side::Solver);
            let r = reads(b, recorded, reading, Side::Recording);
            AtField::Read {
                solver: s,
                recording: r,
                reading,
            }
        }
    }
}

/// Classifies one measured turn. `difference` is the ledger's solver
/// against recording, `None` for a matched turn; `document` lists where the
/// page is not the recorded document. A difference departs only where the
/// browser agrees with the solver everywhere the page reads and, at the
/// differing field itself, reads the solver's value and not the
/// recording's: the same rule the ledger's departures apply.
pub fn classify(
    difference: Option<&str>,
    at_field: AtField,
    browser_solver: Compared,
    browser_recording: Compared,
    document: &[String],
) -> Attribution {
    let bs = !browser_solver.disagreements.is_empty();
    let br = !browser_recording.disagreements.is_empty();
    let (class, reason) = match (difference, bs, br, at_field) {
        (_, _, _, _) if !document.is_empty() => (
            "unfair",
            format!("the page is not the recorded document: {}", document[0]),
        ),
        (None, false, false, _) => ("fair", String::new()),
        (None, _, _, _) => (
            "unfair",
            "a matched turn the page does not reproduce".into(),
        ),
        (
            Some(_),
            false,
            _,
            AtField::Read {
                solver: true,
                recording: false,
                ..
            },
        ) => ("departs", String::new()),
        (Some(_), false, _, AtField::Unread(why)) => ("unattributable", why.to_owned()),
        (
            Some(_),
            false,
            _,
            AtField::Read {
                solver: true,
                recording: true,
                reading: Reading::WholePixel(_),
            },
        ) => (
            "unattributable",
            "both values of the differing scroll size fall in the browser's whole-pixel window"
                .into(),
        ),
        (
            Some(_),
            false,
            _,
            AtField::Read {
                solver: true,
                recording: true,
                reading: Reading::MinimumOffset,
            },
        ) => (
            "unattributable",
            "both overflow origins reach the same whole-pixel scroll offset".into(),
        ),
        (
            Some(_),
            false,
            _,
            AtField::Read {
                solver: true,
                recording: true,
                ..
            },
        ) => (
            "unattributable",
            "both values of the differing edge agree at the recording precision".into(),
        ),
        (Some(_), false, _, AtField::Read { solver: false, .. }) => (
            "unfair",
            "the field comparison and the complete measurement disagree on the solver".into(),
        ),
        (Some(_), true, false, _) => ("solver", String::new()),
        (Some(_), true, true, _) => ("neither", String::new()),
    };
    let mut unresolved = browser_solver.unresolved;
    unresolved.extend(browser_recording.unresolved);
    unresolved.sort();
    unresolved.dedup();
    Attribution {
        class,
        browser_solver: browser_solver.disagreements,
        browser_recording: browser_recording.disagreements,
        unresolved,
        reason,
        departure: None,
        field: None,
        text_control: "-".into(),
    }
}

/// The formatting context a box takes part in, with what it is.
pub fn role(case: &Case, id: u32) -> String {
    let node = |id: u32| case.nodes.iter().find(|n| n.id == id);
    let declared = |css: &str, name: &str| {
        css.split(';')
            .filter_map(|d| d.split_once(':'))
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.to_owned())
    };
    let Some(n) = node(id) else {
        return "absent".into();
    };
    let position = declared(&n.css, "position").unwrap_or_default();
    let parent = n.parent.and_then(node);
    let context = if position == "absolute" {
        "positioned".to_owned()
    } else {
        match parent {
            None => "root".into(),
            Some(p) => {
                let multicol = declared(&p.css, "column-count")
                    .is_some_and(|c| c != "0" && c != "auto")
                    || declared(&p.css, "column-width").is_some_and(|c| c != "auto");
                let display = declared(&p.css, "display").unwrap_or_else(|| "block".into());
                if multicol && display != "flex" && display != "grid" {
                    "column flow".into()
                } else {
                    format!("{display} child")
                }
            }
        }
    };
    let own = declared(&n.css, "display").unwrap_or_else(|| "block".into());
    let mut what = format!("{} {own}", n.kind);
    if declared(&n.css, "overflow-y").is_some_and(|o| o != "visible") || n.kind == "ScrollView" {
        what.push_str(" scroller");
    }
    if !n.text.is_empty() {
        what.push_str(" with text");
    }
    format!("{context}, {what}")
}

/// The cluster of a disagreement: the box's role, the field and the size
/// of the difference.
pub fn cluster(case: &Case, disagreement: &str) -> String {
    let mut words = disagreement.split(' ');
    let id: u32 = words
        .next()
        .and_then(|w| w.strip_prefix('#'))
        .and_then(|w| w.parse().ok())
        .unwrap_or(0);
    let rest: Vec<&str> = words.collect();
    let at = rest
        .iter()
        .position(|w| *w == "browser")
        .unwrap_or(rest.len());
    let field = rest[..at].join(" ");
    let number = |i: usize| rest.get(i).and_then(|w| w.parse::<f64>().ok());
    let size = match (number(at + 1), number(at + 3)) {
        (Some(b), Some(v)) if field == "fragments" || field == "scrollport count" => {
            format!("browser {b}, solver {v}")
        }
        (Some(b), Some(v)) => {
            let d = v - b;
            let magnitude = d.abs();
            let bucket = if magnitude < 1. {
                "below 1 px"
            } else if magnitude < 10. {
                "1 to 10 px"
            } else {
                "10 px or more"
            };
            format!(
                "solver {} by {bucket}",
                if d > 0. { "larger" } else { "smaller" }
            )
        }
        _ => "absent".into(),
    };
    format!("{}; {field}; {size}", role(case, id))
}

/// The case's turn to draw: the ledger's first differing turn, read from
/// the difference's `turn N` prefix.
pub fn difference_turn(detail: &str) -> Option<usize> {
    detail
        .strip_prefix("turn ")?
        .split(' ')
        .next()?
        .parse()
        .ok()
}

/// A world named by its ledger id: family, seed, rounds and mode.
pub fn world(
    id: &str,
    entries: &[super::corpus::Entry],
) -> Option<(&'static str, u64, usize, bool)> {
    let entry = entries.iter().find(|e| e.id == id)?;
    match entry.input {
        super::corpus::Input::Generated(family, seed, rounds, baseline) => {
            Some((family, seed, rounds, baseline))
        }
        _ => None,
    }
}

/// One drawn turn, ready to measure.
pub struct Drawn {
    pub recording_only: bool,
    pub id: String,
    pub turn: usize,
    pub case: Case,
    pub expected: super::Expected,
    pub page: String,
    pub difference: Option<String>,
}

/// Draws the given turn of a world, with the ledger's difference stripped
/// of its turn.
pub fn draw(
    id: &str,
    world: (&str, u64, usize, bool),
    turn: usize,
    difference: Option<&str>,
) -> Drawn {
    let (family, seed, rounds, baseline) = world;
    let mut drawn = None;
    generated::walk(family, seed, rounds, baseline, |at, case, expected| {
        if at == turn {
            drawn = Some((departures::page(case), clone_case(case), expected()));
        }
    });
    let (page, case, expected) = drawn.expect("the world has the turn");
    Drawn {
        recording_only: false,
        id: id.to_owned(),
        turn,
        case,
        expected,
        page,
        difference: difference.map(str::to_owned),
    }
}

pub fn clone_case(case: &Case) -> Case {
    Case {
        layout_starts: case.layout_starts.clone(),
        nodes: case.nodes.clone(),
        offer: case.offer,
        advance: case.advance,
        root_margins: case.root_margins,
        kernel_publication: case.kernel_publication,
        input_encoding: case.input_encoding,
        inherit_button_font: case.inherit_button_font,
        flex_root_in_viewport: case.flex_root_in_viewport,
        rule: case.rule,
        ..Default::default()
    }
}

/// Measures drawn turns and attributes each.
pub fn attribute(browser: &mut Browser, drawn: &[Drawn]) -> Result<Vec<Attribution>, String> {
    let mut out = Vec::new();
    for chunk in drawn.chunks(64) {
        let pages: Vec<String> = chunk.iter().map(|d| d.page.clone()).collect();
        let measured = browser.measure(&pages)?;
        let mut results: Vec<_> = chunk
            .iter()
            .zip(&measured)
            .map(|(d, m)| attribute_one(d, m))
            .collect();
        let mut controls = Vec::new();
        let mut indices = Vec::new();
        for (i, d) in chunk
            .iter()
            .enumerate()
            .filter(|(_, d)| d.difference.is_some())
        {
            let ids: Vec<_> = d
                .case
                .nodes
                .iter()
                .filter(|n| !n.text.is_empty() && measured[i][&n.id].rects > 0)
                .map(|n| format!("#{}", n.id))
                .collect();
            if !ids.is_empty() {
                results[i].text_control = format!("modelled advances {}", ids.join(","));
                controls.push(d.page.clone());
                indices.push(i);
            }
        }
        if !controls.is_empty() {
            for (i, m) in indices
                .into_iter()
                .zip(browser.measure_advances(&controls, true)?)
            {
                let control = attribute_one(&chunk[i], &m);
                let result = &mut results[i];
                let field = if result.field == control.field {
                    "same reading"
                } else {
                    "changed reading"
                };
                result
                    .text_control
                    .push_str(&format!("; 1em {} {field}", control.class));
            }
        }
        // Compare both text advances through the same DOM getter before
        // refining the original page with its measured child borders.
        for ((d, m), result) in chunk.iter().zip(&measured).zip(&mut results) {
            refine_extent(d, m, result);
        }
        super::word_extent::observe(browser, chunk, &measured, &mut results)?;
        for ((d, before), result) in chunk.iter().zip(&measured).zip(&mut results) {
            super::offset_extent::observe(browser, d, before, result)?;
        }
        out.extend(results);
    }
    Ok(out)
}

/// Attributes one measured turn.
pub fn attribute_one(d: &Drawn, measured: &HashMap<u32, Measured>) -> Attribution {
    let order: Vec<u32> = d.case.nodes.iter().map(|n| n.id).collect();
    let document = document::check(&d.case, measured);
    let at = d
        .difference
        .as_deref()
        .map_or(AtField::Unread("no difference"), |f| at_field(f, measured));
    let mut attribution = match engine::solved(&d.case) {
        Ok(solved) => {
            let s = solver_values(&solved);
            let r = recorded_values(&d.expected, &solved.scrollers, measured);
            let scrollers = &solved.scrollers;
            classify(
                d.difference.as_deref(),
                at,
                compare(&order, measured, &s, scrollers, Side::Solver, "solver"),
                compare(
                    &order,
                    measured,
                    &r,
                    scrollers,
                    Side::Recording,
                    "recording",
                ),
                &document,
            )
        }
        Err(outcome) => {
            let r = recorded_values(&d.expected, &HashSet::new(), measured);
            let none = HashSet::new();
            let br = compare(&order, measured, &r, &none, Side::Recording, "recording");
            let (_, why, _) = outcome.fields();
            let bs = Compared {
                disagreements: vec![format!("#0 solver gave no layout: {why}")],
                unresolved: Vec::new(),
            };
            classify(d.difference.as_deref(), at, bs, br, &document)
        }
    };
    for node in &d.case.nodes {
        if !node.text.is_empty() {
            attribution
                .unresolved
                .push(format!("#{} text baseline", node.id));
        }
    }
    attribution.field = d
        .difference
        .as_deref()
        .and_then(|f| browser_value(f, measured).ok());
    if attribution.class == "departs" {
        attribution.departure = departure(d, attribution.field);
    }
    attribution
}

fn departure(d: &Drawn, field: Option<(f64, Reading)>) -> Option<String> {
    let difference = d.difference.as_ref()?;
    let (browser, reading) = field?;
    Some(format!(
        "{}\t{difference}\t{browser}\t{}\t{:016x}",
        d.id,
        reading.name(),
        departures::digest(&d.page)
    ))
}

/// A whole-pixel scroll getter can agree with both sides even when another
/// field of the page disagrees. Refine the getter in either case.
pub(super) fn pending_extent(d: &Drawn, result: &Attribution) -> Option<(u32, usize)> {
    let difference = d.difference.as_deref()?;
    let field = extent_field(difference)?;
    match result.class {
        "unattributable" => (),
        "neither" => {
            let (getter, reading @ Reading::WholePixel(_)) = result.field? else {
                return None;
            };
            let (recorded, solver) = values(difference)?;
            if !reads(getter, recorded, reading, Side::Recording)
                || !reads(getter, solver, reading, Side::Solver)
            {
                return None;
            }
        }
        _ => return None,
    }
    (engine::context(&d.case) == "replaced").then_some(field)
}

fn refine_extent(d: &Drawn, measured: &HashMap<u32, Measured>, result: &mut Attribution) {
    let Some((id, axis)) = pending_extent(d, result) else {
        return;
    };
    let Some((extent, child, reading)) = super::extent_edge::measured(&d.case, measured, id, axis)
    else {
        return;
    };
    let relation = if reading == Reading::Exact {
        "at"
    } else {
        "at or beyond"
    };
    let reason = format!(
        "positive scroll end {relation} #{child} border; getter {}",
        measured[&id].scroll[axis]
    );
    distinguish_extent(d, result, id, axis, extent, reading, reason);
}

pub(super) fn distinguish_extent(
    d: &Drawn,
    result: &mut Attribution,
    id: u32,
    axis: usize,
    extent: f64,
    reading: Reading,
    reason: String,
) -> bool {
    let (recorded, solver) = values(d.difference.as_deref().unwrap()).expect("a compared extent");
    if departures::reads_extent(extent, solver, reading, Side::Solver)
        && !departures::reads_extent(extent, recorded, reading, Side::Recording)
    {
        result.reason = reason;
        result.field = Some((extent, reading));
        if result.class == "unattributable" && result.browser_solver.is_empty() {
            result.class = "departs";
            result.departure = departure(d, result.field);
        }
        result.browser_recording.push(format!(
            "#{id} {} browser {extent} recording {recorded}",
            EXTENTS[axis]
        ));
        return true;
    }
    false
}

pub(super) fn extent_field(difference: &str) -> Option<(u32, usize)> {
    let (_, field) = difference.split_once(" #")?;
    let (id, rest) = field.split_once(' ')?;
    let axis = EXTENTS
        .iter()
        .position(|name| Some(*name) == rest.split_whitespace().next())?;
    Some((id.parse().ok()?, axis))
}

pub fn path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("attribution.tsv")
}

/// The measuring script's digest, which binds every stored capture to it.
pub const REFRESH: &str = "EXACT_ATTRIBUTION=differs EXACT_ATTRIBUTION_REFRESH=1 cargo test --release -p exact-layout-parity --test parity attribution_by_the_pinned_browser -- --ignored";

pub fn script_digest() -> u64 {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("attribution.mjs");
    departures::digest(&std::fs::read_to_string(script).unwrap())
}

/// The stored file's first line.
pub fn script_line(digest: u64) -> String {
    format!("# measured by attribution.mjs {digest:016x}")
}

pub fn check_script(text: &str) -> Result<(), String> {
    let current = script_line(script_digest());
    if text.lines().next() == Some(current.as_str()) {
        Ok(())
    } else {
        Err(format!(
            "capture was measured by another script; run {REFRESH}"
        ))
    }
}

/// A stored row: case, turn, class, page digest, the ledger's difference,
/// every disagreement of browser with solver and of browser with recording,
/// the fields the page does not read, and the cluster or reason.
pub struct Row {
    pub turn: usize,
    pub class: String,
    pub page: u64,
    pub difference: String,
    pub observed: String,
}

pub fn load() -> BTreeMap<String, Row> {
    let text = std::fs::read_to_string(path()).unwrap();
    check_script(&text)
        .and_then(|_| parse(&text))
        .unwrap_or_else(|e| panic!("{e}"))
}

/// The stored rows; a malformed row or a case stored twice is refused.
pub fn parse(text: &str) -> Result<BTreeMap<String, Row>, String> {
    let mut rows = BTreeMap::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [id, turn, class, page, difference, _, _, _, _, observed, _] = fields[..] else {
            return Err(format!("malformed attribution row {line}"));
        };
        let malformed = || format!("malformed attribution row {line}");
        let row = Row {
            turn: turn.parse().map_err(|_| malformed())?,
            class: class.to_owned(),
            page: u64::from_str_radix(page, 16).map_err(|_| malformed())?,
            difference: difference.to_owned(),
            observed: observed.to_owned(),
        };
        if rows.insert(id.to_owned(), row).is_some() {
            return Err(format!("attribution.tsv holds {id} twice"));
        }
    }
    Ok(rows)
}

pub fn record(d: &Drawn, a: &Attribution) -> String {
    let list = |l: &[String]| {
        if l.is_empty() {
            "-".to_owned()
        } else {
            l.join("; ")
        }
    };
    let cluster = match a.class {
        "neither" if !a.reason.is_empty() => {
            format!("{}; {}", cluster(&d.case, &a.browser_solver[0]), a.reason)
        }
        "solver" | "neither" => cluster(&d.case, &a.browser_solver[0]),
        _ => a.reason.clone(),
    };
    format!(
        "{}\t{}\t{}\t{:016x}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        d.id,
        d.turn,
        a.class,
        departures::digest(&d.page),
        d.difference.clone().unwrap_or_else(|| "-".into()),
        list(&a.browser_solver),
        list(&a.browser_recording),
        list(&a.unresolved),
        if cluster.is_empty() {
            "-".into()
        } else {
            cluster
        },
        a.field
            .map(|(v, r)| format!("{v} {}", r.name()))
            .unwrap_or_else(|| "-".into()),
        a.text_control,
    )
}

/// Matched turns of the generated worlds, spread round-robin over their
/// formatting contexts, at most `limit`.
pub fn matched_turns(limit: usize) -> Vec<Drawn> {
    let entries = super::corpus::inventory();
    let mut by_context: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
    for e in &entries {
        let super::corpus::Input::Generated(family, seed, rounds, baseline) = e.input else {
            continue;
        };
        generated::walk(family, seed, rounds, baseline, |turn, case, expected| {
            if engine::with_expected(case, 0., expected) == Outcome::Matched
                && super::clamp_evidence::effect(case, None).cause.is_none()
            {
                let key = format!("{family} {}", engine::context(case));
                by_context
                    .entry(key)
                    .or_default()
                    .push((e.id.clone(), turn));
            }
        });
    }
    for (context, turns) in &by_context {
        println!("matched turns: {context} {}", turns.len());
    }
    let mut picked = Vec::new();
    let mut cursor = 0;
    // Each context's turns at an even stride, one a context a round.
    while picked.len() < limit {
        let before = picked.len();
        for turns in by_context.values() {
            let stride = (turns.len() / 64).max(1);
            if let Some(turn) = turns.get(cursor * stride) {
                if picked.len() < limit {
                    picked.push(turn.clone());
                }
            }
        }
        if picked.len() == before {
            break;
        }
        cursor += 1;
    }
    picked
        .into_iter()
        .map(|(id, turn)| draw(&id, world(&id, &entries).unwrap(), turn, None))
        .collect()
}

/// The ledger's differing and departing generated cases, each drawn at its
/// first differing turn.
pub fn differing_turns(states: &[&str]) -> Vec<Drawn> {
    let entries = super::corpus::inventory();
    let ledger = std::fs::read_to_string(super::ledger_path()).unwrap();
    ledger
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            let (id, state, detail) = (fields[0], fields[1], fields[2]);
            if !states.contains(&state) {
                return None;
            }
            let world = world(id, &entries)?;
            // A departure's detail carries the browser control after the difference.
            let difference = detail
                .strip_prefix("differs ")
                .unwrap_or(detail)
                .split("; browser ")
                .next()
                .unwrap();
            let turn = difference_turn(difference)?;
            let mut drawn = draw(id, world, turn, Some(difference));
            drawn.recording_only = state == "recording";
            Some(drawn)
        })
        .collect()
}

/// Why a generated case's stored attribution is not current, if it is not:
/// a differing or departing case needs a row with its difference and page,
/// classed `departs` exactly when the ledger counts it so.
#[allow(dead_code)]
pub fn stale(
    rows: &BTreeMap<String, Row>,
    id: &str,
    outcome: &Outcome,
    page: Option<u64>,
) -> Option<String> {
    let detail = match outcome {
        Outcome::Differs(d) | Outcome::Departs(d) => d.split("; browser ").next().unwrap(),
        _ => return None,
    };
    let Some(row) = rows.get(id) else {
        return Some(format!("{id}: no row"));
    };
    let departs = matches!(outcome, Outcome::Departs(_));
    if row.difference != detail {
        Some(format!(
            "{id}: stored difference {} is now {detail}",
            row.difference
        ))
    } else if Some(row.page) != page {
        Some(format!(
            "{id}: stored page {:016x} is now {page:016x?}",
            row.page
        ))
    } else if (row.class == "departs") != departs {
        Some(format!(
            "{id}: stored class {} but the ledger reads {}",
            row.class,
            outcome.fields().0
        ))
    } else if difference_turn(detail) != Some(row.turn) {
        Some(format!(
            "{id}: stored turn {} disagrees with {detail}",
            row.turn
        ))
    } else {
        None
    }
}

/// Every disagreement between the stored attribution, the departures and
/// the ledger, both ways: each differing or departing generated case has
/// one row, classed `departs` exactly when the ledger counts it so and then
/// held in `departures.tsv` on the same page; no row names another case; a
/// row of `departures.tsv` names a case the ledger and the attribution both
/// read as `departs`; no stored row is `unfair`.
pub fn disagreements(
    ledger: &str,
    rows: &BTreeMap<String, Row>,
    departures: &BTreeMap<String, u64>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = 0;
    let mut states = HashMap::new();
    for line in ledger.lines().skip(1) {
        let mut fields = line.split('\t');
        let (id, state) = (fields.next().unwrap(), fields.next().unwrap());
        if states.insert(id, state).is_some() {
            out.push(format!("{id}: duplicate ledger identifier"));
        }
        if !id.starts_with("layout_equality") || !matches!(state, "differs" | "departs") {
            if rows.contains_key(id) {
                out.push(format!("{id}: attributed but {state}"));
            }
            continue;
        }
        seen += 1;
        let Some(row) = rows.get(id) else {
            out.push(format!("{id}: {state} without an attribution"));
            continue;
        };
        let detail = fields.next().unwrap().split("; browser ").next().unwrap();
        if row.difference != detail || difference_turn(detail) != Some(row.turn) {
            out.push(format!(
                "{id}: stored turn or first difference disagrees with ledger"
            ));
        }
        if !["departs", "solver", "neither", "unattributable"].contains(&row.class.as_str()) {
            out.push(format!("{id}: class {} may not be stored", row.class));
        }
        if (row.class == "departs") != (state == "departs") {
            out.push(format!("{id}: attributed {} but {state}", row.class));
        }
        if state == "departs" && departures.get(id) != Some(&row.page) {
            out.push(format!("{id}: departs without its page in departures.tsv"));
        }
    }
    for id in departures.keys() {
        let state = states.get(id.as_str()).copied().unwrap_or("absent");
        let class = rows.get(id).map_or("unattributed", |r| r.class.as_str());
        if state != "departs" || class != "departs" {
            out.push(format!(
                "{id}: in departures.tsv but the ledger reads {state} and the attribution {class}"
            ));
        }
    }
    if seen != rows.len() {
        out.push(format!("{} rows for {seen} attributed cases", rows.len()));
    }
    out
}
