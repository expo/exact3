//! A replaced sibling after a paragraph whose recorded integer limit may bind.
//! The product page and the unprefixed CSS control each supply three border boxes.
use super::super::{attribution, departures, engine, floor, generated, Case, Node};
use std::fmt::Write as _;

const HEADER: &str =
    "# width / words / limit\tproduct page\tunprefixed control\tproduct rectangles\tunprefixed rectangles";
const FILE: &str = "replaced-paragraph.tsv";
type Rectangles = [[f64; 4]; 3];

struct Example {
    label: String,
    case: Case,
    pages: [String; 2],
}

impl Example {
    fn binding(&self) -> String {
        let [authored, legacy] = self.pages.each_ref().map(|p| departures::digest(p));
        format!("{}\t{authored:016x}\t{legacy:016x}", self.label)
    }
}

fn examples() -> Vec<Example> {
    let mut examples = Vec::new();
    for width in [37, 60, 91, 144] {
        for words in [2, 4] {
            for limit in [1, 2, 4] {
                let mut case = generated::document_case();
                case.recording_clamp = true;
                case.input_encoding = super::super::replaced_inputs::Encoding::Kernel;
                case.nodes = vec![
                    Node::view(1, None, format!("width:{width}px")),
                    Node {
                        kind: "Text".into(),
                        text: vec!["aa"; words].join(" "),
                        ..Node::view(2, Some(1), format!("font-size:20;line-clamp:{limit}"))
                    },
                    Node {
                        kind: "Image".into(),
                        ..Node::view(3, Some(1), "width:62.5%;max-width:61px;height:9.5px".into())
                    },
                ];
                let authored = departures::page(
                    &super::super::replaced_inputs::Encoding::Web
                        .apply(attribution::clone_case(&case)),
                );
                let mut control = attribution::clone_case(&case);
                control.kernel_publication = false;
                examples.push(Example {
                    label: format!("{width}/{words}/{limit}"),
                    case,
                    pages: [authored, departures::page(&control)],
                });
            }
        }
    }
    examples
}

fn path() -> std::path::PathBuf {
    super::super::ledger_path().with_file_name(FILE)
}

#[test]
#[ignore = "recaptures the product and unprefixed control with the pinned font"]
pub(super) fn recapture() {
    let mut browser = attribution::Browser::start().unwrap();
    let examples = examples();
    let pages: Vec<_> = examples
        .iter()
        .flat_map(|e| e.pages.iter().cloned())
        .collect();
    let measured = browser.measure(&pages).unwrap();
    let mut table = format!("{HEADER}\n");
    for (example, pair) in examples.iter().zip(measured.chunks_exact(2)) {
        write!(table, "{}", example.binding()).unwrap();
        for boxes in pair {
            let rects = [1, 2, 3].map(|id| {
                assert_eq!(boxes[&id].rects, 1, "{} #{id}", example.label);
                boxes[&id].frame.unwrap()
            });
            write!(table, "\t{}", serde_json::to_string(&rects).unwrap()).unwrap();
        }
        table.push('\n');
    }
    if std::env::var("EXACT_CONTROLS_RECORD").as_deref() == Ok("1") {
        floor::write(&path(), &table);
    } else {
        assert_eq!(table, floor::live(&path()));
    }
}

#[test]
fn the_paragraph_limit_moves_the_image_only_when_it_removes_a_line() {
    fn rectangles(solved: &engine::Solved) -> Rectangles {
        [1, 2, 3].map(|id| solved.nodes[&id].0[..4].try_into().unwrap())
    }

    let table = floor::live(&path());
    let mut rows = table.lines();
    assert_eq!(rows.next(), Some(HEADER));
    let mut moved = 0;
    for example in examples() {
        let row = rows.next().unwrap();
        let data = row.strip_prefix(&(example.binding() + "\t")).unwrap();
        let (legacy, authored) = data.split_once('\t').unwrap();
        let authored: Rectangles = serde_json::from_str(authored).unwrap();
        let legacy: Rectangles = serde_json::from_str(legacy).unwrap();
        let kept = engine::solved(&example.case).unwrap();
        let mut free = attribution::clone_case(&example.case);
        free.disabled_paragraph_limit = Some(2);
        let full = engine::solved(&free).unwrap();
        assert_eq!(rectangles(&kept), legacy, "{}", example.label);
        assert_eq!(rectangles(&full), authored, "{}", example.label);

        let mut controls = super::Controls::default();
        // Seed a dispute on each field, even when the browser and solver agree.
        let mut caused = |field| {
            let got = kept.field(3, field).unwrap();
            let disputed = format!("#3 {field} expected {} got {got}", got + 1. / 64.);
            controls
                .observed(&example.case, &kept, Some(&disputed))
                .cause
                .is_some()
        };
        let shifted = authored[2][1] != legacy[2][1];
        assert_eq!(
            shifted,
            full.lines[&2] > kept.lines[&2],
            "{}",
            example.label
        );
        assert_eq!(authored[2][2..], legacy[2][2..], "{}", example.label);
        assert_eq!(caused("y"), shifted, "{}", example.label);
        assert!(!caused("width"), "{}", example.label);
        moved += usize::from(shifted);
    }
    assert!(rows.next().is_none());
    assert_eq!(moved, 5);
    println!("image moved in {moved} of 24 paragraph controls");
}

pub(crate) fn same_scroll_extent(expected: f64, got: f64) -> bool {
    use crate::scroll_size::{count, judge, Recorded, Scroll, Site};
    let actual = count(got);
    judge(
        Site::ParagraphExtent,
        Recorded::Extent(expected),
        actual,
        None,
    )
    .scroll
        == Scroll::Agrees
        && count(expected) == actual
}

#[test]
fn the_web_clamp_keeps_scrollable_lines_after_the_image_moves() {
    use super::super::replaced_inputs::Encoding;
    for example in examples() {
        let product = Encoding::Web.apply(attribution::clone_case(&example.case));
        let solved = engine::solved(&product).unwrap();
        let mut free = attribution::clone_case(&product);
        free.disabled_paragraph_limit = Some(2);
        let full = engine::solved(&free).unwrap();
        assert!(
            same_scroll_extent(
                full.field(2, "content-height").unwrap(),
                solved.field(2, "content-height").unwrap()
            ),
            "{}",
            example.label
        );
        assert_eq!(
            solved.field(3, "y"),
            solved.field(2, "height"),
            "{}",
            example.label
        );
        assert_eq!(departures::page(&product), example.pages[0]);
    }
}

#[test]
fn a_web_limit_uses_the_renderers_full_integer_range() {
    let mut case = generated::document_case();
    let css = "font-size:10;white-space:pre;display:-webkit-box;\
               -webkit-box-orient:vertical;-webkit-line-clamp:256;overflow:hidden";
    case.nodes = vec![
        Node::view(1, None, "width:100px".into()),
        Node {
            text: std::iter::repeat_n("x", 260).collect::<Vec<_>>().join("\n"),
            kind: "Text".into(),
            ..Node::view(2, Some(1), css.into())
        },
    ];
    let solved = engine::solved(&case).unwrap();
    assert_eq!(solved.field(2, "height"), Some(256. * 12.));
    assert!(same_scroll_extent(
        260. * 12.,
        solved.field(2, "content-height").unwrap()
    ));
}
