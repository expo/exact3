//! The pinned browser's recorded geometry, for every recording of the layout corpus:
//! the core's frames against the recording at the solvers' unit, and the current
//! engine's frames beside them.
//!
//! Every recording has a line in `browser.tsv`. A case is `unstated` (the plan language
//! or this harness cannot say it, with what it lacks), `refused` (admission refuses the
//! plan, with its keys), or run. A run case is compared field by field: a field the
//! recording does not state is unstated for that field and agrees with nothing, and the
//! line says how many fields were stated. Where every field is stated and both engines
//! hold each, the case is `equal`; where both hold every stated field and some are not
//! stated, it is `partial`. Otherwise the class says who the recording agrees with on
//! its stated fields: `core` (the core alone), `current` (the current engine alone),
//! `both` (neither, and the engines agree with each other) or `neither`. The last three
//! are the work list.
use super::*;
use coordinate::UNIT;
use serde_json::Value;

macro_rules! recorded {
    ($($name:literal),*) => {
        [$(($name, include_str!(concat!("../../../../layout/parity/cases/browser_", $name, ".cases")))),*]
    };
}
/// Every file of recordings the corpus holds.
const RECORDED: [(&str, &str); 13] = recorded!(
    "cases",
    "columns",
    "controls",
    "flex",
    "host_block",
    "position",
    "ratio",
    "replaced",
    "replaced_constraints",
    "replaced_minimum",
    "scroll_padding",
    "sticky",
    "zoom"
);

/// The offer every case without options was recorded in.
const OFFER: Viewport = Viewport {
    width: 800.,
    height: 600.,
    font: 16.,
};

type Frames = BTreeMap<u64, [f64; 4]>;

/// A recorded case as plan source, or what cannot be stated of it.
fn source(case: &Value) -> Result<String, String> {
    if case[3].as_str().is_some_and(|kind| !kind.is_empty()) {
        return Err("a host capture".into());
    }
    // A case may name the rule its recording is compared by; the two the unit covers
    // are stated, and any other option is a capture this harness does not make.
    for (option, value) in case[4].as_object().into_iter().flatten() {
        if option != "rule" || !matches!(value.as_str(), Some("exact" | "layout-unit")) {
            return Err(format!("the recorded option {option}"));
        }
    }
    let nodes = case[1].as_array().ok_or("no nodes")?;
    let mut children = BTreeMap::<Option<u64>, Vec<&Value>>::new();
    for node in nodes {
        if node[2] != "View" && node[2] != "Pressable" {
            return Err(format!("node type {}", node[2].as_str().unwrap_or("?")));
        }
        if node[4].as_str().is_some_and(|text| !text.is_empty()) {
            return Err("text: a line height and the recorded advance".into());
        }
        if node.get(5).is_some_and(|options| options != &Value::Null) {
            return Err("a node option".into());
        }
        children.entry(node[1].as_u64()).or_default().push(node);
    }
    // The recorded root is the page body's only child and the plan's root: the page,
    // which contains the absolute boxes no box of the case does, is the viewport both
    // engines are offered.
    let [root] = children.get(&None).map_or(&[][..], Vec::as_slice) else {
        return Err("more or fewer roots than one".into());
    };
    let mut out = String::from(
        "component App\n  state v = \"0\"\n  action go(value: string)\n    v = value\n  view\n",
    );
    let mut pending = vec![(*root, 4)];
    while let Some((node, indent)) = pending.pop() {
        let id = node[0].as_u64().ok_or("node id")?;
        // A pressable without a destination is a button box with no native face.
        let tag = if node[2] == "View" {
            "view"
        } else {
            "button press=go(\"p\") appearance=\"none\" aria-label=\"b\""
        };
        out += &format!("{}{tag} testId=\"n{id}\"", " ".repeat(indent));
        for declaration in node[3].as_str().unwrap_or("").split(';') {
            let Some((property, value)) = declaration.split_once(':') else {
                continue;
            };
            // No box of the case holds text, so the font declarations size nothing.
            if matches!(property, "font-size" | "line-height") {
                continue;
            }
            let side = |kind: &str| {
                let edge = property.strip_prefix(&format!("border-{kind}-"))?;
                Some(format!("border-{edge}-{kind}"))
            };
            let property = side("width")
                .or_else(|| side("style"))
                .unwrap_or_else(|| property.into());
            let number = value.strip_suffix("px").unwrap_or(value);
            if number.parse::<f64>().is_ok() {
                out += &format!(" {property}={number}");
            } else {
                out += &format!(" {property}=\"{value}\"");
            }
        }
        out.push('\n');
        if let Some(inner) = children.get(&Some(id)) {
            pending.extend(inner.iter().rev().map(|n| (*n, indent + 2)));
        }
    }
    Ok(out)
}

