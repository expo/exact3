use super::*;
use exact_canvas::list::{Op, Writer};
use exact_gpu_painter::{CompositeOp, Ink, PaintList, PainterCommand, PathVerb};

fn write(seq: &[(Op, &[f64])]) -> Vec<u8> {
    let mut w = Writer::new();
    for &(op, values) in seq {
        w.op(op, values);
    }
    w.finish()
}

fn draws(list: &PaintList) -> Vec<(&Ink, CompositeOp, usize)> {
    list.0
        .iter()
        .filter_map(|c| match c {
            PainterCommand::Draw { path, ink, op, .. } => Some((ink, *op, path.verbs().len())),
            _ => None,
        })
        .collect()
}

fn solid(list: &PaintList) -> Vec<[f32; 4]> {
    draws(list)
        .into_iter()
        .map(|(ink, ..)| match ink {
            Ink::Solid(c) => *c,
            _ => panic!("expected a solid draw"),
        })
        .collect()
}

const RED: &[f64] = &[255., 0., 0., 1.];
/// Opaque red as the adapter hands it to the painter.
const RED_INK: [f32; 4] = [1., 0., 0., 1.];

/// What the painter stores for a source-over draw of `ink` over `d`, as
/// its blends compute it: each draw `s × Fs ± d × Fd`, rounded to 8 bits.
fn stored(ink: &Ink, d: [u8; 4]) -> [u8; 4] {
    let round = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    let d = d.map(|v| f32::from(v) / 255.);
    match ink {
        Ink::Solid(s) => std::array::from_fn(|i| round(s[i] + d[i] * (1. - s[3]))),
        Ink::Floored(c) if c[3] < 255 => {
            let k = f32::from(c[3]) / 256.;
            let e = (0.5 - 1. / 512.) / 255.;
            let once: [u8; 3] = std::array::from_fn(|i| round(d[i] * (1. - k) - e));
            let a = f32::from(c[3]) / 255.;
            std::array::from_fn(|i| match i {
                3 => round(a + d[3] * (1. - a)),
                _ => once[i].saturating_add(c[i]),
            })
        }
        Ink::Floored(c) => *c,
        Ink::Shaded(_) => unreachable!(),
    }
}

/// The browser's 8-bit premultiplied colour and source-over.
fn browser(c: [u8; 3], a8: u32, d: [u8; 4]) -> [u8; 4] {
    let premultiplied = |c: u8| {
        let p = u32::from(c) * a8 + 128;
        (p + (p >> 8)) >> 8
    };
    let s = [
        premultiplied(c[0]),
        premultiplied(c[1]),
        premultiplied(c[2]),
        a8,
    ];
    std::array::from_fn(|i| (s[i] + ((u32::from(d[i]) * (256 - a8)) >> 8)) as u8)
}

fn ink(c: [u8; 3], alpha: f32) -> Ink {
    let [r, g, b] = c.map(|v| f32::from(v) / 255.);
    crate::translate::solid([r, g, b, 1.], alpha, CompositeOp::SourceOver)
}

#[test]
fn seeded_solid_colour_stores_as_the_browser_in_every_colour_channel() {
    // Every colour and alpha, over transparent and translucent destinations,
    // is the hourly suite `tests/solid_blend.rs`; these are its named points.
    let colour = [37, 218, 12];
    for a8 in [1, 70, 128, 254] {
        assert_eq!(
            stored(&ink(colour, a8 as f32 / 255.), [0; 4]),
            browser(colour, a8, [0; 4]),
            "{colour:?} at {a8}"
        );
    }
    let (mut ours, mut theirs) = ([90, 90, 0, 255], [90, 90, 0, 255]);
    for _ in 0..100 {
        ours = stored(&ink([255; 3], 40. / 255.), ours);
        theirs = browser([255; 3], 40, theirs);
        assert_eq!(ours[..3], theirs[..3]);
    }
    assert_eq!(
        stored(&ink([9, 8, 7], 1.), [200, 100, 50, 255]),
        [9, 8, 7, 255]
    );
    // A pixel the pinned browser stores as red 54 (red 195 at alpha 0.625 x
    // 7/16, translucent/06): alpha rounded to 70 before premultiplying.
    let colour = [195, 0, 0];
    assert_eq!(stored(&ink(colour, 0.625 * 7. / 16.), [0; 4])[0], 54);
    // The seed: premultiplying by the unrounded alpha stores 53.
    let a = 0.625f32 * 7. / 16.;
    assert_eq!(
        stored(&Ink::Solid([195. / 255. * a, 0., 0., a]), [0; 4])[0],
        53
    );
    // The seed: one rounded blend of black at alpha 1 over grey 100 stays at
    // 100 for a hundred layers, where the browser reaches 0.
    let mut d = [100, 100, 100, 255];
    for _ in 0..100 {
        d = stored(&Ink::Solid([0., 0., 0., 1. / 256.]), d);
    }
    let mut theirs = [100, 100, 100, 255];
    for _ in 0..100 {
        theirs = browser([0; 3], 1, theirs);
    }
    assert_eq!((d[0], theirs[0]), (100, 0));
}

