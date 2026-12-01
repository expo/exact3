use super::{
    attribution::Browser,
    corpus::{fixture, Variant},
    departures, engine, Outcome,
};
use serde_json::json;

const STORED: &str = include_str!("../../../../kernel/tests/it/fixtures/browser_sticky.tsv");

const CONTROLS: &str = include_str!("../../sticky-controls.tsv");

fn documents() -> Vec<String> {
    let mut rows = Vec::new();
    for display in ["block", "flex", "grid"] {
        for insets in [
            "top:8px",
            "bottom:11px",
            "left:7px",
            "right:9px",
            "left:7px;right:9px",
            "top:8px;bottom:11px",
            "left:10%;top:10%",
        ] {
            for short in [false, true] {
                let height = if short { 60 } else { 310 };
                let columns = if display == "grid" {
                    ";grid-template-columns:1fr;grid-template-rows:1fr"
                } else {
                    ""
                };
                let nodes = format!("2>1>overflow:scroll;width:190px;height:140px & 3>2>overflow:scroll;width:130px;height:90px & 4>3>width:350px;height:100px & 5>3>display:{display};align-items:start;width:340px;height:{height}px{columns} & 6>5>position:sticky;{insets};margin-left:13px;margin-top:9px;width:41px;height:17px & 7>3>width:440px;height:260px & 8>2>height:400px");
                rows.push(format!(
                    "{display} {insets} short {short}\tdisplay:flow-root\t{nodes}\t3"
                ));
            }
        }
    }
    for (name, container, item) in [
        ("grid area", "display:grid;width:300px;height:300px;grid-template-columns:120px 180px;grid-template-rows:90px 210px", "grid-row:1;grid-column:1"),
        ("second grid area", "display:grid;width:300px;height:300px;grid-template-columns:120px 180px;grid-template-rows:90px 210px", "grid-row:2;grid-column:2"),
        ("large end margins", "width:160px;height:50px", "margin-bottom:80px;margin-right:140px"),
        ("negative margins", "width:160px;height:50px", "margin-top:-9px;margin-left:-11px"),
    ] {
        rows.push(format!("{name}\tdisplay:flow-root\t2>1>overflow:scroll;width:130px;height:90px & 3>2>width:100px;height:100px & 5>2>{container} & 6>5>position:sticky;left:4px;top:7px;width:37px;height:18px;{item} & 7>2>width:440px;height:400px\t2"));
    }
    for insets in [
        "right:7px",
        "left:8px;right:7px",
        "bottom:6px",
        "top:5px;bottom:6px",
    ] {
        rows.push(format!("far corner {insets}\tdisplay:flow-root\t2>1>overflow:scroll;width:130px;height:90px & 5>2>display:flex;justify-content:flex-end;align-items:flex-end;width:310px;height:270px & 6>5>position:sticky;{insets};width:37px;height:18px & 7>2>width:440px;height:320px\t2"));
    }
    for (name, parent, item) in [
        (
            "automatic flex margins",
            "display:flex",
            "margin-left:auto;margin-right:auto;left:0px",
        ),
        (
            "automatic grid margins",
            "display:grid;grid-template-columns:200px",
            "margin-left:auto;margin-right:auto;left:0px",
        ),
        (
            "opposing inline insets",
            "display:flex",
            "left:80px;right:90px",
        ),
        (
            "opposing insets rtl container",
            "display:flex;direction:rtl",
            "direction:ltr;left:80px;right:90px",
        ),
        (
            "opposing insets rtl item",
            "display:flex",
            "direction:rtl;left:80px;right:90px",
        ),
        ("negative start inset", "display:flex", "left:-17px"),
    ] {
        rows.push(format!("{name}\tdisplay:flow-root\t2>1>overflow:auto;width:130px;height:90px & 5>2>{parent};width:200px;height:45px & 6>5>position:sticky;{item};width:40px;height:15px & 7>2>width:440px;height:320px\t2"));
    }
    rows.push("rtl scroller\tdisplay:flow-root\t2>1>overflow:auto;direction:rtl;width:130px;height:90px & 5>2>width:280px;height:100px & 6>5>position:sticky;right:6px;width:40px;height:15px & 7>2>width:440px;height:320px\t2".into());
    rows.push("scrolled outer ancestor\tdisplay:flow-root\t2>1>overflow:auto;width:160px;height:100px & 3>2>overflow:auto;width:130px;height:90px;margin-top:80px & 5>3>width:280px;height:220px & 6>5>position:sticky;left:3px;top:4px;width:40px;height:15px & 7>2>width:450px;height:400px\t3".into());
    rows.push("viewport with root margins\tdisplay:flow-root;margin-left:29px;margin-top:37px;width:960px;height:1200px\t6>1>position:sticky;top:5px;left:8px;width:40px;height:15px\t0".into());
    rows
}

