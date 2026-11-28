//! Recorded differences the pinned browser attributes to the recording. A
//! generated world's first differing turn is drawn as a page: each node a
//! `div`, a `Pressable` the web host's reset `button` (`all: unset; display:
//! block; box-sizing: content-box`), an `Image` an `img` with no source (a
//! 0 × 0 replaced box without a natural size, as the recording's), and text
//! in the pinned Ahem at the node's font size with `-0.4em` letter spacing
//! and a `1.2em` line, the recording measurer's 0.6 em advance and line. A
//! row of `departures.tsv` names such a page by digest, the first difference
//! it was captured for and the browser's value of that field; the ledger
//! counts the case as `departs` only while its first difference and page are
//! those, and the browser's value is the solver's.
use super::{Case, Digest, Outcome};
use std::collections::BTreeMap;
use std::fmt::Write;

/// The page of a case, inside the 320 × 480 containing block the generated
/// worlds offer.
pub fn page(case: &Case) -> String {
    let mut children: BTreeMap<Option<u32>, Vec<usize>> = BTreeMap::new();
    for (at, node) in case.nodes.iter().enumerate() {
        children.entry(node.parent).or_default().push(at);
    }
    let mut out = String::from(r#"<div style="position:relative;width:320px;height:480px">"#);
    let root = children.get(&None).and_then(|roots| roots.first()).copied();
    // An explicit stack: a page is drawn for any depth.
    let mut stack: Vec<(Option<usize>, f64)> = root.map(|at| (Some(at), 16.)).into_iter().collect();
    let mut closing: Vec<&str> = Vec::new();
    while let Some((entry, inherited)) = stack.pop() {
        let Some(at) = entry else {
            out.push_str(closing.pop().unwrap());
            continue;
        };
        let node = &case.nodes[at];
        let mut size = inherited;
        let mut style = String::new();
        for declaration in node.css.split(';').filter(|d| !d.is_empty()) {
            let (name, value) = declaration.split_once(':').unwrap();
            if name == "font-size" {
                size = value.trim_end_matches("px").parse().unwrap();
                continue;
            }
            let name = match name.strip_prefix("border-width-") {
                Some(side) => format!("border-{side}-width"),
                None => match name.strip_prefix("border-style-") {
                    Some(side) => format!("border-{side}-style"),
                    None => name.to_owned(),
                },
            };
            let pixels = name == "row-gap" || name == "column-gap" || name.ends_with("-width");
            let unit = if pixels && value.parse::<f64>().is_ok() {
                "px"
            } else {
                ""
            };
            write!(style, "{name}:{value}{unit};").unwrap();
        }
        let base = match node.kind.as_str() {
            "Pressable" => "all:unset;display:block;box-sizing:content-box;",
            "ScrollView" => "overflow:auto;",
            _ => "",
        };
        let font = format!(
            "font-size:{size}px;letter-spacing:{:.4}px;line-height:{:.4}px;",
            -0.4 * size,
            1.2 * size
        );
        let style = format!("{base}scrollbar-width:none;{font}{style}");
        let id = node.id;
        if node.kind == "Image" {
            write!(out, r#"<img alt="" id="n{id}" style="{style}">"#).unwrap();
            continue;
        }
        let tag = if node.kind == "Pressable" {
            "button"
        } else {
            "div"
        };
        let text = node
            .text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        write!(out, r#"<{tag} id="n{id}" style="{style}">{text}"#).unwrap();
        closing.push(if tag == "button" {
            "</button>"
        } else {
            "</div>"
        });
        stack.push((None, size));
        for &child in children.get(&Some(id)).into_iter().flatten().rev() {
            stack.push((Some(child), size));
        }
    }
    out.push_str("</div>");
    out
}

pub fn digest(page: &str) -> u64 {
    let mut digest = Digest::new();
    digest.add(page.as_bytes());
    digest.0
}

struct Row {
    difference: String,
    page: u64,
    browser: f64,
    /// Half a pixel for a field the browser reads only in whole pixels (a
    /// scroll size), else zero.
    tolerance: f64,
}

/// The stored departures, by ledger case name.
pub struct Departures(BTreeMap<String, Row>);

fn path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("departures.tsv")
}

impl Departures {
    pub fn load() -> Self {
        let text = std::fs::read_to_string(path()).unwrap_or_default();
        Self(
            text.lines()
                .filter(|line| !line.starts_with('#'))
                .map(|line| {
                    let fields: Vec<&str> = line.split('\t').collect();
                    let [id, difference, browser, tolerance, page] = fields[..] else {
                        panic!("malformed departure row {line}")
                    };
                    let row = Row {
                        difference: difference.to_owned(),
                        page: u64::from_str_radix(page, 16).unwrap(),
                        browser: browser.parse().unwrap(),
                        tolerance: tolerance.parse().unwrap(),
                    };
                    (id.to_owned(), row)
                })
                .collect(),
        )
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// A difference the stored row names, on the page it was captured from,
    /// whose browser value is the solver's, is the recording's departure.
    pub fn classify(&self, id: &str, outcome: Outcome, page: Option<u64>) -> Outcome {
        let Outcome::Differs(difference) = &outcome else {
            return outcome;
        };
        let Some(row) = self.0.get(id) else {
            return outcome;
        };
        let values = difference.rsplit_once(" got ").and_then(|(head, got)| {
            let expected = head.rsplit_once(" expected ")?.1.parse::<f64>().ok()?;
            Some((expected, got.parse::<f64>().ok()?))
        });
        let near = |value: f64| (value - row.browser).abs() <= row.tolerance + 1. / 128.;
        if row.difference != *difference
            || page != Some(row.page)
            || values.is_none_or(|(recorded, solver)| !near(solver) || near(recorded))
        {
            return outcome;
        }
        Outcome::Departs(format!(
            "{difference}; browser {}; control departures.tsv/{id}",
            row.browser
        ))
    }
}

/// Seeds: a stored departure turns a difference into `departs` only on its
/// own page, with the solver at the browser's value and the recording away
/// from it. Each mutation leaves the case `differs`.
#[test]
fn a_departure_needs_its_page_and_the_browser_beside_the_solver() {
    let difference = "turn 3 #2 width expected 7.97 got 7.953125";
    let row = |browser: f64| Row {
        difference: difference.into(),
        page: 0xabc,
        browser,
        tolerance: 0.,
    };
    let departures = |browser| Departures(BTreeMap::from([("world/a".to_owned(), row(browser))]));
    let differs = || Outcome::Differs(difference.into());
    let classify = |browser, page| departures(browser).classify("world/a", differs(), page);
    assert!(matches!(
        classify(7.953125, Some(0xabc)),
        Outcome::Departs(_)
    ));
    // Another page, a browser value away from the solver's, and a browser
    // value at the recording's.
    assert_eq!(classify(7.953125, Some(0xabd)), differs());
    assert_eq!(classify(8.5, Some(0xabc)), differs());
    assert_eq!(classify(7.97, Some(0xabc)), differs());
    // Another case or another difference.
    assert_eq!(
        departures(7.953125).classify("world/b", differs(), Some(0xabc)),
        differs()
    );
    let other = Outcome::Differs("turn 4 #2 width expected 7.97 got 7.953125".into());
    assert_eq!(
        departures(7.953125).classify("world/a", other.clone(), Some(0xabc)),
        other
    );
}

/// The page draws every node once, at any depth, with the host's button
/// reset and the measurer's font.
#[test]
fn the_page_draws_each_node_with_the_recording_font() {
    use super::Node;
    let mut case = Case::default();
    case.nodes.push(Node::view(
        1,
        None,
        "display:flex;border-width-left:2".into(),
    ));
    let mut parent = 1;
    for id in 2..2_000 {
        case.nodes
            .push(Node::view(id, Some(parent), "font-size:12".into()));
        parent = id;
    }
    case.nodes.push(Node {
        kind: "Pressable".into(),
        ..Node::view(2_000, Some(parent), String::new())
    });
    let page = page(&case);
    assert_eq!(page.matches(" id=\"n").count(), 2_000);
    assert!(page.contains("border-left-width:2px;"));
    assert!(page.contains(
        r#"<button id="n2000" style="all:unset;display:block;box-sizing:content-box;scrollbar-width:none;font-size:12px;letter-spacing:-4.8000px;line-height:14.4000px;">"#
    ));
    assert!(page.ends_with(&format!("</button>{}", "</div>".repeat(2_000))));
}
