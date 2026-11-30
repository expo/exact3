use std::fmt;

/// A principal box: its border box in sixty-fourths of a CSS pixel relative
/// to the page, and its scrolling area's width and height in the whole CSS
/// pixels the browser reports. The current harness also measures each scroll
/// container's scrollport, the box's own text a rectangle a line, and a
/// non-atomic inline box's ordered pieces; the original harness measures
/// none of them (`None`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub rect: [i32; 4],
    pub scroll: [i32; 2],
    pub port: Option<[i32; 4]>,
    pub text: Option<Vec<[i32; 4]>>,
    pub pieces: Option<Vec<[i32; 4]>>,
    /// A block box's ordered client rectangles when it crosses a column break.
    pub fragments: Option<Vec<[i32; 4]>>,
}

impl Frame {
    pub fn new(rect: [i32; 4], scroll: [i32; 2], port: Option<[i32; 4]>) -> Self {
        Self {
            rect,
            scroll,
            port,
            text: None,
            pieces: None,
            fragments: None,
        }
    }

    /// A non-atomic inline box: compared by its pieces, not one rectangle.
    pub fn inline(&self) -> bool {
        self.pieces.is_some()
    }
}

pub type Frames = Vec<Option<Frame>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Difference {
    pub node: usize,
    pub edge: &'static str,
    pub expected: Option<i32>,
    pub actual: Option<i32>,
}

impl fmt::Display for Difference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn value(n: Option<i32>) -> String {
            n.map_or_else(|| "-".into(), |n| n.to_string())
        }
        write!(
            f,
            "{} {} {} {}",
            self.node,
            self.edge,
            value(self.expected),
            value(self.actual)
        )
    }
}

/// The first difference, and the inline boxes the browser measured in pieces
/// for which the engine published no fragment. Those are not differences:
/// the comparison continues past them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Comparison {
    pub difference: Option<Difference>,
    pub unpublished: usize,
}

pub fn compare(expected: &Frames, actual: &Frames) -> Option<Difference> {
    compare_all(expected, actual).difference
}

pub fn compare_all(expected: &Frames, actual: &Frames) -> Comparison {
    compare_with(expected, actual, || {})
}

/// An inline box the browser measured in pieces for which the engine
/// published none.
fn unpublished(want: &Frame, got: &Frame) -> bool {
    want.pieces
        .as_ref()
        .is_some_and(|pieces| !pieces.is_empty())
        && got.pieces.as_ref().is_none_or(|pieces| pieces.is_empty())
}

/// The unpublished inline boxes of the whole frame list, wherever its
/// first difference stands.
pub fn unpublished_in(expected: &Frames, actual: &Frames) -> Vec<usize> {
    let both = expected.iter().zip(actual).enumerate();
    both.filter(|(_, pair)| matches!(pair, (Some(want), Some(got)) if unpublished(want, got)))
        .map(|(node, _)| node)
        .collect()
}

const RECT: [&str; 4] = ["x", "y", "width", "height"];
const PIECE: [&str; 4] = ["piece-x", "piece-y", "piece-width", "piece-height"];
const LINE: [&str; 4] = ["line-x", "line-y", "line-width", "line-height"];
const PORT: [&str; 4] = ["port-x", "port-y", "port-width", "port-height"];

