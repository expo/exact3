//! The display list, rasterized, against images exact2's CPU painter drew of the same
//! pages (LLP 1172.023 step 10). The images come from outside the scene: a faithful drawing
//! of the list repeats whatever its producer left out. `pixels/images.toml` says how each
//! was drawn.
mod support;
use exact_painted::{Clip, Drawing, Frame};
use exact_scene::Paint;
use std::path::PathBuf;
use support::{snapshot, source};
use tiny_skia::{Color, FillRule, Mask, PathBuilder, Pixmap, Rect, Transform};

const FIXTURES: [&str; 6] = [
    "border",
    "overlap",
    "clip",
    "round-clip",
    "hidden",
    "dashed",
];
/// Fixtures whose list cannot draw exact2's pixels: where they differ, and what the list
/// lacks. A listed fixture must differ, inside that frame only; one that matches while
/// listed fails until its entry is removed.
const AWAITED: [(&str, Frame, &str); 3] = [
    (
        "round-clip",
        (12., 12., 40., 28.),
        "a clip has no radii, and a rounded scroller clips its content at its rounded padding edge",
    ),
    (
        "hidden",
        (8., 8., 60., 50.),
        "`overflow=\"hidden\"` on a box that does not scroll publishes no clip",
    ),
    (
        "dashed",
        (8., 8., 56., 36.),
        "paint has no border style, so a dashed border is drawn solid",
    ),
];

/// Horizontal and vertical radius of each corner: top-left, top-right, bottom-right, bottom-left.
type Radii = [(f32, f32); 4];
type Shape = (Frame, Radii);

/// One fill as exact2's painter issues it: a box, or with `hole` the border between two.
struct Fill {
    outer: Shape,
    hole: Option<Shape>,
    /// 0xRRGGBBAA, as the scene carries a colour.
    colour: u32,
    clip: Option<Frame>,
}

fn directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/pixels")
}

fn list(name: &str) -> Vec<Drawing> {
    let page = std::fs::read_to_string(directory().join(format!("{name}.contract"))).unwrap();
    let runner = source(&page);
    exact_painted::read(&snapshot(runner.kernel(), &[]))
        .unwrap()
        .display
}

/// A border's inner edge: each radius less the widths beside it (CSS Backgrounds 3 §5.3).
/// The list states no inner radius; exact2's painter derives it the same way.
fn inset(((x, y, w, h), [tl, tr, br, bl]): Shape, [t, r, b, l]: [f32; 4]) -> Shape {
    let less = |(a, c): (f32, f32), dx: f32, dy: f32| ((a - dx).max(0.), (c - dy).max(0.));
    let frame = (x + l, y + t, (w - l - r).max(0.), (h - t - b).max(0.));
    let radii = [
        less(tl, l, t),
        less(tr, r, t),
        less(br, r, b),
        less(bl, l, b),
    ];
    (frame, radii)
}