/// The frame of each recorded node in a host's scene, from the page's origin.
fn frames(host: &mut Host<impl Deadlines>, ids: &[u64]) -> Result<Frames, String> {
    host.engine.open("/").map_err(|e| format!("open: {e:?}"))?;
    host.receive()?;
    let _ = host.engine.resize(OFFER);
    host.receive()?;
    let mut placed = BTreeMap::new();
    let mut pending: Vec<_> = host
        .scene
        .tables()
        .roots
        .iter()
        .map(|&r| (r, [0.; 2]))
        .collect();
    while let Some((id, [px, py])) = pending.pop() {
        let item = host
            .scene
            .item(id)
            .ok_or("a root or child the scene lacks")?;
        let n = &item.node;
        let at = [px + f64::from(n.x), py + f64::from(n.y)];
        placed.insert(id, [at[0], at[1], f64::from(n.width), f64::from(n.height)]);
        pending.extend(item.children.iter().map(|&c| (c, at)));
    }
    let mut out = Frames::new();
    for &id in ids {
        if let Some(frame) = generated::find(host, &format!("n{id}")).and_then(|n| placed.get(&n)) {
            out.insert(id, *frame);
        }
    }
    Ok(out)
}

/// One recorded node: its id and each field the recording states.
type Recorded = Vec<(u64, [Option<f64>; 4])>;
const FIELDS: [&str; 4] = ["x", "y", "width", "height"];

/// Whether the core holds a recorded field: the recording's own grid point.
fn core_holds(found: f64, want: f64) -> bool {
    (found - want).abs() < UNIT / 2.
}

/// Compare the recording's layout grid point with the current engine's measurement.
fn current_holds(found: f64, want: f64) -> bool {
    let point = (want / UNIT).round() * UNIT;
    found == want
        || (core_holds(point, want)
            && coordinate::coordinate(point, found) != coordinate::Class::Differs)
}

/// Each stated field the host does not hold at open.
fn parts(recorded: &Recorded, found: &Frames, holds: fn(f64, f64) -> bool) -> Option<String> {
    let mut details = Vec::new();
    for (id, edges) in recorded {
        let Some(frame) = found.get(id) else {
            details.push(format!("#{id} is absent"));
            continue;
        };
        for (i, field) in FIELDS.iter().enumerate() {
            if let Some(want) = edges[i].filter(|&want| !holds(frame[i], want)) {
                details.push(format!("#{id} {field} {} for {want}", frame[i]));
            }
        }
    }
    (!details.is_empty()).then(|| details.join(" | "))
}

/// Every field of a recorded node the two engines are apart on by C10's rule,
/// stated or not.
fn apart(recorded: &Recorded, core: &Frames, current: &Frames) -> Option<String> {
    let mut details = Vec::new();
    for (id, _) in recorded {
        let (Some(a), Some(b)) = (core.get(id), current.get(id)) else {
            if core.contains_key(id) != current.contains_key(id) {
                details.push(format!("#{id} is in one scene"));
            }
            continue;
        };
        for (i, field) in FIELDS.iter().enumerate() {
            if coordinate::coordinate(a[i], b[i]) == coordinate::Class::Differs {
                details.push(format!("#{id} {field} core {} current {}", a[i], b[i]));
            }
        }
    }
    (!details.is_empty()).then(|| details.join(" | "))
}

/// The class of one run case, its stated fields of all its fields, and what parts it
/// from the recording.
fn class(recorded: &Recorded, core: &Frames, current: &Frames) -> (&'static str, String, String) {
    let stated = recorded.iter().flat_map(|r| r.1).flatten().count();
    let fields = format!("{stated}/{}", recorded.len() * 4);
    let (a, b) = (
        parts(recorded, core, core_holds),
        parts(recorded, current, current_holds),
    );
    let engines = apart(recorded, core, current);
    let class = match (&a, &b) {
        _ if stated == 0 => "unstated",
        (None, None) if stated == recorded.len() * 4 => "equal",
        (None, None) => "partial",
        (None, Some(_)) => "core",
        (Some(_), None) => "current",
        (Some(_), Some(_)) if engines.is_some() => "neither",
        (Some(_), Some(_)) => "both",
    };
    let detail = [
        (stated == 0).then(|| "the recording states no field".into()),
        a.map(|d| format!("open core {d}")),
        b.map(|d| format!("open current {d}")),
        // What the engines hold where the recording says nothing is stated, not judged.
        engines.map(|d| format!("open the engines part: {d}")),
    ];
    let detail = detail.into_iter().flatten().collect::<Vec<_>>();
    (class, fields, detail.join("; "))
}