fn request(row: &str, offsets: Vec<[f64; 2]>, boxes: Vec<u32>) -> serde_json::Value {
    let case = fixture("browser_sticky.tsv", row, Variant::Original);
    let id: u32 = row.split('\t').nth(3).unwrap().parse().unwrap();
    json!({"html": departures::page(&case), "scroller": id, "offsets": offsets, "boxes": boxes, "outer": row.starts_with("scrolled outer ancestor").then_some(2)})
}

fn pair(s: &str) -> [f64; 2] {
    let (x, y) = s.split_once(',').unwrap();
    [x.parse().unwrap(), y.parse().unwrap()]
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_sticky_scroll_positions() {
    let mut browser = Browser::with_args(&["--scroll-controls"]).unwrap();
    let mut requests = Vec::new();
    let mut expected = Vec::new();
    for row in STORED.lines() {
        let samples = row.split('\t').nth(4).unwrap();
        let offsets = samples
            .split('|')
            .map(|s| pair(s.split_once(':').unwrap().0))
            .collect();
        let boxes = samples
            .split('|')
            .next()
            .unwrap()
            .split_once(':')
            .unwrap()
            .1
            .split_whitespace()
            .map(|b| b.split_once('=').unwrap().0.parse().unwrap())
            .collect();
        requests.push(request(row, offsets, boxes));
        expected.push(samples);
    }
    assert_eq!(browser.sticky(requests), expected);
    let mut out = String::new();
    let docs = documents();
    let requests = docs
        .iter()
        .map(|row| {
            request(
                &format!("{row}\t0,0:6=0,0,0,0"),
                if row.starts_with("rtl scroller\t") {
                    vec![[0., 0.], [-40., 0.], [-100., 0.], [-210., 0.]]
                } else {
                    vec![[0., 0.], [13., 31.], [71., 124.], [100., 0.], [210., 270.]]
                },
                vec![6],
            )
        })
        .collect();
    for (row, measured) in docs.iter().zip(browser.sticky(requests)) {
        out.push_str(&format!("{row}\t{measured}\n"));
    }
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("sticky-controls.tsv");
    if std::env::var_os("EXACT_CONTROLS_RECORD").is_some() {
        std::fs::write(path, out).unwrap();
    } else {
        assert_eq!(out, std::fs::read_to_string(path).unwrap());
    }
}

#[test]
fn sticky_scroll_positions_match_the_browser() {
    let mut failures = Vec::new();
    for row in STORED.lines().chain(CONTROLS.lines()) {
        let case = fixture("browser_sticky.tsv", row, Variant::Original);
        let outcome = engine::evaluate(&case, 0.);
        if outcome != Outcome::Matched {
            failures.push((row.split('\t').next().unwrap(), outcome));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn insetting_by_the_laid_out_gaps_loses_both_automatic_margin_controls() {
    for name in ["automatic flex margins", "automatic grid margins"] {
        let row = CONTROLS
            .lines()
            .find(|r| r.split('\t').next() == Some(name))
            .unwrap();
        let mut case = fixture("browser_sticky.tsv", row, Variant::Original);
        let item = case.nodes.iter_mut().find(|node| node.id == 6).unwrap();
        // A 40 px box centered in 200 px leaves an 80 px gap on each side.
        item.css.push_str(";margin-left:80px;margin-right:80px");
        assert_eq!(
            engine::evaluate(&case, 0.),
            Outcome::Differs("sticky #6 at [100.0, 0.0]: expected [100.0, 0.0, 40.0, 15.0] got [80.0, 0.0, 40.0, 15.0]".into()),
            "{name}"
        );
    }
}

pub(super) struct Capture {
    scroller: u32,
    samples: Vec<([f64; 2], Vec<(u32, [f64; 4])>)>,
}

impl Capture {
    pub fn parse(scroller: &str, samples: &str) -> Self {
        let samples = samples
            .split('|')
            .map(|entry| {
                let (at, boxes) = entry.split_once(':').unwrap();
                let boxes = boxes
                    .split_whitespace()
                    .map(|b| {
                        let (id, rect) = b.split_once('=').unwrap();
                        let rect = rect
                            .split(',')
                            .map(|n| n.parse().unwrap())
                            .collect::<Vec<_>>();
                        (id.parse().unwrap(), rect.try_into().unwrap())
                    })
                    .collect::<Vec<_>>();
                assert!(!boxes.is_empty());
                (pair(at), boxes)
            })
            .collect();
        Self {
            scroller: scroller.parse().unwrap(),
            samples,
        }
    }
    pub fn compare(
        &self,
        records: &std::collections::HashMap<u32, (Option<u32>, exact_layout::StickyConstraint)>,
        fields: &mut super::agreements::Fields,
    ) -> Outcome {
        let mut difference = None;
        for (index, (at, boxes)) in self.samples.iter().enumerate() {
            for (id, expected) in boxes {
                let Some((scroller, constraint)) = records.get(id) else {
                    difference.get_or_insert_with(|| {
                        Outcome::Differs(format!("missing sticky constraint #{id}"))
                    });
                    continue;
                };
                if *scroller != (self.scroller != 0).then_some(self.scroller) {
                    difference.get_or_insert_with(|| {
                        Outcome::Differs(format!("sticky #{id} scroller {scroller:?}"))
                    });
                } else {
                    fields.keep(*id, index, super::agreements::Field::StickyScroller);
                }
                let [x, y] = at.map(|v| {
                    exact_layout::LayoutUnit::from_f64(v, exact_layout::Rounding::Trunc).unwrap()
                });
                let delta = constraint.offset(exact_layout::LayoutPoint { x, y });
                let [l, t, r, b] = constraint.natural;
                let got = [l + delta.x, t + delta.y, r - l, b - t].map(|v| v.to_f64());
                for (i, name) in super::agreements::EDGES.into_iter().take(4).enumerate() {
                    if got[i] == expected[i] {
                        fields.keep(*id, index, name);
                    }
                }
                if got != *expected {
                    difference.get_or_insert_with(|| {
                        Outcome::Differs(format!(
                            "sticky #{id} at {at:?}: expected {expected:?} got {got:?}"
                        ))
                    });
                }
            }
        }
        difference.unwrap_or(Outcome::Matched)
    }
}

#[test]
fn removing_the_insets_loses_the_scrolled_positions() {
    let mut changed = 0;
    for row in STORED.lines() {
        let mut case = fixture("browser_sticky.tsv", row, Variant::Original);
        for node in &mut case.nodes {
            node.css = node
                .css
                .split(';')
                .filter(|d| {
                    let name = d.split_once(':').map(|v| v.0);
                    !matches!(name, Some("top" | "right" | "bottom" | "left"))
                })
                .collect::<Vec<_>>()
                .join(";");
        }
        if matches!(engine::evaluate(&case, 0.), Outcome::Differs(why) if why.starts_with("sticky #") && why.contains("expected"))
        {
            changed += 1;
        }
    }
    assert_eq!(changed, STORED.lines().count());
}

#[test]
fn a_sticky_box_inside_columns_is_refused_by_key() {
    let row = "columns\tdisplay:flow-root\t2>1>width:130px;height:40px;column-count:2 & 3>2>position:sticky;top:0px;height:10px & 4>2>height:130px\t2\t0,0:3=0,0,0,0";
    let case = fixture("browser_sticky.tsv", row, Variant::Original);
    assert_eq!(
        engine::evaluate(&case, 0.),
        Outcome::unsupported("sticky-columns")
    );
}

#[test]
fn each_physical_inset_changes_a_measured_sticky_position() {
    for side in ["top", "bottom", "left", "right"] {
        let mut changed = 0;
        for row in CONTROLS.lines() {
            let mut case = fixture("browser_sticky.tsv", row, Variant::Original);
            for n in &mut case.nodes {
                n.css = n
                    .css
                    .split(';')
                    .filter(|d| d.split_once(':').is_none_or(|(k, _)| k != side))
                    .collect::<Vec<_>>()
                    .join(";");
            }
            if matches!(engine::evaluate(&case, 0.), Outcome::Differs(why) if why.starts_with("sticky #") && why.contains("expected"))
            {
                changed += 1;
            }
        }
        println!("removed {side}: {changed} changed scrolled controls");
        assert!(changed > 0, "{side} did not affect any measured position");
    }
}