type Change<'a> =
    dyn FnMut(usize, &'static str, Option<i32>, Option<i32>) -> Option<Difference> + 'a;

/// An ordered list of rectangles: its count, then each edge in order.
fn rects(
    change: &mut Change<'_>,
    node: usize,
    count: &'static str,
    edges: [&'static str; 4],
    want: &[[i32; 4]],
    got: &[[i32; 4]],
) -> Option<Difference> {
    if let Some(d) = change(node, count, Some(want.len() as i32), Some(got.len() as i32)) {
        return Some(d);
    }
    for (want, got) in want.iter().zip(got) {
        for (i, edge) in edges.into_iter().enumerate() {
            if let Some(d) = change(node, edge, Some(want[i]), Some(got[i])) {
                return Some(d);
            }
        }
    }
    None
}

fn compare_with(
    expected: &Frames,
    actual: &Frames,
    mut observe_comparison: impl FnMut(),
) -> Comparison {
    assert_eq!(
        expected.len(),
        actual.len(),
        "different authored box counts"
    );
    let mut unpublished = 0;
    let mut change = |node, edge, expected, actual| {
        observe_comparison();
        (expected != actual).then_some(Difference {
            node,
            edge,
            expected,
            actual,
        })
    };
    let first = (|| {
        for (node, (expected, actual)) in expected.iter().zip(actual).enumerate() {
            match (expected, actual) {
                (Some(want), Some(got)) if want.inline() => {
                    let pieces = got.pieces.as_deref().unwrap_or_default();
                    if self::unpublished(want, got) {
                        unpublished += 1;
                    } else if let Some(d) = rects(
                        &mut change,
                        node,
                        "pieces",
                        PIECE,
                        want.pieces.as_ref().unwrap(),
                        pieces,
                    ) {
                        return Some(d);
                    }
                }
                (Some(expected), Some(actual)) => {
                    if expected.fragments.is_some() || actual.fragments.is_some() {
                        if let Some(d) = rects(
                            &mut change,
                            node,
                            "fragments",
                            PIECE,
                            expected
                                .fragments
                                .as_deref()
                                .unwrap_or(std::slice::from_ref(&expected.rect)),
                            actual
                                .fragments
                                .as_deref()
                                .unwrap_or(std::slice::from_ref(&actual.rect)),
                        ) {
                            return Some(d);
                        }
                    }
                    for (i, edge) in RECT.into_iter().enumerate() {
                        if let Some(d) =
                            change(node, edge, Some(expected.rect[i]), Some(actual.rect[i]))
                        {
                            return Some(d);
                        }
                    }
                }
                _ => {
                    if let Some(d) = change(
                        node,
                        "box",
                        expected.as_ref().map(|_| 1),
                        actual.as_ref().map(|_| 1),
                    ) {
                        return Some(d);
                    }
                }
            }
        }
        for (node, (expected, actual)) in expected.iter().zip(actual).enumerate() {
            let want = expected.as_ref().and_then(|f| f.text.as_deref());
            let got = actual.as_ref().and_then(|f| f.text.as_deref());
            if let Some(want) = want {
                if let Some(d) = rects(
                    &mut change,
                    node,
                    "lines",
                    LINE,
                    want,
                    got.unwrap_or_default(),
                ) {
                    return Some(d);
                }
            }
        }
        for (node, (expected, actual)) in expected.iter().zip(actual).enumerate() {
            let want = expected.as_ref().and_then(|f| f.port);
            let got = actual.as_ref().and_then(|f| f.port);
            match (want, got) {
                (Some(want), Some(got)) => {
                    for (i, edge) in PORT.into_iter().enumerate() {
                        if let Some(d) = change(node, edge, Some(want[i]), Some(got[i])) {
                            return Some(d);
                        }
                    }
                }
                (None, None) => (),
                _ => return change(node, "scrollport", want.map(|_| 1), got.map(|_| 1)),
            }
        }
        for (node, (expected, actual)) in expected.iter().zip(actual).enumerate() {
            if expected.as_ref().is_some_and(Frame::inline) {
                continue;
            }
            for (i, edge) in ["scroll-width", "scroll-height"].into_iter().enumerate() {
                let extent = |frame: &Option<Frame>| frame.as_ref().map(|f| f.scroll[i]);
                if let Some(d) = change(node, edge, extent(expected), extent(actual)) {
                    return Some(d);
                }
            }
        }
        None
    })();
    Comparison {
        difference: first,
        unpublished,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragmented_boxes_are_compared_in_order() {
        let mut block = Frame::new([0, 0, 1440, 640], [23, 10], None);
        block.fragments = Some(vec![[0, 0, 640, 640], [800, 0, 640, 320]]);
        let expected = vec![Some(block.clone())];
        block.fragments.as_mut().unwrap().swap(0, 1);
        assert_eq!(
            compare(&expected, &vec![Some(block.clone())]).unwrap().edge,
            "piece-x"
        );
        block.fragments = None;
        assert_eq!(
            compare(&expected, &vec![Some(block)]).unwrap().edge,
            "fragments"
        );
    }

    #[test]
    fn comparison_work_law_refuses_a_second_comparison_per_edge() {
        use std::time::Instant;

        // At most six comparisons a box, four a scrollport, and one a measured
        // text or piece list plus four a rectangle in it.
        fn bound(
            boxes: usize,
            ports: usize,
            lists: usize,
            rects: usize,
            comparisons: usize,
        ) -> Result<(), usize> {
            if comparisons <= 6 * boxes + 4 * ports + lists + 4 * rects {
                Ok(())
            } else {
                Err(comparisons)
            }
        }
        for (boxes, with_ports) in [(8, false), (64, false), (8, true), (64, true)] {
            let ports = if with_ports { boxes } else { 0 };
            let rows = vec![
                Some(Frame {
                    text: Some(vec![[0, 0, 64, 64]; 2]),
                    ..Frame::new(
                        [0, 0, 128, 128],
                        [2, 2],
                        with_ports.then_some([0, 0, 128, 128])
                    )
                });
                boxes
            ];
            let start = Instant::now();
            let mut comparisons = 0;
            assert_eq!(
                compare_with(&rows, &rows, || comparisons += 1),
                Comparison::default()
            );
            let elapsed = start.elapsed();
            assert_eq!(comparisons, 6 * boxes + 4 * ports + boxes + 8 * boxes);
            assert_eq!(bound(boxes, ports, boxes, 2 * boxes, comparisons), Ok(()));
            let mut repeated = 0;
            for _ in 0..2 {
                compare_with(&rows, &rows, || repeated += 1);
            }
            assert_eq!(
                bound(boxes, ports, boxes, 2 * boxes, repeated),
                Err(2 * comparisons)
            );
            println!("{boxes} boxes, {ports} ports: {comparisons} comparisons in {elapsed:?}; seed {repeated}");
        }
    }

    #[test]
    fn seeded_geometry_reports_the_first_changed_dimension() {
        let frame = |rect, scroll| Some(Frame::new(rect, scroll, None));
        let reference = vec![
            frame([0, 0, 640, 384], [10, 6]),
            frame([64, 128, 64, 64], [1, 1]),
            frame([320, 64, 128, 128], [2, 2]),
            None,
        ];
        assert_eq!(compare(&reference, &reference), None);
        let mut wide = reference.clone();
        wide[1].as_mut().unwrap().rect[2] += 1;
        let mut swapped = reference.clone();
        swapped.swap(1, 2);
        let mut origin = reference.clone();
        origin[1].as_mut().unwrap().rect[1] -= 64;
        let mut extent = reference.clone();
        extent[0].as_mut().unwrap().scroll[1] += 1;
        let mut presence = reference.clone();
        presence[3] = frame([0; 4], [0, 0]);
        for (actual, node, edge, expected, changed) in [
            (wide, 1, "width", Some(64), Some(65)),
            (swapped, 1, "x", Some(64), Some(320)),
            (origin, 1, "y", Some(128), Some(64)),
            (extent, 0, "scroll-height", Some(6), Some(7)),
            (presence, 3, "box", None, Some(1)),
        ] {
            assert_eq!(
                compare(&reference, &actual),
                Some(Difference {
                    node,
                    edge,
                    expected,
                    actual: changed
                }),
                "seed for {edge}"
            );
        }
    }

    #[test]
    fn seeded_lines_differ_where_boxes_agree_and_unpublished_pieces_do_not_stop_the_comparison() {
        let lines = vec![
            [0, 0, 640, 1024],
            [0, 1024, 320, 1024],
            [0, 2048, 640, 1024],
        ];
        let text = Some(Frame {
            text: Some(lines.clone()),
            ..Frame::new([0, 0, 640, 3072], [10, 48], None)
        });
        let span = Some(Frame {
            text: Some(vec![[64, 0, 128, 1024], [0, 1024, 128, 1024]]),
            pieces: Some(vec![[0, 0, 256, 1024], [0, 1024, 192, 1024]]),
            ..Frame::new([0, 0, 256, 2048], [0, 0], None)
        });
        let browser = vec![
            text.clone(),
            span.clone(),
            Some(Frame::new([0, 3072, 64, 64], [1, 1], None)),
        ];
        // The middle line moves; the union of the lines and the box stay.
        let mut moved = browser.clone();
        moved[0].as_mut().unwrap().text.as_mut().unwrap()[1][0] += 64;
        assert_eq!(
            compare(&browser, &moved).map(|d| d.to_string()),
            Some("0 line-x 0 64".into())
        );
        // An engine that publishes no piece for the span: counted, and the
        // comparison goes on to its text and the boxes after it.
        let mut engine = browser.clone();
        engine[1].as_mut().unwrap().pieces = Some(vec![]);
        assert_eq!(
            compare_all(&browser, &engine),
            Comparison {
                difference: None,
                unpublished: 1
            }
        );
        engine[2].as_mut().unwrap().rect[3] += 1;
        engine[1].as_mut().unwrap().text.as_mut().unwrap()[1][1] += 64;
        let later = compare_all(&browser, &engine);
        assert_eq!(later.unpublished, 1);
        // A difference before the span ends the comparison before it; the
        // count over the whole list still holds it.
        engine[0].as_mut().unwrap().rect[0] += 1;
        let earlier = compare_all(&browser, &engine);
        assert_eq!(earlier.difference.unwrap().node, 0);
        assert_eq!(
            (earlier.unpublished, unpublished_in(&browser, &engine)),
            (0, vec![1])
        );
        engine[0].as_mut().unwrap().rect[0] -= 1;
        assert_eq!(
            later.difference.map(|d| d.to_string()),
            Some("2 height 64 65".into())
        );
        engine[2].as_mut().unwrap().rect[3] -= 1;
        assert_eq!(
            compare(&browser, &engine).map(|d| d.to_string()),
            Some("1 line-y 1024 1088".into())
        );
        // A published piece list is compared piece by piece: an interior
        // piece moved inside an unchanged union differs.
        let mut pieces = browser.clone();
        pieces[1].as_mut().unwrap().pieces.as_mut().unwrap()[1][0] += 64;
        assert_eq!(
            compare(&browser, &pieces).map(|d| d.to_string()),
            Some("1 piece-x 0 64".into())
        );
    }
}