fn recorded(case: &Value) -> Recorded {
    let frames = case[2].as_array().into_iter().flatten();
    frames
        .map(|f| {
            (
                f[0].as_u64().unwrap(),
                std::array::from_fn(|i| f[1][i].as_f64()),
            )
        })
        .collect()
}

/// One recording run in both engines.
struct Ran {
    recorded: Recorded,
    core: Frames,
    current: Frames,
}

/// A recording's frames in both engines, or its class and reason where it does not run.
fn ran(case: &Value) -> Result<Ran, (&'static str, String)> {
    let source = source(case).map_err(|lack| ("unstated", lack))?;
    let plan = contract::compile(&source)
        .map_err(|e| ("unstated", format!("the plan language: {}", e.message)))?;
    match exact_core_link::admit(&plan) {
        Ok(a) if a.missing.is_empty() => {}
        Ok(a) => {
            let keys: Vec<_> = a.missing.keys().cloned().collect();
            return Err(("refused", keys.join(" ")));
        }
        Err(e) => return Err(("refused", e)),
    }
    let recorded = recorded(case);
    let ids: Vec<_> = recorded.iter().map(|r| r.0).collect();
    let (mut core, mut current) = hosts(&plan, false).map_err(|e| ("neither", e))?;
    match (frames(&mut core, &ids), frames(&mut current, &ids)) {
        (Ok(core), Ok(current)) => Ok(Ran {
            recorded,
            core,
            current,
        }),
        (a, b) => Err((
            "neither",
            format!("core {:?}; current {:?}", a.err(), b.err()),
        )),
    }
}

fn cases() -> impl Iterator<Item = (&'static str, Value)> {
    RECORDED.into_iter().flat_map(|(file, cases)| {
        let lines = cases.lines().filter(|l| l.starts_with('['));
        lines.map(move |line| (file, serde_json::from_str(line).unwrap()))
    })
}

fn table() -> String {
    let mut out = String::new();
    for (file, case) in cases() {
        let (class, fields, detail) = match ran(&case) {
            Ok(ran) => class(&ran.recorded, &ran.core, &ran.current),
            Err((class, reason)) => (class, "-".into(), reason),
        };
        let name = case[0].as_str().unwrap();
        out += &format!("{file}/{name}\t{class}\t{fields}");
        if !detail.is_empty() {
            out.push('\t');
            out.push_str(&detail);
        }
        out.push('\n');
    }
    out
}

#[test]
fn recorded_browser_cases_class_as_their_ledger_says() {
    // Admission, and so the classes, differ by catalogue; the ledger is the default one's.
    if generated::catalogue_column() != 0 {
        return;
    }
    let table = table();
    if let Some(dir) = std::env::var_os("EXACT_CORE_GENERATED_OUTPUT") {
        std::fs::write(std::path::Path::new(&dir).join("browser.tsv"), &table).unwrap();
    }
    let mut counts = BTreeMap::<&str, usize>::new();
    let (mut stated, mut fields) = (0, 0);
    for line in table.lines() {
        let mut columns = line.split('\t').skip(1);
        *counts.entry(columns.next().unwrap()).or_default() += 1;
        if let Some((s, of)) = columns.next().unwrap().split_once('/') {
            stated += s.parse::<usize>().unwrap();
            fields += of.parse::<usize>().unwrap();
        }
    }
    println!(
        "recorded browser cases: {} recordings, {counts:?}; of the run cases' {fields} fields the recordings state {stated}",
        table.lines().count()
    );
    assert_eq!(table.lines().count(), cases().count());
    super::ledger::check_ledger(&table, include_str!("../browser.tsv")).unwrap();
}