/// The fills a list asks for, in order: each box's background, then its border.
fn fills(list: &[Drawing]) -> Vec<Fill> {
    let mut out = Vec::new();
    for drawing in list {
        // Every field is named, so a new drawing or paint fact fails to compile here.
        let Drawing {
            node,
            rectangle,
            paint,
            text,
            font,
            heading,
            colour,
            drawn_by_role,
            clip,
        } = drawing;
        assert!(
            (text, font, heading, colour, drawn_by_role) == (&None, &None, &None, &None, &None),
            "node {node} has text or a control; this rasterizer draws boxes only"
        );
        let clip = match clip {
            Clip::Unclipped => None,
            Clip::Rectangle(frame) => Some(*frame),
            Clip::Unspecified => panic!("node {node}: its clip is unspecified"),
        };
        let Some(paint) = paint else { continue };
        // exact2 drew the light scheme, so the dark columns are not read.
        #[rustfmt::skip]
        let Paint {
            node: _, background_light, background_dark: _,
            top, top_light, top_dark: _, right, right_light, right_dark: _,
            bottom, bottom_light, bottom_dark: _, left, left_light, left_dark: _,
            top_left_x, top_left_y, top_right_x, top_right_y,
            bottom_right_x, bottom_right_y, bottom_left_x, bottom_left_y,
        } = *paint;
        let radii = [
            (top_left_x, top_left_y),
            (top_right_x, top_right_y),
            (bottom_right_x, bottom_right_y),
            (bottom_left_x, bottom_left_y),
        ];
        let (outer, widths) = ((*rectangle, radii), [top, right, bottom, left]);
        let fits = |((_, _, w, h), [tl, tr, br, bl]): Shape| {
            tl.0 + tr.0 <= w && bl.0 + br.0 <= w && tl.1 + bl.1 <= h && tr.1 + br.1 <= h
        };
        assert!(
            fits(outer) && fits(inset(outer, widths)),
            "node {node}: radii longer than an edge are reduced (CSS Backgrounds 3 §5.5), \
             which this rasterizer does not do"
        );
        if background_light & 0xff != 0 && rectangle.2 > 0. && rectangle.3 > 0. {
            out.push(Fill {
                outer,
                hole: None,
                colour: background_light,
                clip,
            });
        }
        let sides = [top_light, right_light, bottom_light, left_light];
        let mut drawn = (0..4).filter(|&s| widths[s] > 0.).map(|s| sides[s]);
        if let Some(colour) = drawn.next() {
            assert!(
                drawn.all(|c| c == colour),
                "node {node}: sides of different colours join at the corners, \
                 which this rasterizer does not draw"
            );
            if colour & 0xff != 0 {
                out.push(Fill {
                    outer,
                    hole: Some(inset(outer, widths)),
                    colour,
                    clip,
                });
            }
        }
    }
    out
}

/// A box's outline as exact2 builds it: clockwise from the top-left, one cubic a corner.
fn outline(path: &mut PathBuilder, ((x, y, w, h), [tl, tr, br, bl]): Shape) {
    const K: f32 = 1. - 0.552_284_8;
    let (right, bottom) = (x + w, y + h);
    path.move_to(x + tl.0, y);
    path.line_to(right - tr.0, y);
    path.cubic_to(right - tr.0 * K, y, right, y + tr.1 * K, right, y + tr.1);
    path.line_to(right, bottom - br.1);
    path.cubic_to(
        right,
        bottom - br.1 * K,
        right - br.0 * K,
        bottom,
        right - br.0,
        bottom,
    );
    path.line_to(x + bl.0, bottom);
    path.cubic_to(x + bl.0 * K, bottom, x, bottom - bl.1 * K, x, bottom - bl.1);
    path.line_to(x, y + tl.1);
    path.cubic_to(x, y + tl.1 * K, x + tl.0 * K, y, x + tl.0, y);
    path.close();
}

/// tiny-skia calls in exact2's order: an antialiased path a fill, under a mask of its clip.
fn rasterize(fills: &[Fill], width: u32, height: u32, scale: f32) -> Pixmap {
    let mut pixels = Pixmap::new(width, height).unwrap();
    let device = Transform::from_scale(scale, scale);
    for fill in fills {
        let mask = fill.clip.map(|(x, y, w, h)| {
            let mut mask = Mask::new(width, height).unwrap();
            // An empty clip shows nothing: the mask stays clear.
            if let Some(rect) = Rect::from_xywh(x, y, w, h) {
                let path = PathBuilder::from_rect(rect);
                mask.fill_path(&path, FillRule::Winding, true, device);
            }
            mask
        });
        let ((x, y, w, h), radii) = fill.outer;
        let mut path = PathBuilder::new();
        let rule = match fill.hole {
            Some(hole) => {
                outline(&mut path, fill.outer);
                outline(&mut path, hole);
                FillRule::EvenOdd
            }
            None if radii.iter().any(|r| r.0 > 0. && r.1 > 0.) => {
                outline(&mut path, fill.outer);
                FillRule::Winding
            }
            None => {
                path.push_rect(Rect::from_xywh(x, y, w, h).unwrap());
                FillRule::Winding
            }
        };
        let [r, g, b, a] = fill.colour.to_be_bytes();
        let mut paint = tiny_skia::Paint::default();
        paint.set_color(Color::from_rgba8(r, g, b, a));
        paint.anti_alias = true;
        pixels.fill_path(&path.finish().unwrap(), &paint, rule, device, mask.as_ref());
    }
    pixels
}

