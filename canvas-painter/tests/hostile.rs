//! Hostile record lists and images, generated with extreme and inconsistent
//! parameters and drawn end to end (translation, rasterisation, every
//! sample a draw takes, submission) under a counting allocator: no panic,
//! each refusal named and leaving the context as it was, and the bytes held
//! at once under a stated bound.
use exact_canvas::list::{Op, Writer, text_operands};
use exact_canvas_painter::{CanvasError, Context, IMAGE_BYTES, Image};
#[path = "support/generated.rs"]
mod generated;
use exact_gpu_device::*;
use exact_gpu_painter::*;
use generated::{Random, hostile, image, setup};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

/// Bytes live on this thread while counting, and their peak.
struct Counting;
thread_local! {
    static COUNT: Cell<(bool, i64, i64)> = const { Cell::new((false, 0, 0)) };
}
fn note(bytes: i64) {
    let _ = COUNT.try_with(|c| {
        let (on, live, peak) = c.get();
        if on {
            c.set((on, live + bytes, peak.max(live + bytes)));
        }
    });
}
// SAFETY: every call is forwarded to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note(layout.size() as i64);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        note(-(layout.size() as i64));
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        note(size as i64 - layout.size() as i64);
        unsafe { System.realloc(ptr, layout, size) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The peak of bytes allocated and still held while `f` runs.
fn peak<T>(f: impl FnOnce() -> T) -> (T, u64) {
    COUNT.with(|c| c.set((true, 0, 0)));
    let out = f();
    let (_, _, peak) = COUNT.with(|c| c.replace((false, 0, 0)));
    (out, peak.max(0) as u64)
}

/// A device that accepts and completes each frame at once, keeping
/// nothing: the painter's bytes are what is counted.
#[derive(Default)]
struct Completing(Vec<Reply>);
impl Device for Completing {
    fn compiles_source(&self) -> bool {
        true
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn generation(&self) -> u32 {
        1
    }
    fn submit(&mut self, submission: SubmissionId, _: &Frame) {
        let reply = |body| Reply {
            submission,
            generation: 1,
            body,
        };
        self.0.push(reply(ReplyBody::Committed));
        self.0.push(reply(ReplyBody::Readback {
            id: submission.0,
            width: 1,
            height: 1,
            format: Format::R8Unorm,
            bytes: vec![0],
        }));
    }
    fn poll(&mut self) -> Vec<Reply> {
        std::mem::take(&mut self.0)
    }
}

const SIZE: u32 = 64;
/// Bytes one hostile callback may hold at once: the blur scratch cap and
/// the list's points, with room for the context's own maps.
const PEAK_BYTES: u64 = 48 << 20;

/// Translate, rasterise, sample and submit one callback, its frames dropped.
fn draw(cx: &mut Context, list: &[u8]) -> Result<usize, String> {
    let list = cx.translate(&[list]).map_err(|e| e.to_string())?;
    let mut device = Completing::default();
    // The adapter accepts every operator, so the painter has the module
    // that reads the destination.
    let mut painter =
        Painter::new(ShaderKey([0; 32]), 16, SubmissionId(10)).with_destination(ShaderKey([1; 32]));
    let mut replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), SIZE, SIZE, &list);
    let mut steps = 0;
    // The adapter accepted the callback: the painter must draw it.
    while painter
        .step(&mut device, &mut replay)
        .unwrap_or_else(|e| panic!("an accepted list the painter refused: {e}"))
        != Progress::Complete
    {
        steps += 1;
        assert!(steps < 10_000, "a replay that never completes");
    }
    Ok(steps)
}

/// Callbacks that read what a context keeps, each on its own so one refusal
/// hides nothing: the state's paint, matrix, alpha, operator and shadow,
/// each pattern and each image.
fn probes() -> Vec<Vec<u8>> {
    let one = |records: &[(Op, &[f64])]| {
        let mut w = Writer::new();
        for (op, operands) in records {
            w.op(*op, operands);
        }
        w.finish()
    };
    let mut out = vec![one(&[(Op::FillRect, &[1., 1., 5., 5.])])];
    for id in 0..4 {
        let (id, pattern) = (f64::from(id), f64::from(id) + 10.);
        out.push(one(&[
            (Op::FillPattern, &[pattern]),
            (Op::FillRect, &[1., 1., 5., 5.]),
        ]));
        out.push(one(&[(
            Op::DrawImage,
            &[id, 0., 0., 1., 1., 2., 2., 9., 9.],
        )]));
    }
    out
}