#[test]
fn refusal_after_valid_commands_does_not_publish_a_partial_list() {
    let mut writer = Writer::new();
    writer.op(Op::FillRect, &[1., 2., 12., 13.]);
    let accepted = writer.clone().finish();
    writer.op(Op::StrokeGradient, &[6.]);
    assert_eq!(
        canvas_list(&[&writer.finish()], [32; 2]).unwrap_err(),
        CanvasError::Malformed("StrokeGradient: gradient was not defined".into())
    );
    // The outer level `reset` restores to, then the fill.
    assert_eq!(canvas_list(&[&accepted], [32; 2]).unwrap().0.len(), 2);
    let truncated = &accepted[..accepted.len() - 1];
    assert!(matches!(
        canvas_list(&[&accepted, truncated], [32; 2]),
        Err(CanvasError::Malformed(_))
    ));
}

#[test]
fn seeded_style_path_clip_and_gradient_persist_between_callbacks() {
    let mut cx = Context::new([32; 2]).unwrap();
    let first = write(&[
        (Op::FillColor, RED),
        (Op::LinearGradient, &[4., 0., 0., 8., 0.]),
        (Op::Save, &[]),
        (Op::BeginPath, &[]),
        (Op::MoveTo, &[2., 2.]),
        (Op::LineTo, &[20., 2.]),
        (Op::LineTo, &[20., 20.]),
        (Op::Clip, &[0.]),
        (Op::BeginPath, &[]),
        (Op::MoveTo, &[4., 4.]),
        (Op::LineTo, &[9., 4.]),
    ]);
    cx.translate(&[&first]).unwrap();
    let second = write(&[
        (Op::FillRect, &[0., 0., 8., 8.]),
        (Op::LineTo, &[9., 9.]),
        (Op::Fill, &[0.]),
        (Op::ColorStop, &[4., 0., 0., 0., 255., 1.]),
        (Op::Restore, &[]),
    ]);
    let list = cx.translate(&[&second]).unwrap();
    // The clip comes first, then the saved level, then two red fills.
    let check = |list: &PaintList| {
        matches!(
            list.0.as_slice(),
            [
                PainterCommand::Save,
                PainterCommand::Save,
                PainterCommand::Clip { .. },
                PainterCommand::Draw { .. },
                PainterCommand::Draw { .. },
                PainterCommand::Restore,
            ]
        ) && solid(list) == [RED_INK; 2]
            && draws(list)[1].2 == 3
    };
    assert!(check(&list), "{list:?}");
    // A context per callback loses all of it.
    assert!(canvas_list(&[&second], [32; 2]).map_or(true, |l| !check(&l)));
}

#[test]
fn seeded_a_refused_callback_leaves_the_context_as_it_was() {
    let mut cx = Context::new([32; 2]).unwrap();
    cx.translate(&[&write(&[
        (Op::FillColor, RED),
        (Op::LinearGradient, &[1., 0., 0., 8., 0.]),
        (Op::Save, &[]),
        (Op::MoveTo, &[1., 1.]),
        (Op::LineTo, &[9., 1.]),
    ])])
    .unwrap();
    let refused = write(&[
        (Op::FillColor, &[0., 0., 255., 1.]),
        (Op::Restore, &[]),
        (Op::Restore, &[]),
        (Op::BeginPath, &[]),
        (Op::MoveTo, &[30., 30.]),
        (Op::ColorStop, &[1., 0.5, 0., 255., 0., 1.]),
        (Op::RadialGradient, &[2., 0., 0., 1., 0., 0., 4.]),
        (Op::FillText, &[0., 0., 1., 0., 65.]),
    ]);
    assert_eq!(
        cx.translate(&[&refused]).unwrap_err(),
        CanvasError::Unsupported("FillText")
    );
    let after = cx
        .translate(&[&write(&[
            (Op::LineTo, &[9., 9.]),
            (Op::Fill, &[0.]),
            (Op::Restore, &[]),
            (Op::RadialGradient, &[2., 0., 0., 1., 0., 0., 4.]),
        ])])
        .unwrap();
    assert_eq!(solid(&after), [RED_INK]);
    assert_eq!(draws(&after)[0].2, 3, "the path keeps its first two points");
    assert!(matches!(after.0.first(), Some(PainterCommand::Save)));
    assert_eq!(cx.stops(1), 0);
}