/// The centres, in points, of the pixels where the fills differ from exact2's image.
fn differing(fills: &[Fill], name: &str, scale: u32) -> Vec<(f32, f32)> {
    let file = std::fs::File::open(directory().join(format!("{name}-{scale}x.png"))).unwrap();
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .unwrap();
    let mut expected = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut expected).unwrap();
    assert_eq!(
        (info.color_type, info.bit_depth),
        (png::ColorType::Rgba, png::BitDepth::Eight)
    );
    // The page's own colour is outside the list, so the first fill covers the image.
    let (width, height) = (info.width as f32, info.height as f32);
    let page = (0., 0., width / scale as f32, height / scale as f32);
    assert!(fills[0].outer.0 == page && fills[0].colour & 0xff == 0xff);
    let drawn = rasterize(fills, info.width, info.height, scale as f32);
    let pixels = drawn.data().chunks(4).zip(expected.chunks(4)).enumerate();
    pixels
        .filter(|(_, (ours, theirs))| ours != theirs)
        .map(|(i, _)| {
            let (x, y) = (i as u32 % info.width, i as u32 / info.width);
            (
                (x as f32 + 0.5) / scale as f32,
                (y as f32 + 0.5) / scale as f32,
            )
        })
        .collect()
}

fn within((x, y, w, h): Frame, (px, py): (f32, f32)) -> bool {
    px > x && px < x + w && py > y && py < y + h
}

#[test]
fn display_lists_draw_exact2s_pixels() {
    let mut failures = Vec::new();
    for name in FIXTURES {
        let fills = fills(&list(name));
        let awaited = AWAITED.iter().find(|a| a.0 == name);
        for scale in [1, 2] {
            let (differing, at) = (differing(&fills, name, scale), format!("{name}@{scale}x"));
            let count = differing.len();
            match (awaited, differing.first()) {
                (None, None) => {}
                (None, Some(first)) => failures.push(format!(
                    "{at}: {count} pixels differ, the first at {first:?}"
                )),
                (Some(_), None) => failures.push(format!("{at} holds; remove its AWAITED entry")),
                (Some((_, frame, _)), _) if !differing.iter().all(|&p| within(*frame, p)) => {
                    failures.push(format!(
                        "{at} differs outside {frame:?}, where it is awaited"
                    ))
                }
                (Some((_, _, lacks)), _) => {
                    eprintln!("awaited {at}: {count} pixels differ; {lacks}")
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A seeded fault differs from exact2's image at both scales, and only where `wrong` says.
fn refused(fills: &[Fill], name: &str, wrong: impl Fn((f32, f32)) -> bool) {
    for scale in [1, 2] {
        let differing = differing(fills, name, scale);
        assert!(
            !differing.is_empty(),
            "{name}@{scale}x: the fault drew exact2's pixels"
        );
        let stray = differing.iter().find(|&&p| !wrong(p));
        assert!(stray.is_none(), "{name}@{scale}x also differs at {stray:?}");
    }
}

#[test]
fn seeded_overlapping_boxes_in_reversed_order_are_refused() {
    let mut list = list("overlap");
    list.swap(1, 2);
    // Where the two boxes overlap.
    refused(&fills(&list), "overlap", |p| {
        within((32., 22., 16., 12.), p)
    });
}

#[test]
fn seeded_inner_border_curve_at_the_outer_radius_is_refused() {
    let mut fills = fills(&list("border"));
    let border = fills.iter_mut().find(|f| f.hole.is_some()).unwrap();
    let hole = border.hole.as_mut().unwrap();
    hole.1 = border.outer.1;
    let padding_box = hole.0;
    refused(&fills, "border", |p| within(padding_box, p));
}

#[test]
fn seeded_child_clipped_against_the_wrong_box_is_refused() {
    // Its own box, then its grandparent's, in place of the scroller's padding box.
    for wrong in [2, 0] {
        let mut list = list("clip");
        let (child, Clip::Rectangle(clip)) = (list[2].rectangle, list[2].clip) else {
            panic!("the scroller's child has no clip")
        };
        list[2].clip = Clip::Rectangle(list[wrong].rectangle);
        refused(&fills(&list), "clip", |p| {
            within(child, p) && !within(clip, p)
        });
    }
}