#[test]
fn hostile_lists_are_drawn_or_refused_by_name_within_their_bounds() {
    let (mut drawn, mut refused, mut worst) = (0, 0, 0);
    let mut random = Random(0x5eed);
    for case in 0..400 {
        // Two contexts given the same accepted callbacks: a refusal must
        // leave the first as the second is.
        let mut contexts = [0, 1].map(|_| setup(SIZE));
        for _ in 0..3 {
            let list = hostile(&mut random);
            let (result, bytes) = peak(|| draw(&mut contexts[0], &list));
            worst = worst.max(bytes);
            assert!(bytes <= PEAK_BYTES, "case {case}: {bytes} B");
            match result {
                Ok(_) => {
                    drawn += 1;
                    draw(&mut contexts[1], &list).expect("the same callback is accepted again");
                }
                Err(reason) => {
                    if std::env::var_os("HOSTILE_REASONS").is_some() {
                        eprintln!("{reason}");
                    }
                    refused += 1;
                    assert!(!reason.is_empty());
                }
            }
            if case % 2 == 0 {
                // An image supplied after the list named it.
                for cx in &mut contexts {
                    let _ = cx.add_image("late", image(2, 2, [200, 0, 0, 255]));
                }
            }
        }
        let probe = probes();
        let lists = contexts.map(|mut cx| {
            probe
                .iter()
                .map(|p| format!("{:?}", cx.translate(&[p])))
                .collect::<Vec<_>>()
        });
        assert_eq!(
            lists[0], lists[1],
            "case {case}: a refusal changed the context"
        );
        if case == 0 {
            // The seed: one accepted callback more on the first context
            // (pattern 10 moved) is seen by the probe.
            let moved = {
                let mut w = Writer::new();
                w.op(Op::PatternTransform, &[10., 3., 0., 0., 3., 0., 0.]);
                w.finish()
            };
            let mut seeded = [0, 1].map(|_| {
                let mut cx = Context::new([SIZE; 2])
                    .unwrap()
                    .with_dashes(exact_canvas_painter_dash::DASHES);
                cx.add_image("a", image(3, 2, [10, 20, 30, 255])).unwrap();
                let mut w = Writer::new();
                let mut operands = vec![0.];
                text_operands("a", &mut operands);
                w.op(Op::Image, &operands);
                w.op(Op::Pattern, &[10., 0., 0.]);
                cx.translate(&[&w.finish()]).unwrap();
                cx
            });
            seeded[0].translate(&[&moved]).unwrap();
            let [a, b] = seeded.map(|mut cx| {
                probe
                    .iter()
                    .map(|p| format!("{:?}", cx.translate(&[p])))
                    .collect::<Vec<_>>()
            });
            assert_ne!(a, b, "the probe misses a changed pattern");
        }
    }
    eprintln!("hostile: {drawn} drawn, {refused} refused, peak {worst} B");
    // The generator feeds the check only if the product draws what it makes.
    assert!(
        drawn >= 400 && refused >= 200,
        "{drawn} drawn, {refused} refused"
    );
}