#[test]
fn seeded_an_operand_count_past_the_end_is_refused_before_it_is_multiplied() {
    let mut bytes = write(&[(Op::Save, &[])]);
    let n: u32 = 0x2000_0001; // n × 8 wraps to 8 in a 32-bit usize.
    bytes.extend(u32::to_le_bytes(Op::LineDash as u32));
    bytes.extend(n.to_le_bytes());
    bytes.extend([0; 8]);
    let refusal = canvas_list(&[&bytes], [8; 2]).unwrap_err();
    let check = |e: &CanvasError| {
        *e == CanvasError::Malformed(format!("record at byte 16 counts {n} operands; 1 remain"))
    };
    assert!(check(&refusal), "{refusal:?}");
    // The decoder's own refusal is a different one.
    let decoded = exact_canvas::list::records(&bytes).unwrap_err();
    assert!(!check(&CanvasError::Malformed(decoded.0)));
}

/// Every opcode of the record table, in three malformed forms and one
/// well-formed one: each is drawn, read as metadata or refused by name.
#[test]
fn seeded_every_record_kind_is_drawn_read_or_refused_by_name() {
    // A pattern is refused here because this context has no dash unit.
    let refused = [
        "setLineDash without the dash unit",
        "FillText",
        "StrokeText",
    ];
    let mut kinds = 0;
    let mut names = vec![];
    for code in 0..256 {
        let Some(op) = Op::from_code(code) else {
            continue;
        };
        kinds += 1;
        let arity = op.arity().unwrap_or(9);
        let frame = |n: usize, value: f64| {
            let mut bytes = write(&[]);
            bytes.extend(code.to_le_bytes());
            bytes.extend((n as u32).to_le_bytes());
            for _ in 0..n {
                bytes.extend(value.to_le_bytes());
            }
            bytes
        };
        if op.arity().is_some() {
            assert!(
                matches!(
                    canvas_list(&[&frame(arity + 1, 0.)], [8; 2]),
                    Err(CanvasError::Malformed(_))
                ),
                "{op:?} with an extra operand"
            );
        }
        if arity > 0 {
            assert!(
                matches!(
                    canvas_list(&[&frame(arity, f64::NAN)], [8; 2]),
                    Err(CanvasError::Malformed(_))
                ),
                "{op:?} with a NaN operand"
            );
        }
        // A variable-arity record is read at every length without panicking.
        if op.arity().is_none() {
            for n in 0..=arity {
                let _ = canvas_list(&[&frame(n, 1.)], [8; 2]);
            }
        }
        let mut truncated = frame(arity, 1.);
        truncated.pop();
        assert!(
            matches!(
                canvas_list(&[&truncated], [8; 2]),
                Err(CanvasError::Malformed(_))
            ),
            "{op:?} truncated"
        );
        match canvas_list(&[&frame(arity, 1.)], [8; 2]) {
            Err(CanvasError::Unsupported(name)) => names.push(name),
            Ok(_) | Err(CanvasError::Malformed(_)) => {}
            Err(other) => panic!("{op:?}: {other:?}"),
        }
    }
    assert!(kinds >= 50, "the record table has {kinds} kinds");
    assert_eq!(names, refused);
}