/// The recording a work-list row rests on, as `file/case#node.field`: it must run, state
/// that field of that node, be held there by the core and not by the current engine,
/// and where `kind` is given the node must be of that kind.
pub fn rests(evidence: &str, field: &str, kind: Option<&str>) -> Result<(), String> {
    let (name, at) = evidence.rsplit_once('#').ok_or("no recording is named")?;
    let (node, stated) = at.split_once('.').ok_or("no node and field are named")?;
    let node: u64 = node.parse().map_err(|_| "the node is not a number")?;
    let i = FIELDS.iter().position(|f| *f == stated);
    let i = i.ok_or(format!("{stated} is no field a recording states"))?;
    if stated != field {
        return Err(format!("the row differs on {field} and names {stated}"));
    }
    let case = cases()
        .find(|(file, case)| {
            name.strip_prefix(file).and_then(|n| n.strip_prefix('/')) == case[0].as_str()
        })
        .ok_or(format!("no recording is named {name}"))?
        .1;
    let nodes = case[1].as_array().unwrap();
    let found = nodes.iter().find(|n| n[0].as_u64() == Some(node));
    let found = found.ok_or(format!("{name} has no node {node}"))?;
    if kind.is_some_and(|kind| found[2] != kind) {
        return Err(format!("node {node} of {name} is a {}", found[2]));
    }
    let ran = ran(&case).map_err(|(class, reason)| format!("{name} is {class}: {reason}"))?;
    let want = ran
        .recorded
        .iter()
        .find(|r| r.0 == node)
        .and_then(|r| r.1[i]);
    let want = want.ok_or(format!("{name} does not state {field} of node {node}"))?;
    let held = |frames: &Frames, holds: fn(f64, f64) -> bool| {
        frames.get(&node).is_some_and(|frame| holds(frame[i], want))
    };
    match (
        held(&ran.core, core_holds),
        held(&ran.current, current_holds),
    ) {
        (true, false) => Ok(()),
        (false, _) => Err(format!("the core does not hold {evidence}")),
        (true, true) => Err(format!("the current engine holds {evidence} too")),
    }
}

/// A failure for each row of the work list whose class does not rest on what it names.
/// `core` says a recording gives the solvers' answer, so its row names one that states
/// the differing field for a node of the row's kind. `precision` names `binary32`, the
/// check `generated::work_list` makes of every difference the row counts: the core's
/// coordinate is one binary32 cannot hold and the current engine's is the binary32
/// beside it. `summed` would name the measured texts whose units sum to the difference;
/// no row can name them, so a summed family is `unrecorded`. Only `unrecorded` names
/// nothing.
pub fn classes(list: &str) -> Vec<String> {
    let mut failures = vec![];
    for line in list.lines().skip(1) {
        let row: Vec<&str> = line.split('\t').collect();
        let &[table, case, family, _, class, evidence, _, _] = &row[..] else {
            failures.push(format!("{line}: eight columns"));
            continue;
        };
        let summed = family.ends_with(coordinate::SUMMED);
        let result = match class {
            "core" => {
                // A family is `node N <field>: core N, interim N`.
                let field = family
                    .strip_prefix("node N ")
                    .and_then(|f| f.split(':').next());
                let kind = case.split('|').next().filter(|_| table == "matrix");
                match field {
                    Some(field) => rests(evidence, field, kind),
                    None => Err("no recording states this field".into()),
                }
            }
            "summed" => Err("names no measured texts that sum to the difference".into()),
            "precision" if evidence != "binary32" => {
                Err("names no check that binary32 cannot hold the frame".into())
            }
            "precision" if summed => Err("a summed family is not a precision one".into()),
            "unrecorded" if evidence != "-" => Err("an unrecorded row names nothing".into()),
            "precision" | "unrecorded" => Ok(()),
            _ => Err("no such class".into()),
        };
        if let Err(reason) = result {
            failures.push(format!("{table}\t{case}\t{family}\t{class}: {reason}"));
        }
    }
    failures
}