#[test]
fn hostile_images_are_refused_by_name_and_charged_while_held() {
    let mut cx = Context::new([SIZE; 2])
        .unwrap()
        .with_dashes(exact_canvas_painter_dash::DASHES);
    for bad in [
        Image {
            width: 2,
            height: 2,
            pixels: vec![[0; 4]],
        },
        Image {
            width: u32::MAX,
            height: u32::MAX,
            pixels: vec![],
        },
        image(0, 5, [0; 4]),
    ] {
        assert!(matches!(
            cx.add_image("x", bad),
            Err(CanvasError::Malformed(_))
        ));
    }
    // Thousands of images: accepted until their bytes reach the cap.
    let tile = 64 * 64 * 4;
    let (mut accepted, mut refusal) = (0u64, None);
    for i in 0..5000 {
        match cx.add_image(&format!("tile{i}"), image(64, 64, [1, 2, 3, 255])) {
            Ok(()) => accepted += 1,
            Err(e) => {
                refusal = Some(e);
                break;
            }
        }
    }
    assert_eq!(accepted, IMAGE_BYTES / tile);
    assert_eq!(
        refusal,
        Some(CanvasError::Over("decoded image bytes", IMAGE_BYTES))
    );
    // A source is supplied once; the second supply is refused.
    assert!(cx.add_image("tile0", image(1, 1, [0; 4])).is_err());
    // An enormous pattern: the image at the cap, repeated across the canvas
    // under an extreme matrix, every covered pixel sampled once.
    let mut big = Context::new([SIZE; 2])
        .unwrap()
        .with_dashes(exact_canvas_painter_dash::DASHES);
    big.add_image("big", image(4096, 4096, [0, 0, 90, 255]))
        .unwrap();
    let mut w = Writer::new();
    let mut operands = vec![1.];
    text_operands("big", &mut operands);
    w.op(Op::Image, &operands);
    w.op(Op::Pattern, &[2., 1., 0.]);
    w.op(
        Op::PatternTransform,
        &[2., 1e30, 0., 0., 1e-30, 3.4e38, -3.4e38],
    );
    w.op(Op::FillPattern, &[2.]);
    w.op(Op::FillRect, &[0., 0., 64., 64.]);
    let list = w.finish();
    let (result, bytes) = peak(|| draw(&mut big, &list));
    eprintln!("enormous pattern: {result:?}, peak {bytes} B");
    assert!(bytes <= PEAK_BYTES);
}

/// Very large finite cubics, dashed. The measure halves each eight times,
/// as the browser's does: 256 chords, each halving and chord a step taken
/// from the callback's point allowance. A short list is measured and then
/// refused by name, its length being more dashes than one stroke may take;
/// a list of 8,192 is refused as exhausted while it is measured. The bytes
/// held do not grow with the number of curves.
#[test]
fn hostile_dashed_cubics_are_refused_within_the_allowance() {
    let list = |curves: usize| {
        let mut w = Writer::new();
        w.op(Op::LineDash, &[3., 2.]);
        w.op(Op::BeginPath, &[]);
        let k = 1e15;
        for i in 0..curves {
            let x = i as f64;
            w.op(Op::MoveTo, &[x, 0.]);
            w.op(Op::CubicTo, &[k, -k, -k, k, x + 1., 1.]);
        }
        w.op(Op::Stroke, &[]);
        w.finish()
    };
    let peaks = [4, 16, 8192].map(|curves| {
        let mut cx = setup(SIZE);
        let (result, bytes) = peak(|| cx.translate(&[&list(curves)]).map(|_| ()));
        eprintln!("{curves} hostile dashed cubics: {result:?}, peak {bytes} B");
        let refused = match curves {
            8192 => matches!(result, Err(CanvasError::Exhausted(_))),
            _ => matches!(
                result,
                Err(CanvasError::Unsupported("setLineDash stroke complexity"))
            ),
        };
        assert!(refused, "{curves} cubics: {result:?}");
        bytes
    });
    assert!(peaks[1] <= peaks[0] + (1 << 20), "{peaks:?}");
    assert!(peaks.iter().all(|&b| b <= PEAK_BYTES * 2), "{peaks:?}");
}

#[test]
fn negative_shadow_blur_and_bad_enum_floats_are_refused_as_malformed() {
    let mut cx = setup(SIZE);
    let cases: &[&[(Op, &[f64])]] = &[
        &[
            (Op::ShadowColor, &[0., 0., 0., 1.]),
            (Op::ShadowBlur, &[-4.]),
            (Op::FillRect, &[0., 0., 10., 10.]),
        ],
        &[(Op::Pattern, &[12., 0., -5.])],
        &[(Op::Pattern, &[12., 0., 1.5])],
        &[(Op::ImageSmoothing, &[-1., 0.])],
        &[(Op::ImageSmoothing, &[1., -1.])],
        &[(Op::ImageSmoothing, &[0.5, 0.])],
        &[(Op::ImageSmoothing, &[1., 3.])],
        &[(Op::LineCap, &[-1.])],
        &[(Op::Fill, &[2.])],
    ];
    for ops in cases {
        let mut w = Writer::new();
        for (op, args) in *ops {
            w.op(*op, args);
        }
        let err = cx.translate(&[&w.finish()]).unwrap_err();
        assert!(
            matches!(err, CanvasError::Malformed(_)),
            "expected Malformed for {ops:?}, got {err:?}"
        );
    }
}