#[test]
fn seeded_font_and_image_are_validated_as_metadata() {
    for op in [Op::Font, Op::Image] {
        let mut bytes = write(&[]);
        bytes.extend((op as u32).to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        assert!(
            matches!(
                canvas_list(&[&bytes], [8; 2]),
                Err(CanvasError::Malformed(_))
            ),
            "{op:?} with no operands"
        );
    }
    let list = canvas_list(
        &[&write(&[
            (Op::Font, &[0.; 9]),
            (Op::Image, &[3.]),
            (Op::FillRect, &[0., 0., 4., 4.]),
        ])],
        [8; 2],
    )
    .unwrap();
    assert_eq!(draws(&list).len(), 1);
}

#[test]
fn seeded_every_unbounded_operator_erases_under_a_dashed_path_whose_dashes_cover_nothing() {
    for name in [
        "copy",
        "source-in",
        "source-out",
        "destination-in",
        "destination-atop",
    ] {
        let at = exact_canvas::COMPOSITE
            .iter()
            .position(|c| *c == name)
            .unwrap() as f64;
        let list = Context::new([32; 2])
            .unwrap()
            .with_dashes(crate::dash_double::COVERS_NOTHING)
            .translate(&[&write(&[
                (Op::Composite, &[at]),
                (Op::LineDash, &[0., 6.]),
                (Op::MoveTo, &[2., 4.]),
                (Op::LineTo, &[30., 4.]),
                (Op::Stroke, &[]),
            ])])
            .unwrap();
        let check = |list: &PaintList| {
            draws(list)
                .iter()
                .any(|&(_, op, verbs)| op.unbounded() && verbs == 0)
        };
        assert!(check(&list), "{name}: {list:?}");
        assert!(!check(&PaintList::default()));
    }
}

#[test]
fn seeded_a_redefined_image_id_is_refused_and_keeps_its_image() {
    let mut cx = tile_context();
    cx.add_image(
        "other",
        crate::Image {
            width: 1,
            height: 1,
            pixels: vec![[0, 0, 200, 200]],
        },
    )
    .unwrap();
    cx.translate(&[&write(&[(Op::Image, &image_record(1.))])])
        .unwrap();
    let mut other = vec![1.];
    exact_canvas::list::text_operands("other", &mut other);
    let refused = cx.translate(&[&write(&[(Op::Image, &other)])]);
    assert_eq!(
        refused.unwrap_err(),
        CanvasError::Malformed("Image: image id already defined".into())
    );
    let list = cx
        .translate(&[&write(&[
            (Op::ImageSmoothing, &[0., 0.]),
            (Op::DrawImage, &[1., 0., 0., 1., 1., 0., 0., 4., 4.]),
        ])])
        .unwrap();
    let Some((Ink::Shaded(shade), ..)) = draws(&list).last().copied() else {
        panic!("expected the image");
    };
    // Texel (0, 0) of the tile, opaque black; the seed, the other image's.
    assert_eq!(shade.sample(1, 1), [0., 0., 0., 1.]);
    assert_ne!(shade.sample(1, 1)[2], 200. / 255.);
}

#[test]
fn seeded_an_image_supplied_after_its_definition_is_drawn() {
    let mut cx = Context::new([16; 2]).unwrap();
    let mut late = vec![1.];
    exact_canvas::list::text_operands("late", &mut late);
    let draw = write(&[(Op::DrawImage, &[1., 0., 0., 1., 1., 0., 0., 4., 4.])]);
    cx.translate(&[&write(&[(Op::Image, &late)])]).unwrap();
    // The seed: before the host supplies it, the draw is refused by name.
    assert_eq!(
        cx.translate(&[&draw]).unwrap_err(),
        CanvasError::Unsupported("an image its host has not supplied")
    );
    cx.add_image(
        "late",
        crate::Image {
            width: 1,
            height: 1,
            pixels: vec![[9, 9, 9, 255]],
        },
    )
    .unwrap();
    assert_eq!(draws(&cx.translate(&[&draw]).unwrap()).len(), 1);
}

#[test]
fn seeded_a_recorded_source_past_the_image_is_clipped_to_it() {
    // A recording made for a 2 x 2 image drawn from a 1 x 1 one: its source
    // and destination are clipped in proportion, and no sample reads past it.
    let mut cx = Context::new([16; 2]).unwrap();
    cx.add_image(
        "tile",
        crate::Image {
            width: 1,
            height: 1,
            pixels: vec![[0, 0, 0, 255]],
        },
    )
    .unwrap();
    let list = cx
        .translate(&[&write(&[
            (Op::Image, &image_record(1.)),
            (Op::DrawImage, &[1., 0., 0., 2., 2., 0., 0., 8., 8.]),
        ])])
        .unwrap();
    let Some(&(Ink::Shaded(shade), _, verbs)) = draws(&list).last() else {
        panic!("expected the image");
    };
    assert!(verbs > 0);
    for (x, y) in [(0, 0), (3, 3), (7, 7), (15, 15)] {
        assert!(shade.sample(x, y)[3] <= 1.);
    }
}

#[test]
fn seeded_a_shadow_is_offset_before_its_outline_is_clipped_to_the_device() {
    let far = 2_000_000.;
    let list = canvas_list(
        &[&write(&[
            (Op::ShadowColor, &[0., 0., 0., 1.]),
            (Op::ShadowOffset, &[-far, 0.]),
            (Op::FillRect, &[far + 4., 4., 8., 8.]),
        ])],
        [32; 2],
    )
    .unwrap();
    let shadow = match &list.0[..] {
        [
            ..,
            PainterCommand::Draw { path, .. },
            PainterCommand::Draw { .. },
        ] => path.clone(),
        other => panic!("expected the shadow and the shape: {other:?}"),
    };
    let xs: Vec<f32> = shadow
        .verbs()
        .iter()
        .filter_map(|v| match v {
            PathVerb::Move(p) | PathVerb::Line(p) => Some(p[0]),
            _ => None,
        })
        .collect();
    // The shadow's rectangle is on the canvas, from x = 4 to 12; the seed,
    // the shape clipped to 2^20 and then moved, would put it far off it.
    assert!(xs.iter().all(|x| (4. ..=12.).contains(x)), "{xs:?}");
    assert!(!(4. ..=12.).contains(&((1u32 << 20) as f32 - far as f32)));
}

#[test]
fn seeded_a_paint_time_translation_leaves_a_resolved_stroke_unchanged() {
    let stroke = |translate: f64| {
        let list = canvas_list(
            &[&write(&[
                (Op::MoveTo, &[3., 5.]),
                (Op::LineTo, &[3.25, 5.]),
                (Op::LineTo, &[3.25, 5.5]),
                (Op::SetTransform, &[1., 0., 0., 1., translate, 0.]),
                (Op::LineWidth, &[0.5]),
                (Op::Stroke, &[]),
            ])],
            [32; 2],
        )
        .unwrap();
        format!("{:?}", list.0)
    };
    assert_eq!(stroke(0.), stroke(268_435_456.));
}

#[test]
fn seeded_repeated_fills_share_one_device_path() {
    let n = 64;
    let mut seq: Vec<(Op, Vec<f64>)> = vec![(Op::MoveTo, vec![0., 0.])];
    for x in 1..=n {
        seq.push((Op::LineTo, vec![x as f64, 4.]));
    }
    seq.extend((0..n).map(|_| (Op::Fill, vec![0.])));
    let mut w = Writer::new();
    for (op, v) in &seq {
        w.op(*op, v);
    }
    let list = canvas_list(&[&w.finish()], [128; 2]).unwrap();
    let paths: Vec<_> = list
        .0
        .iter()
        .filter_map(|c| match c {
            PainterCommand::Draw { path, .. } => Some(path),
            _ => None,
        })
        .collect();
    assert_eq!(paths.len(), n);
    assert!(paths.iter().all(|p| std::sync::Arc::ptr_eq(p, paths[0])));
}

#[test]
fn seeded_a_recording_that_would_exhaust_memory_is_refused_by_name() {
    // Alternating stops and fills: each fill would snapshot every stop so far.
    let mut w = Writer::new();
    w.op(Op::LinearGradient, &[0., 0., 0., 8., 0.]);
    w.op(Op::FillGradient, &[0.]);
    for i in 0..4096 {
        w.op(Op::ColorStop, &[0., f64::from(i) / 4096., 0., 0., 0., 1.]);
        w.op(Op::FillRect, &[0., 0., 4., 4.]);
    }
    assert_eq!(
        canvas_list(&[&w.finish()], [8; 2]).unwrap_err(),
        CanvasError::Exhausted("a gradient stop snapshot")
    );
    // Curves that never flatten, filled again after each new one.
    let mut w = Writer::new();
    w.op(Op::MoveTo, &[0., 0.]);
    for _ in 0..64 {
        w.op(Op::CubicTo, &[1e30, 0., -1e30, 1e30, 1e30, 1e30]);
        w.op(Op::Fill, &[0.]);
    }
    assert_eq!(
        canvas_list(&[&w.finish()], [8; 2]).unwrap_err(),
        CanvasError::Exhausted("a flattened path")
    );
}

#[test]
fn a_seal_does_not_reset_the_path_saved_state_or_gradient_object() {
    let sequence: &[(Op, &[f64])] = &[
        (Op::LinearGradient, &[1., 0., 0., 15., 15.]),
        (Op::ColorStop, &[1., 0., 111., 255., 0., 1.]),
        (Op::FillGradient, &[1.]),
        (Op::Save, &[]),
        (Op::FillColor, &[0., 0., 255., 0.25]),
        (Op::MoveTo, &[1., 1.]),
        (Op::LineTo, &[31., 31.]),
        (Op::LineTo, &[31., 1.]),
        (Op::Restore, &[]),
        (Op::ColorStop, &[1., 1., 255., 0., 255., 0.5]),
        (Op::Fill, &[0.]),
    ];
    let cold = canvas_list(&[&write(sequence)], [32; 2]).unwrap();
    for split in 0..=sequence.len() {
        let (head, tail) = sequence.split_at(split);
        let sealed = canvas_list(&[&write(head), &write(tail)], [32; 2]).unwrap();
        assert_eq!(format!("{cold:?}"), format!("{sealed:?}"), "seal {split}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_extra_translation_is_outside_the_record_and_geometry_law() {
    for n in [8, 64] {
        let mut w = Writer::new();
        for _ in 0..n {
            w.op(Op::Save, &[]);
        }
        w.op(Op::MoveTo, &[0., 0.]);
        for x in 1..=n {
            w.op(Op::LineTo, &[x as f64, 4.]);
        }
        for _ in 0..2 {
            w.op(Op::Fill, &[0.]);
        }
        for _ in 0..n {
            w.op(Op::Restore, &[]);
        }
        let bytes = w.finish();
        let begin = std::time::Instant::now();
        let mut cx = Context::new([128; 2]).unwrap();
        // Records once, operands once, and the shared path's verbs once.
        let check = |work: &translate::Work| {
            work.records == 3 * n + 3 && work.operands == 2 * n + 4 && work.path_verbs == n + 1
        };
        cx.translate(&[&bytes]).unwrap();
        assert!(check(&cx.work));
        eprintln!(
            "translate n={n} records={} operands={} path={} wall={:?}",
            cx.work.records,
            cx.work.operands,
            cx.work.path_verbs,
            begin.elapsed()
        );
        cx.translate(&[&bytes]).unwrap();
        assert!(
            !check(&cx.work),
            "re-reading the full unchanged recording missed the bound"
        );
    }
}

#[test]
fn seeded_zero_length_subpaths_draw_their_caps() {
    let stroke = |cap: f64, closed: bool| {
        let mut seq: Vec<(Op, &[f64])> = vec![
            (Op::LineWidth, &[8.]),
            (Op::LineCap, std::slice::from_ref(&cap)),
            (Op::MoveTo, &[20., 20.]),
        ];
        seq.push(if closed {
            (Op::ClosePath, &[])
        } else {
            (Op::LineTo, &[20., 20.])
        });
        seq.push((Op::Stroke, &[]));
        let list = canvas_list(&[&write(&seq)], [32; 2]).unwrap();
        draws(&list).first().map_or(0, |d| d.2)
    };
    for closed in [false, true] {
        assert!(stroke(1., closed) > 8, "round");
        assert_eq!(stroke(2., closed), 5, "square: four sides and a close");
        assert_eq!(stroke(0., closed), 0, "butt");
    }
    // A lone moveTo draws nothing.
    let lone = write(&[
        (Op::LineCap, &[1.]),
        (Op::MoveTo, &[2., 2.]),
        (Op::Stroke, &[]),
    ]);
    assert!(draws(&canvas_list(&[&lone], [32; 2]).unwrap()).is_empty());
}

#[test]
fn seeded_an_aliased_clear_steps_its_edges_as_the_browser_does() {
    use exact_gpu_painter::{Allowance, Transform};
    // The right edge crosses row 29's centre 0.0034 pixel right of 43.5;
    // the browser's fixed-point edge reaches 43.488 and leaves pixel 43.
    let t = Transform([1.1875, 0.125, 0.25, 0.925, 2., 4.]);
    let rows = crate::shapes::aliased([0., 0., 30., 30.], t, [64; 2], &mut Allowance::unlimited());
    let row = |y: f32| {
        let contours = rows.as_ref().unwrap().flatten(Transform::identity());
        contours
            .iter()
            .find(|c| c.points[0][1] == y)
            .map(|c| c.points[1][0])
    };
    let check = |right: Option<f32>| right == Some(43.);
    assert!(check(row(29.)), "{:?}", row(29.));
    // Pixel-centre membership against the exact edge would clear pixel 43.
    let exact = 37.625 + (29.5 - 7.75) / (35.5 - 7.75) * 7.5;
    assert!(!check(Some(((exact + 0.5) as i32) as f32)));
}

fn composite_index(name: &str) -> f64 {
    exact_canvas::COMPOSITE
        .iter()
        .position(|&n| n == name)
        .unwrap() as f64
}

#[test]
fn seeded_every_operator_draws_under_a_clip_and_by_its_name() {
    let fill = |name: &str, clipped: bool| {
        let op = [composite_index(name)];
        let mut records: Vec<(Op, &[f64])> = vec![];
        if clipped {
            records.extend([
                (Op::MoveTo, &[1., 1.][..]),
                (Op::LineTo, &[9., 1.][..]),
                (Op::LineTo, &[9., 9.][..]),
                (Op::Clip, &[0.][..]),
            ]);
        }
        records.extend([
            (Op::Composite, &op[..]),
            (Op::FillRect, &[2., 2., 5., 5.][..]),
        ]);
        let mut cx = Context::new([16; 2]).unwrap();
        cx.translate(&[&write(&records)])
            .map(|l| draws(&l).last().map(|d| d.1))
    };
    let drawn = exact_canvas::COMPOSITE
        .iter()
        .filter(|&&name| fill(name, false).is_ok())
        .count();
    assert_eq!(drawn, exact_canvas::COMPOSITE.len());
    assert_eq!(drawn, 26);
    assert_eq!(fill("xor", true), Ok(Some(CompositeOp::Xor)));
    assert_eq!(fill("source-in", false), Ok(Some(CompositeOp::SourceIn)));
    assert_eq!(fill("source-in", true), Ok(Some(CompositeOp::SourceIn)));
    assert_eq!(fill("multiply", true), Ok(Some(CompositeOp::Multiply)));
    assert_eq!(fill("luminosity", false), Ok(Some(CompositeOp::Luminosity)));
    assert_eq!(fill("color", false), Ok(Some(CompositeOp::Color)));
}

#[test]
fn seeded_an_offset_shadow_is_the_shape_moved_and_drawn_first() {
    let shadowed = |blur: f64| {
        canvas_list(
            &[&write(&[
                (Op::ShadowColor, &[255., 0., 0., 0.5]),
                (Op::ShadowOffset, &[3., -2.]),
                (Op::ShadowBlur, &[blur]),
                (Op::FillRect, &[1., 4., 5., 6.]),
            ])],
            [16; 2],
        )
    };
    let list = shadowed(0.).unwrap();
    let corners = |i: usize| match &list.0[1..][i] {
        PainterCommand::Draw { path, .. } => path.verbs()[0].clone(),
        _ => unreachable!(),
    };
    assert_eq!(draws(&list).len(), 2, "the shadow, then the shape");
    assert!(matches!(corners(0), PathVerb::Move([4., 2.])));
    assert!(matches!(corners(1), PathVerb::Move([1., 4.])));
    // A blur of 2 is a deviation of one pixel.
    let blurred = shadowed(2.).unwrap();
    assert!(matches!(
        blurred.0[1],
        PainterCommand::Blurred { sigma: 1., .. }
    ));
    // A transparent shadow colour, or no offset or blur, draws no shadow.
    let plain = canvas_list(
        &[&write(&[
            (Op::ShadowColor, &[255., 0., 0., 0.]),
            (Op::ShadowOffset, &[3., -2.]),
            (Op::FillRect, &[1., 4., 5., 6.]),
        ])],
        [16; 2],
    )
    .unwrap();
    assert_eq!(draws(&plain).len(), 1);
}

#[test]
fn seeded_put_image_data_replaces_its_pixels_outside_the_clip_and_matrix() {
    // Two pixels at (14, 3) and (15, 3) on a 16-pixel canvas, the second
    // off the right edge is dropped; red 200 at alpha 51, then opaque blue.
    let pixel = |r: f64, g: f64, b: f64, a: f64| r * 16_777_216. + g * 65_536. + b * 256. + a;
    let list = canvas_list(
        &[&write(&[
            (Op::SetTransform, &[2., 0., 0., 2., 5., 5.]),
            (Op::Save, &[]),
            (Op::MoveTo, &[0., 0.]),
            (Op::LineTo, &[4., 0.]),
            (Op::LineTo, &[4., 4.]),
            (Op::Clip, &[0.]),
            (
                Op::PutImageData,
                &[
                    15.,
                    3.,
                    2.,
                    1.,
                    pixel(200., 0., 0., 51.),
                    pixel(0., 0., 255., 255.),
                ],
            ),
        ])],
        [16; 2],
    )
    .unwrap();
    let kinds: Vec<_> = list
        .0
        .iter()
        .map(|c| match c {
            PainterCommand::Save => "save",
            PainterCommand::Restore => "restore",
            PainterCommand::Clip { .. } => "clip",
            PainterCommand::Draw { .. } => "draw",
            _ => "other",
        })
        .collect();
    // The outer level, the clip, then back out, the erase and the add, and
    // the clip rebuilt.
    assert_eq!(
        kinds,
        [
            "save", "save", "clip", "restore", "restore", "save", "draw", "draw", "save", "clip"
        ]
    );
    let Some(PainterCommand::Draw {
        ink: Ink::Shaded(data),
        op,
        ..
    }) = list.0.get(7)
    else {
        panic!("expected the added pixels");
    };
    assert_eq!(*op, CompositeOp::Lighter);
    let stored = |c: f32| (c * 255.).round() as u8;
    assert_eq!(data.sample(15, 3).map(stored), [40, 0, 0, 51]);
    // The seed: unpremultiplied, the red would store 200.
    assert_ne!(stored(200. / 255.), 40);
}

fn tile_context() -> Context {
    let mut cx = Context::new([16; 2]).unwrap();
    let mut pixels = vec![[0; 4]; 4];
    pixels[0] = [0, 0, 0, 255];
    cx.add_image(
        "tile",
        crate::Image {
            width: 2,
            height: 2,
            pixels,
        },
    )
    .unwrap();
    cx
}

fn image_record(id: f64) -> Vec<f64> {
    let mut operands = vec![id];
    exact_canvas::list::text_operands("tile", &mut operands);
    operands
}

#[test]
fn seeded_a_pattern_repeats_its_image_and_draw_image_clamps_its_source() {
    let image = image_record(1.);
    let sample = |records: &[(Op, &[f64])], x: u32, y: u32| {
        let list = tile_context().translate(&[&write(records)]).unwrap();
        match draws(&list).last().map(|d| d.0) {
            Some(Ink::Shaded(shade)) => shade.sample(x, y)[3],
            _ => panic!("expected a shaded draw"),
        }
    };
    let sharp: &[f64] = &[0., 0.];
    let (repeat, once): (&[f64], &[f64]) = (&[2., 1., 0.], &[2., 1., 3.]);
    let pattern = |rep| {
        [
            (Op::Image, &image[..]),
            (Op::ImageSmoothing, sharp),
            (Op::Pattern, rep),
            (Op::FillPattern, &[2.][..]),
            (Op::FillRect, &[0., 0., 8., 8.][..]),
        ]
    };
    // Pixel (2, 2) is texel (0, 0) again when the pattern repeats; with
    // no-repeat (the seed) it is outside the image.
    assert_eq!(sample(&pattern(repeat), 2, 2), 1.);
    assert_eq!(sample(&pattern(once), 2, 2), 0.);
    // drawImage of texel (0, 0) alone over 4 x 4 pixels: every pixel black.
    let draw = [
        (Op::Image, &image[..]),
        (Op::ImageSmoothing, sharp),
        (Op::DrawImage, &[1., 0., 0., 1., 1., 0., 0., 4., 4.][..]),
    ];
    assert_eq!(sample(&draw, 3, 3), 1.);
    let high = [
        (Op::Image, &image[..]),
        (Op::ImageSmoothing, &[1., 2.][..]),
        (Op::DrawImage, &[1., 0., 0., 2., 2., 0., 0., 4., 4.][..]),
    ];
    assert_eq!(
        tile_context().translate(&[&write(&high)]).unwrap_err(),
        CanvasError::Unsupported("imageSmoothingQuality high")
    );
}

#[test]
fn seeded_a_refused_callback_leaves_images_and_patterns_as_they_were() {
    let image = image_record(1.);
    let mut cx = tile_context();
    // The first callback defines image 1 and pattern 2.
    cx.translate(&[&write(&[
        (Op::Image, &image[..]),
        (Op::Pattern, &[2., 1., 0.]),
    ])])
    .unwrap();
    // The second defines pattern 3, moves pattern 2, then is refused.
    let refused = write(&[
        (Op::Pattern, &[3., 1., 3.]),
        (Op::PatternTransform, &[2., 2., 0., 0., 2., 0., 0.]),
        (Op::FillText, &[0., 0., 1., 0., 65.]),
    ]);
    assert!(cx.translate(&[&refused]).is_err());
    let fill = |cx: &mut Context, id: f64| {
        cx.translate(&[&write(&[
            (Op::ImageSmoothing, &[0., 0.]),
            (Op::FillPattern, &[id]),
            (Op::FillRect, &[0., 0., 8., 8.]),
        ])])
    };
    // Pattern 3 is gone, and pattern 2 still repeats every two pixels.
    assert!(matches!(fill(&mut cx, 3.), Err(CanvasError::Malformed(_))));
    let list = fill(&mut cx, 2.).unwrap();
    let Some((Ink::Shaded(shade), ..)) = draws(&list).last().copied() else {
        panic!("expected the pattern");
    };
    assert_eq!([shade.sample(2, 0)[3], shade.sample(1, 0)[3]], [1., 0.]);
    // The seed: the moved pattern would put texel (0, 0) over pixels 0 to 3.
    let mut kept = tile_context();
    kept.translate(&[&write(&[
        (Op::Image, &image[..]),
        (Op::Pattern, &[2., 1., 0.]),
        (Op::PatternTransform, &[2., 2., 0., 0., 2., 0., 0.]),
    ])])
    .unwrap();
    let list = fill(&mut kept, 2.).unwrap();
    let Some((Ink::Shaded(shade), ..)) = draws(&list).last().copied() else {
        panic!("expected the pattern");
    };
    assert_ne!([shade.sample(2, 0)[3], shade.sample(1, 0)[3]], [1., 0.]);
}

#[test]
fn seeded_an_image_pixel_whose_centre_maps_onto_its_source_edge_is_transparent() {
    // drawImage(tile, 0, 0, 1, 1, 2, 2.5, 4, 4): row 2's centre maps onto
    // the source's top edge, which the pinned browser leaves transparent;
    // row 3's maps inside.
    let mut cx = tile_context();
    let list = cx
        .translate(&[&write(&[
            (Op::Image, &image_record(1.)),
            (Op::ImageSmoothing, &[0., 0.]),
            (Op::DrawImage, &[1., 0., 0., 1., 1., 2., 2.5, 4., 4.]),
        ])])
        .unwrap();
    let Some((Ink::Shaded(shade), ..)) = draws(&list).last().copied() else {
        panic!("expected the image");
    };
    assert_eq!(shade.sample(3, 2)[3], 0.);
    assert_eq!(shade.sample(3, 3)[3], 1.);
}