#[test]
fn every_work_list_class_rests_on_what_it_names() {
    let failures = classes(include_str!("../work-list.tsv"));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Seeds: a field the recording does not state is never agreement, a recording one unit
/// from the core's frame is not the core's, a frame the current engine holds within a
/// unit is its, and a ledger line whose class moved parts.
#[test]
fn a_frame_off_its_recording_an_unstated_field_and_a_moved_class_are_refused() {
    let whole: Recorded = vec![(2, [Some(10.), Some(0.), Some(7.), Some(20.)])];
    let frame = |x: f64| Frames::from([(2, [x, 0., 7., 20.])]);
    let of = |r: &Recorded, a: f64, b: f64| class(r, &frame(a), &frame(b)).0;
    assert_eq!(of(&whole, 10., 10.), "equal");
    assert_eq!(of(&whole, 10., 10. + UNIT / 2.), "equal");
    assert_eq!(of(&whole, 10., 10. + UNIT), "core");
    assert_eq!(of(&whole, 10. + UNIT, 10.), "current");
    assert_eq!(of(&whole, 10., 10. + 2. * UNIT), "core");
    assert_eq!(of(&whole, 11., 11.), "both");
    assert_eq!(of(&whole, 11., 12.), "neither");
    assert_eq!(class(&whole, &Frames::new(), &frame(10.)).0, "current");
    // The width is not stated: the case is partial whatever the engines hold there, and
    // the line says where they part.
    let part: Recorded = vec![(2, [Some(10.), Some(0.), None, Some(20.)])];
    assert_eq!(of(&part, 10., 10.), "partial");
    let wide = Frames::from([(2, [10., 0., 400., 20.])]);
    let (found, fields, detail) = class(&part, &frame(10.), &wide);
    assert_eq!((found, fields.as_str()), ("partial", "3/4"));
    assert!(detail.contains("the engines part: #2 width"), "{detail}");
    assert_eq!(of(&part, 11., 10.), "current");
    let none: Recorded = vec![(2, [None; 4])];
    assert_eq!(of(&none, 10., 10.), "unstated");
    let check = super::ledger::check_ledger;
    assert_eq!(check("a\tequal\t\n", "a\tequal\t\n"), Ok(()));
    assert!(check("a\tcurrent\t\n", "a\tequal\t\n").is_err());
    assert!(check("a\tequal\t\n", "a\tequal\t\nb\tequal\t\n").is_err());
}

/// Seeds: a work-list row classed `core` fails where it names no recording, a recording
/// that does not state the field, one the current engine holds too, a node of another
/// kind, or a field no recording states; and a class outside the four fails.
#[test]
fn a_work_list_class_that_rests_on_nothing_is_refused() {
    let row = |table: &str, case: &str, family: &str, class: &str, evidence: &str| {
        let list = format!("header\n{table}\t{case}\t{family}\t1\t{class}\t{evidence}\tnote\t-\n");
        classes(&list)
    };
    let width = "node N width: core N, interim N";
    let reason = |failures: Vec<String>| failures.join("");
    assert!(reason(row("t", "a", width, "core", "-")).contains("no recording is named"));
    assert!(reason(row("t", "a", width, "core", "zoom/19/5#2.x")).contains("names x"));
    let unstated = reason(row(
        "t",
        "a",
        "node N x: core N, interim N",
        "core",
        "zoom/19/5#2.x",
    ));
    assert!(unstated.contains("does not state x"), "{unstated}");
    let scroll = "scroll offset: core N, interim N";
    assert!(
        reason(row("t", "a", scroll, "core", "zoom/19/5#2.width")).contains("no recording states")
    );
    assert_eq!(row("t", "a", width, "browser", "-").len(), 1);
    assert_eq!(
        row("t", "a", width, "unrecorded", "zoom/19/5#2.width").len(),
        1
    );
    assert_eq!(row("t", "a", width, "summed", "-").len(), 1);
    assert!(row("t", "a", width, "unrecorded", "-").is_empty());
    // Two measured texts in the scene do not make a two-unit error theirs: a summed
    // family stays unrecorded.
    let summed = format!("{width}{}", coordinate::SUMMED);
    assert_eq!(row("t", "a", &summed, "summed", "-").len(), 1);
    assert!(row("t", "a", &summed, "unrecorded", "-").is_empty());
    // The scroll-offset row moved to `precision`: refused with no evidence, and with
    // its check named, refused by the check on the difference it counts.
    let scroll = "scroll offset: core N, interim N";
    assert_eq!(
        row("matrix", "ScrollView", scroll, "precision", "-").len(),
        1
    );
    assert!(row("matrix", "ScrollView", scroll, "precision", "binary32").is_empty());
    let list = format!("h\nmatrix\tScrollView\t{scroll}\t1\tprecision\tbinary32\tn\n");
    let differ = ["ScrollView\ta\tscroll offset: core 0, interim 120".to_string()];
    let failures = super::generated::work_list("matrix", &differ, &list, true).0;
    assert!(failures.join("").contains("binary32 holds"), "{failures:?}");
}
