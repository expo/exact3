use super::*;
#[path = "../tests/support/build.rs"]
mod build;
use build::Build;
use exact_gpu_device::{Capabilities, Recorder};

struct Delayed(Recorder, bool, usize);
impl Device for Delayed {
    fn compiles_source(&self) -> bool {
        self.0.compiles_source()
    }
    fn capabilities(&self) -> Capabilities {
        self.0.capabilities()
    }
    fn generation(&self) -> u32 {
        self.0.generation()
    }
    fn poll(&mut self) -> Vec<Reply> {
        if self.1 {
            return vec![];
        }
        let replies = self.0.poll();
        self.2 += replies
            .iter()
            .filter(|r| matches!(r.body, ReplyBody::Refused(_)))
            .count();
        replies
    }
    fn submit(&mut self, id: SubmissionId, frame: &Frame) {
        self.0.submit(id, frame)
    }
}

/// Start a trim while the painter's creation is pending, refuse that
/// creation, finish the trim, and step a fresh list. `leave_trimming` is the
/// seed: the trim flag the refused path once left set.
fn step_after_refused_creation(leave_trimming: bool) -> Result<Progress, String> {
    let mut d = Delayed(Recorder::new(1, Capabilities::default()), true, 0);
    let mut p = Painter::new(ShaderKey([0; 32]), 16, SubmissionId(10));
    let mut draws = PaintList::default();
    draws.fill_rect(
        0.,
        0.,
        2.,
        2.,
        Color {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        },
    );
    let replay = |draws: &PaintList| Replay::new(Handle::new(1, 1), Handle::new(1, 1), 4, 4, draws);
    assert_eq!(p.step(&mut d, &mut replay(&draws)), Ok(Progress::Submitted));
    assert_eq!(p.trim_step(&mut d), Ok(Progress::Pending));
    d.1 = false;
    assert_eq!(p.trim_step(&mut d), Ok(Progress::Complete));
    assert_eq!(d.2, 1);
    assert!(d.0.frames().is_empty());
    assert_eq!(p.charged_bytes(), 0);
    p.trimming |= leave_trimming;
    p.step(&mut d, &mut replay(&PaintList::default()))
}
#[test]
fn trim_finishes_when_pending_creation_is_refused() {
    assert_eq!(step_after_refused_creation(false), Ok(Progress::Complete));
}
#[test]
fn seeded_a_trim_flag_left_by_a_refused_creation_is_refused() {
    assert_eq!(step_after_refused_creation(true), Ok(Progress::Pending));
}

/// Counts colour lookups where they are made.
#[derive(Debug, Default)]
struct Counted(std::sync::atomic::AtomicU32, bool);
impl Shade for Counted {
    fn sample(&self, _: u32, _: u32) -> [f32; 4] {
        // The seed looks each colour up twice.
        let n = 1 + u32::from(self.1);
        self.0.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
        [0.5; 4]
    }
}

fn shading_law(sizes: [u32; 2]) {
    for n in sizes {
        let start = std::time::Instant::now();
        let render = |twice| {
            let shade = std::sync::Arc::new(Counted(Default::default(), twice));
            let list = PaintList(vec![PainterCommand::Draw {
                path: std::sync::Arc::new(Path::rect(0., 0., n as f32, n as f32)),
                rule: FillRule::NonZero,
                ink: Ink::Shaded(shade.clone()),
                op: CompositeOp::SourceOver,
            }]);
            let mut replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), n, n, &list);
            let (mut instances, mut chunks) = (0, 0);
            while !replay.batches.is_empty() {
                let mut frame = Frame {
                    commands: vec![],
                    bytes: vec![],
                };
                let r = Resources {
                    base: 16,
                    generation: 1,
                };
                let mut pipes = 0u64;
                let mut gcache = GlyphAtlasCache::default();
                let mut enc = EncodeState {
                    frame: &mut frame,
                    r,
                    dim: ATLAS_DIM,
                    slot: 0,
                    submission: 1,
                    in_flight: &[],
                    target_format: Format::Bgra8Unorm,
                    pipelines: &mut pipes,
                    scratch: false,
                    glyph_ready: false,
                    glyph_cache: &mut gcache,
                };
                encode(&mut enc, &mut replay);
                for cmd in frame.commands {
                    if let Command::Draw(_, span) = cmd {
                        instances += span.end - span.start;
                    }
                }
                chunks += 1;
            }
            let lookups = shade.0.load(std::sync::atomic::Ordering::Relaxed);
            (lookups, instances, chunks)
        };
        let within = |(lookups, instances, _)| lookups == n * n && instances == n * n;
        let reading = render(false);
        assert!(within(reading), "{reading:?}");
        eprintln!(
            "shaded n={n} lookups={} instances={} chunks={} wall={:?}",
            reading.0,
            reading.1,
            reading.2,
            start.elapsed()
        );
        assert!(
            !within(render(true)),
            "a second lookup a pixel missed the bound"
        );
    }
}

#[test]
fn seeded_extra_shading_is_outside_the_covered_pixel_law() {
    shading_law([8, 64])
}
#[test]
#[ignore = "hourly: gpu-painter-sweeps"]
fn seeded_extra_shading_is_outside_the_covered_pixel_law_at_512() {
    shading_law([64, 512])
}

/// Pixels per pipeline, and instances, a replay's batches would draw.
fn coverage_by_pipeline(replay: &Replay, n: u32) -> (Vec<Vec<u8>>, usize) {
    let mut pixels = vec![vec![0u8; (n * n) as usize]; BLENDS.len()];
    let mut spans = 0;
    for b in &replay.batches {
        for s in b.spans.as_slice() {
            spans += 1;
            for x in s.x..s.end() {
                pixels[b.pipeline as usize][(s.y * n + x) as usize] += 1;
            }
        }
    }
    (pixels, spans)
}

#[test]
fn seeded_an_unbounded_operator_erases_the_extent_outside_the_shape_once() {
    for n in [64u32, 512] {
        let start = std::time::Instant::now();
        let (r, o) = (n as f32 * 0.3, n as f32 * 0.2);
        let circle = Path::round_rect(o, o, 2. * r, 2. * r, [r; 4]);
        let list = PaintList(vec![PainterCommand::Draw {
            path: std::sync::Arc::new(circle),
            rule: FillRule::NonZero,
            ink: Ink::Solid([0.; 4]),
            op: CompositeOp::SourceIn,
        }]);
        let replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), n, n, &list);
        let (pixels, spans) = coverage_by_pipeline(&replay, n);
        let (erase, shape) = (&pixels[1], &pixels[CompositeOp::SourceIn as usize]);
        // A transparent source still draws: the erase and the shape partition
        // the canvas, and the erase costs at most two spans a row.
        let partition = |erase: &[u8]| (0..erase.len()).all(|i| erase[i] + shape[i] == 1);
        assert!(partition(erase), "n={n}");
        let shape_spans = replay.batches.back().map_or(0, |b| b.spans.len());
        assert!(spans - shape_spans <= 2 * n as usize, "n={n}: {spans}");
        eprintln!(
            "unbounded n={n} erase spans={} shape spans={shape_spans} wall={:?}",
            spans - shape_spans,
            start.elapsed()
        );
        // The seed: an erase of the whole extent, the shape not subtracted.
        let seed = outside(&ClipStack::new(n, n).extent(), &SparseStripMask::default());
        let mut whole = vec![0u8; (n * n) as usize];
        for s in &seed.spans {
            (s.x..s.end()).for_each(|x| whole[(s.y * n + x) as usize] += 1);
        }
        assert!(!partition(&whole), "the seed erases the shape too");
    }
}

/// The normal distribution's cumulative function (the Handbook of
/// Mathematical Functions, formula 26.2.17, within 1e-7).
fn phi(x: f64) -> f64 {
    let t = 1. / (1. + 0.231_641_9 * x.abs());
    let poly = t
        * (0.319_381_530
            + t * (-0.356_563_782
                + t * (1.781_477_937 + t * (-1.821_255_978 + t * 1.330_274_429))));
    let upper = (-x * x / 2.).exp() / (2. * std::f64::consts::PI).sqrt() * poly;
    if x >= 0. { 1. - upper } else { upper }
}

#[test]
fn seeded_a_shadow_blur_follows_the_gaussian_edge() {
    let n = 64;
    // A half-plane edge at x = 32, its shape running past the canvas.
    let edge = Path::rect(32., -40., 72., 144.);
    let blur = |sigma| crate::blur::blur(&edge, FillRule::NonZero, sigma, n, n);
    let profile = |sigma: f32| {
        let m = blur(sigma);
        (24..40).map(move |x| (x, m.coverage(x, 32)))
    };
    let worst = |sigma: f32, against: f64| {
        profile(sigma)
            .map(|(x, c)| (f64::from(c) / 255. - phi((f64::from(x) + 0.5 - 32.) / against)).abs())
            .fold(0., f64::max)
    };
    // Below 2 the Gaussian itself, from 2 three boxes.
    for sigma in [0.75, 1.5, 2., 3.5] {
        assert!(worst(sigma, f64::from(sigma)) < 0.03, "sigma {sigma}");
        // The seed: twice the deviation misses the profile.
        assert!(
            worst(2. * sigma, f64::from(sigma)) > 0.05,
            "seed at sigma {sigma}"
        );
    }
    // Far from the edge the shadow is whole or absent.
    let m = blur(2.);
    assert_eq!((m.coverage(10, 32), m.coverage(54, 32)), (0, 255));
    // The shape continues past the canvas, so its edge there stays whole.
    assert_eq!((m.coverage(54, 0), m.coverage(63, 63)), (255, 255));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_shadow_blur_takes_six_steps_a_sample_of_the_shape_box_grown_by_its_reach() {
    for n in [64u32, 512] {
        let start = std::time::Instant::now();
        let (side, sigma) = (n as f32 / 4., n as f32 / 32.);
        let shape = Path::rect(side, side, side, side);
        let m = crate::blur::blur(&shape, FillRule::NonZero, sigma, n, n);
        let steps = m.stats.blur_samples;
        // d is under 1.88 sigma, so the reach 3 (d / 2 + 1) is under 3 sigma + 3;
        // the charge is that box too.
        let grown = f64::from(side) + 2. * (3. * f64::from(sigma) + 3.);
        let charged = blur_samples(&shape, sigma, n, n).unwrap();
        assert!(charged as f64 <= grown * grown, "n={n}: {charged}");
        let bound = |steps: u64| steps <= 6 * charged;
        assert!(bound(steps), "n={n}: {steps}");
        eprintln!(
            "blur n={n} charged={charged} steps={steps} wall={:?}",
            start.elapsed()
        );
        // The seed: one more box pass along every row, counted where the
        // filter runs.
        let side = (charged as f64).sqrt() as usize;
        let (mut v, mut line, mut extra) = (vec![0.; side * side], vec![], steps);
        for k in 0..side {
            crate::blur::box_pass(&mut v, &mut line, k * side, 1, side, (1, 1), &mut extra);
        }
        assert!(!bound(extra), "the seed at n={n}: {extra}");
    }
}

#[test]
fn a_blur_past_its_charge_is_refused_before_it_is_rasterised() {
    let shape = std::sync::Arc::new(Path::rect(2., 2., 4., 4.));
    for sigma in [5000., 1e30, f32::MAX, f32::INFINITY, f32::NAN] {
        let list = PaintList(vec![PainterCommand::Blurred {
            path: shape.clone(),
            rule: FillRule::NonZero,
            ink: Ink::Solid([0., 0., 0., 1.]),
            sigma,
        }]);
        let replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), 64, 64, &list);
        assert!(
            replay.refused.is_some() && replay.batches.is_empty(),
            "{sigma}"
        );
        let mut d = Recorder::new(1, Capabilities::default());
        let mut p = Painter::new(ShaderKey([0; 32]), 16, SubmissionId(10));
        let mut replay = replay;
        assert!(p.step(&mut d, &mut replay).is_err());
        assert!(d.frames().is_empty(), "nothing is submitted");
    }
}
/// A thousand blurs each within the charge exceed it together.
#[test]
#[ignore = "hourly: gpu-painter-sweeps"]
fn a_thousand_blurs_within_the_charge_exceed_it_together() {
    let shape = std::sync::Arc::new(Path::rect(2., 2., 4., 4.));
    let list = PaintList(
        (0..1000)
            .map(|_| PainterCommand::Blurred {
                path: shape.clone(),
                rule: FillRule::NonZero,
                ink: Ink::Solid([0., 0., 0., 1.]),
                sigma: 20.,
            })
            .collect(),
    );
    let replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), 64, 64, &list);
    assert!(replay.refused.is_some());
}

#[test]
fn an_unbounded_operator_under_a_fractional_clip_reads_the_destination() {
    let mut list = PaintList::default();
    list.clip(
        Path::rect(0.5, 0., 3., 4.),
        FillRule::NonZero,
        Transform::identity(),
    );
    list.0.push(PainterCommand::Draw {
        path: std::sync::Arc::new(Path::rect(0., 0., 4., 4.)),
        rule: FillRule::NonZero,
        ink: Ink::Solid([1.; 4]),
        op: CompositeOp::SourceIn,
    });
    let replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), 4, 4, &list);
    // The copy, then the clip's erase over its extent, then the shape's term
    // added over the destination as it was.
    let kinds: Vec<_> = replay
        .batches
        .iter()
        .map(|b| (b.copies.first().cloned(), b.pipeline))
        .collect();
    let region = d::Rect {
        x: 0,
        y: 0,
        width: 4,
        height: 4,
    };
    let added = BLENDS.len() as u32 + 14;
    assert_eq!(
        kinds,
        [
            (Some(region), CompositeOp::DestinationOut as u32),
            (None, added)
        ]
    );
    assert!(replay.reads && replay.refused.is_none());
    // An integer clip keeps nothing of the destination inside the shape.
    list.0[0] = PainterCommand::Clip {
        path: Path::rect(1., 0., 2., 4.),
        rule: FillRule::NonZero,
        transform: Transform::identity(),
    };
    let replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), 4, 4, &list);
    assert!(replay.refused.is_none() && !replay.reads); // Under a fractional clip a shape outside it adds nothing: the clip's
    // erase is the base pipeline's, and the list does not read the
    // destination.
    list.0[0] = PainterCommand::Clip {
        path: Path::rect(0.5, 0., 1., 4.),
        rule: FillRule::NonZero,
        transform: Transform::identity(),
    };
    if let PainterCommand::Draw { path, .. } = &mut list.0[1] {
        *path = std::sync::Arc::new(Path::rect(3., 0., 1., 4.));
    }
    let replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), 4, 4, &list);
    assert!(replay.refused.is_none() && !replay.reads);
    assert!(replay.batches.iter().all(|b| b.copies.is_empty()));
}

/// A floored draw is three batches: its fractional-coverage spans drawn
/// once source-over, which keeps an opaque destination opaque, and its fully
/// covered spans twice, the diminish then the colour. At 64 and 8 times that
/// a side, the pixels drawn are at most twice the shape's; a seed drawing the
/// shape a third time exceeds the bound.
fn floored_law(sizes: [u32; 2]) {
    for n in sizes {
        let path = std::sync::Arc::new(Path::round_rect(
            3.,
            2.,
            n as f32 * 0.7,
            n as f32 * 0.6,
            [n as f32 / 8.; 4],
        ));
        let draw = |ink| {
            let list = PaintList(vec![PainterCommand::Draw {
                path: path.clone(),
                rule: FillRule::NonZero,
                ink,
                op: CompositeOp::SourceOver,
            }]);
            Replay::new(Handle::new(1, 1), Handle::new(1, 1), n, n, &list)
        };
        let pixels = |b: &Batch| b.spans.as_slice().iter().map(|s| s.width).sum::<u32>();
        let solid = draw(Ink::Solid([0.1, 0.2, 0.3, 0.4]));
        let shape: u32 = solid.batches.iter().map(pixels).sum();
        let floored = draw(Ink::Floored([20, 30, 40, 100]));
        let drawn: Vec<u32> = floored.batches.iter().map(pixels).collect();
        let pipelines: Vec<u32> = floored.batches.iter().map(|b| b.pipeline).collect();
        assert_eq!(
            pipelines,
            [
                CompositeOp::SourceOver as u32,
                crate::resources::DIMINISH,
                crate::resources::ADD_COLOUR
            ]
        );
        // No fractional pixel is diminished: only full coverage floors.
        let full = |b: &Batch| b.spans.as_slice().iter().all(|s| s.bytes.is_empty());
        assert!(full(&floored.batches[1]) && full(&floored.batches[2]));
        assert_eq!(drawn[0] + drawn[1], shape, "n={n}: {drawn:?}");
        let bound = |drawn: &[u32]| drawn.iter().sum::<u32>() <= 2 * shape;
        assert!(bound(&drawn), "n={n}: {drawn:?}");
        eprintln!("floored n={n} pixels={drawn:?} of {shape}");
        // The seed: a third pass over the shape exceeds the bound.
        assert!(!bound(&[drawn[0], drawn[1], drawn[2], shape]));
    }
}
#[test]
fn seeded_a_floored_draw_floors_only_full_coverage() {
    floored_law([8, 64])
}
#[test]
#[ignore = "hourly: gpu-painter-sweeps"]
fn seeded_a_floored_draw_floors_only_full_coverage_at_512() {
    floored_law([64, 512])
}

/// What a list's destination reads cost, from its encoded submissions:
/// copies, copied pixels, passes and submissions.
fn destination_work(frames: &[Frame]) -> [u64; 4] {
    let mut work = [0, 0, 0, frames.len() as u64];
    for c in frames.iter().flat_map(|f| &f.commands) {
        match c {
            Command::CopyTexture { region, .. } => {
                work[0] += 1;
                work[1] += u64::from(region.width) * u64::from(region.height);
            }
            Command::BeginRenderPass(_) => work[2] += 1,
            _ => {}
        }
    }
    work
}

fn encoded(list: &PaintList, n: u32) -> Vec<Frame> {
    let mut replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), n, n, list);
    assert!(
        replay.refused.is_none() && replay.reads,
        "{:?}",
        replay.refused
    );
    let planned = replay.copies;
    let mut frames = vec![];
    while !replay.batches.is_empty() {
        let mut frame = Frame {
            commands: vec![],
            bytes: vec![],
        };
        let r = Resources {
            base: 16,
            generation: 1,
        };
        let mut pipes = 0u64;
        let mut gcache = GlyphAtlasCache::default();
        let mut enc = EncodeState {
            frame: &mut frame,
            r,
            dim: ATLAS_DIM,
            slot: 0,
            submission: 1,
            in_flight: &[],
            target_format: Format::Bgra8Unorm,
            pipelines: &mut pipes,
            scratch: true,
            glyph_ready: false,
            glyph_cache: &mut gcache,
        };
        encode(&mut enc, &mut replay);
        frames.push(frame);
    }
    // What the list was charged before anything was submitted is what it
    // made: every copy, its pixels and the pass breaks.
    let [copies, pixels, ..] = destination_work(&frames);
    assert_eq!((planned.copies.into(), planned.pixels), (copies, pixels));
    frames
}

fn multiply(x: f32, y: f32, w: f32, h: f32) -> PainterCommand {
    PainterCommand::Draw {
        path: std::sync::Arc::new(Path::rect(x, y, w, h)),
        rule: FillRule::NonZero,
        ink: Ink::Solid([0.2, 0.4, 0.1, 0.6]),
        op: CompositeOp::Multiply,
    }
}

/// LLP 1187 D4.5's cost: a draw whose operator reads the destination copies
/// the box its spans cover, cut at the 256-pixel grid and into runs of rows
/// that fit a submission, once; draws whose boxes and places in the scratch
/// are clear of each other share one pass break. At n pixels a side, a
/// multiply over the canvas copies n² pixels in ⌈n / 256⌉² copies; a shaded
/// one copies each pixel once however many submissions it takes; n / 4
/// disjoint 4 x 4 multiplies copy 16 pixels each and break the pass once a
/// tile. The seed copying the whole canvas a draw is refused by the same law.
fn copy_law(sizes: [u32; 2]) {
    let law = |frames: &[Frame], copies: u64, pixels: u64, breaks: u64| {
        let [c, p, passes, submissions] = destination_work(frames);
        c <= copies && p <= pixels && passes <= submissions + breaks
    };
    for n in sizes {
        let start = std::time::Instant::now();
        let frames = encoded(&PaintList(vec![multiply(0., 0., n as f32, n as f32)]), n);
        let tiles = u64::from(n.div_ceil(SCRATCH)).pow(2);
        let pixels = u64::from(n * n);
        let work = destination_work(&frames);
        assert!(law(&frames, tiles, pixels, tiles), "{work:?}");
        let shaded = PaintList(vec![PainterCommand::Draw {
            path: std::sync::Arc::new(Path::rect(0., 0., n as f32, n as f32)),
            rule: FillRule::NonZero,
            ink: Ink::Shaded(std::sync::Arc::new(Counted::default())),
            op: CompositeOp::Multiply,
        }]);
        let gradient = encoded(&shaded, n);
        let [c, p, ..] = destination_work(&gradient);
        assert_eq!(p, pixels, "a shaded tile copies each pixel once");
        assert!(c <= gradient.len() as u64 + tiles);
        let small = PaintList(
            (0..n / 4)
                .map(|i| multiply((i * 4 % n) as f32, (i * 4 / n * 4) as f32, 4., 4.))
                .collect(),
        );
        let few = encoded(&small, n);
        let k = u64::from(n / 4);
        assert!(law(&few, k, 16 * k, tiles), "{:?}", destination_work(&few));
        eprintln!(
            "destination n={n}: full {work:?}, shaded {:?}, {k} small {:?} \
             (copies, pixels, passes, submissions), wall {:?}",
            destination_work(&gradient),
            destination_work(&few),
            start.elapsed()
        );
        // The seed: each copy is the whole canvas.
        let mut seeded = few.clone();
        for c in seeded.iter_mut().flat_map(|f| &mut f.commands) {
            if let Command::CopyTexture { region, .. } = c {
                *region = d::Rect {
                    x: 0,
                    y: 0,
                    width: n,
                    height: n,
                };
            }
        }
        assert!(
            !law(&seeded, k, 16 * k, tiles),
            "the whole-canvas copy met the bound"
        );
    }
}
#[test]
fn seeded_destination_reads_copy_each_pixel_once() {
    copy_law([8, 64])
}
#[test]
#[ignore = "hourly: gpu-painter-sweeps"]
fn seeded_destination_reads_copy_each_pixel_once_at_512() {
    copy_law([64, 512])
}

/// Thousands of one-pixel draws apart from each other: a copy each and one
/// pass break, held to [`COPY_BUDGET`]'s copies; one past refuses the list.
#[test]
#[ignore = "hourly: gpu-painter-sweeps"]
fn thousands_of_one_pixel_destination_draws_are_charged_and_bounded() {
    let charged = |list: Vec<PainterCommand>, n: u32| {
        Replay::new(Handle::new(1, 1), Handle::new(1, 1), n, n, &PaintList(list))
    };
    let k = COPY_BUDGET.copies;
    let dots = |k: u32| (0..k).map(|i| multiply((i % 64) as f32, (i / 64) as f32, 1., 1.));
    let r = charged(dots(k).collect(), 64);
    let pixels = u64::from(k);
    assert_eq!(
        (r.copies.copies, r.copies.breaks, r.copies.pixels),
        (k, 1, pixels)
    );
    assert!(r.refused.is_none());
    let mut past = dots(k).collect::<Vec<_>>();
    past.push(multiply(0., 64., 1., 1.));
    assert!(charged(past, 128).refused.unwrap().contains("4096 copies"));
}

/// The lists a page can make to cost copies: draws over one box, draws a
/// clip hides, each charged before anything is submitted and held to
/// [`COPY_BUDGET`]; one draw past it refuses the list by name with the
/// painter as it was. Thousands of one-pixel draws run hourly.
#[test]
fn hostile_destination_lists_are_charged_and_bounded() {
    let charged = |list: Vec<PainterCommand>, n: u32| {
        Replay::new(Handle::new(1, 1), Handle::new(1, 1), n, n, &PaintList(list))
    };
    // Draws over one box: each reads what the last drew, a pass break each.
    let over = |k| (0..k).map(|_| multiply(2., 2., 8., 8.)).collect::<Vec<_>>();
    let r = charged(over(COPY_BUDGET.breaks), 64);
    assert!(r.refused.is_none());
    assert_eq!(r.copies.breaks, COPY_BUDGET.breaks);
    let refusal = charged(over(COPY_BUDGET.breaks + 1), 64).refused.unwrap();
    assert!(refusal.contains("pass breaks"), "{refusal}");
    // The refused list leaves the painter as it was: nothing submitted.
    let mut d = Recorder::new(1, Capabilities::default());
    let mut p =
        Painter::new(ShaderKey([0; 32]), 16, SubmissionId(10)).with_destination(ShaderKey([1; 32]));
    let list = PaintList(over(COPY_BUDGET.breaks + 1));
    let mut replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), 64, 64, &list);
    assert!(p.step(&mut d, &mut replay).unwrap_err().contains("budget"));
    assert!(d.frames().is_empty() && p.charged_bytes() == 0);
    // A draw the clip hides costs nothing and reads nothing, so a painter
    // with no destination module draws the visible source-over before it.
    let mut list = PaintList::default();
    list.fill_rect(
        0.,
        0.,
        4.,
        4.,
        Color {
            r: 9,
            g: 9,
            b: 9,
            a: 255,
        },
    );
    list.clip(
        Path::rect(0., 0., 4., 4.),
        FillRule::NonZero,
        Transform::identity(),
    );
    list.0.push(multiply(10., 10., 4., 4.));
    let mut replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), 16, 16, &list);
    assert!(!replay.reads && replay.copies == Budget::default());
    let mut p = Painter::new(ShaderKey([0; 32]), 16, SubmissionId(10));
    assert_eq!(p.step(&mut d, &mut replay), Ok(Progress::Submitted));
    eprintln!(
        "hostile lists: 4096 dots, {} overlapping, budget {COPY_BUDGET:?}",
        COPY_BUDGET.breaks
    );
}

/// The floored source-over's constant: one `SetBlendConstant` for each run of
/// draws with one alpha in a submission, whatever the canvas size. Alphas
/// 40, 40, 90, 90, 40 set it three times, in that order, at both sizes; a
/// seed that sets it again for the second 40 is refused by the same count.
fn constant_law(sizes: [u32; 2]) {
    for n in sizes {
        let alphas = [40u8, 40, 90, 90, 40];
        let list = PaintList(
            alphas
                .iter()
                .map(|&a| PainterCommand::Draw {
                    path: std::sync::Arc::new(Path::rect(0., 0., n as f32, n as f32 / 2.)),
                    rule: FillRule::NonZero,
                    ink: Ink::Floored([10, 20, 30, a]),
                    op: CompositeOp::SourceOver,
                })
                .collect(),
        );
        let mut replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), n, n, &list);
        let mut frame = Frame {
            commands: vec![],
            bytes: vec![],
        };
        let r = Resources {
            base: 16,
            generation: 1,
        };
        let mut pipes = 0u64;
        let mut gcache = GlyphAtlasCache::default();
        let mut enc = EncodeState {
            frame: &mut frame,
            r,
            dim: ATLAS_DIM,
            slot: 0,
            submission: 1,
            in_flight: &[],
            target_format: Format::Bgra8Unorm,
            pipelines: &mut pipes,
            scratch: false,
            glyph_ready: false,
            glyph_cache: &mut gcache,
        };
        encode(&mut enc, &mut replay);
        assert!(replay.batches.is_empty(), "one submission");
        let sets = |f: &Frame| -> Vec<f32> {
            f.commands
                .iter()
                .filter_map(|c| match c {
                    Command::SetBlendConstant(k) => Some(k.alpha.value()),
                    _ => None,
                })
                .collect()
        };
        let lowering = |a: u8| (0.5 - 1. / 512.) / 255. / (f32::from(a) / 256.);
        let want = [lowering(40), lowering(90), lowering(40)];
        assert_eq!(sets(&frame), want, "n={n}");
        eprintln!("constant n={n}: {:?} sets", sets(&frame));
        // The seed: the constant set again before the second 40's diminish.
        let mut seeded = frame.clone();
        let second = seeded
            .commands
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                matches!(c, Command::SetPipeline(h) if h.index == 16 + crate::resources::DIMINISH)
            })
            .map(|(i, _)| i)
            .nth(1)
            .expect("a second diminish");
        let again = Command::SetBlendConstant(d::BlendConstant {
            red: d::Scalar::new(0.),
            green: d::Scalar::new(0.),
            blue: d::Scalar::new(0.),
            alpha: d::Scalar::new(lowering(40)),
        });
        seeded.commands.insert(second, again);
        assert_ne!(sets(&seeded), want, "the seed met the count");
    }
}
#[test]
fn seeded_the_blend_constant_is_set_once_a_run_of_one_alpha() {
    constant_law([8, 64])
}
#[test]
#[ignore = "hourly: gpu-painter-sweeps"]
fn seeded_the_blend_constant_is_set_once_a_run_of_one_alpha_at_512() {
    constant_law([64, 512])
}

/// A list that reads the destination, on a painter its host gave no
/// destination module, is refused by name before anything is submitted.
#[test]
fn a_destination_read_without_its_module_is_refused_before_submitting() {
    let mut d = Recorder::new(1, Capabilities::default());
    let mut p = Painter::new(ShaderKey([0; 32]), 16, SubmissionId(10));
    let list = PaintList(vec![PainterCommand::Draw {
        path: std::sync::Arc::new(Path::rect(0., 0., 4., 4.)),
        rule: FillRule::NonZero,
        ink: Ink::Solid([0.5; 4]),
        op: CompositeOp::Multiply,
    }]);
    let mut replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), 8, 8, &list);
    let refusal = p.step(&mut d, &mut replay).unwrap_err();
    assert!(refusal.contains("with_destination"), "{refusal}");
    assert!(d.frames().is_empty() && p.charged_bytes() == 0);
}

/// Refusing an exhausted handle base must emit zero commands and leave `Submissions`
/// untouched, and retiring the last admissible range must refuse reallocation without reuse
/// (LLP 1225.000 D1, P13, W1).
#[test]
fn seeded_exhausted_handle_base_preserves_submission_id_and_blocks_reuse() {
    struct Accepting {
        submitted: Vec<SubmissionId>,
        replies: Vec<Reply>,
    }
    impl Device for Accepting {
        fn generation(&self) -> u32 {
            1
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }
        fn compiles_source(&self) -> bool {
            false
        }
        fn submit(&mut self, submission: SubmissionId, _frame: &Frame) {
            self.submitted.push(submission);
            self.replies.push(Reply {
                generation: 1,
                submission,
                body: ReplyBody::Committed,
            });
            self.replies.push(Reply {
                generation: 1,
                submission,
                body: ReplyBody::Readback {
                    id: submission.0,
                    format: d::Format::Rgba8Unorm,
                    width: 0,
                    height: 0,
                    bytes: vec![],
                },
            });
        }
        fn poll(&mut self) -> Vec<Reply> {
            std::mem::take(&mut self.replies)
        }
    }

    let list = PaintList(vec![PainterCommand::Draw {
        path: std::sync::Arc::new(Path::rect(0., 0., 4., 4.)),
        rule: FillRule::NonZero,
        ink: Ink::Solid([0.5; 4]),
        op: CompositeOp::SourceOver,
    }]);
    let mut d = Accepting {
        submitted: vec![],
        replies: vec![],
    };
    let mut p = Painter::new(ShaderKey([0; 32]), u32::MAX - 2, SubmissionId(10));
    let mut replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), 8, 8, &list);
    let err = p.step(&mut d, &mut replay).unwrap_err();
    assert!(err.contains("exhausted"), "{err}");
    assert!(d.submitted.is_empty());
    assert_eq!(p.next, 10, "refusal must not advance submission allocator");
    // Move base to the last admissible range; submission ID must still be 10 (not 11).
    p.base = u32::MAX - crate::resources::HANDLE_STRIDE;
    let first = p
        .step(&mut d, &mut replay)
        .expect("last admissible base succeeds");
    assert_eq!(first, Progress::Submitted);
    assert_eq!(d.submitted, vec![SubmissionId(10)]);
    // Retire the last admissible range via trim; next step must fail closed without reuse.
    p.trim(&mut d).expect("trim retires last admissible range");
    assert_eq!(p.base, u32::MAX);
    let mut replay2 = Replay::new(Handle::new(1, 1), Handle::new(1, 1), 8, 8, &list);
    let err2 = p.step(&mut d, &mut replay2).unwrap_err();
    assert!(err2.contains("exhausted"), "{err2}");
    assert_eq!(
        d.submitted.len(),
        2,
        "exhausted retry emitted no submission"
    );
}

#[test]
#[should_panic(expected = "painter handle index overflow")]
fn seeded_resources_handle_offset_overflow_panics_instead_of_wrapping() {
    let r = crate::resources::Resources {
        base: u32::MAX - 1,
        generation: 1,
    };
    let _: Handle<exact_gpu_device::Buffer> = r.h(2);
}

struct FixedAlphaRasterizer {
    width: u32,
    height: u32,
    calls: usize,
}

impl GlyphRasterizer for FixedAlphaRasterizer {
    fn rasterize(&mut self, _face: u32, _gid: u16, _size_bits: u32) -> Option<GlyphBitmap> {
        self.calls += 1;
        Some(GlyphBitmap {
            width: self.width,
            height: self.height,
            bearing_x: 0,
            bearing_y: self.height as i16,
            format: GlyphFormat::Alpha8,
            pixels: vec![255u8; (self.width * self.height) as usize],
        })
    }
}

fn glyph_run_list(gids: impl Iterator<Item = u16>, size_px: f32) -> PaintList {
    let glyphs = gids
        .enumerate()
        .map(|(i, gid)| ExglGlyph {
            gid,
            x: (i % 32) as f32 * 8.0,
            y: (i / 32) as f32 * 8.0,
            advance: 8.0,
            source_start: 0,
            source_end: 0,
        })
        .collect();
    let doc = ExglDoc {
        version: 3,
        flags: 0,
        rtl: false,
        source_text: String::new(),
        lines: vec![ExglLine {
            origin_x: 0.0,
            origin_y: 0.0,
            baseline: size_px,
            used: 256.0,
            height: size_px,
            runs: vec![ExglRun {
                face_index: 0,
                size_bits: size_px.to_bits(),
                color_rgba: 0xFFFF_FFFF,
                decorations: 0,
                glyphs,
            }],
        }],
    };
    let mut list = PaintList::default();
    list.glyph_doc(
        [0.0, 0.0],
        doc,
        Color {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        },
    );
    list
}

/// Warm glyph cache hits must charge zero upload bytes so repeated copies
/// of an already-resident glyph stay in one draw submission, while cold unique glyphs
/// still respect the submission upload staging cap.
#[test]
fn warm_glyph_cache_hits_do_not_split_submissions_while_cold_glyphs_respect_upload_budget() {
    let r = Resources {
        base: 16,
        generation: 1,
    };
    let mut pipes = 0u64;
    let mut gcache = GlyphAtlasCache::default();

    // 1. Cold run of 1,024 copies of one 32x32 alpha glyph: 1 atlas upload + 1 draw submission.
    let repeated = glyph_run_list(std::iter::repeat_n(1u16, 1024), 32.0);
    let mut rast = FixedAlphaRasterizer {
        width: 32,
        height: 32,
        calls: 0,
    };
    let mut replay = Replay::new_with_rasterizer(
        Handle::new(1, 1),
        Handle::new(1, 1),
        512,
        512,
        &repeated,
        &mut rast,
    );
    let mut frames = Vec::new();
    let mut sub = 1u64;
    while !replay.batches.is_empty() {
        let mut frame = Frame {
            commands: vec![],
            bytes: vec![],
        };
        let mut enc = EncodeState {
            frame: &mut frame,
            r,
            dim: ATLAS_DIM,
            slot: (sub % 2) as u32,
            submission: sub,
            in_flight: &[],
            target_format: Format::Bgra8Unorm,
            pipelines: &mut pipes,
            scratch: false,
            glyph_ready: true,
            glyph_cache: &mut gcache,
        };
        assert!(encode(&mut enc, &mut replay));
        frames.push(frame);
        sub += 1;
    }
    let tex_writes: usize = frames
        .iter()
        .flat_map(|f| &f.commands)
        .filter(|c| matches!(c, Command::WriteTexture(..)))
        .count();
    let drawn_instances: u32 = frames
        .iter()
        .flat_map(|f| &f.commands)
        .filter_map(|c| match c {
            Command::Draw(_, span) => Some(span.end - span.start),
            _ => None,
        })
        .sum();
    assert_eq!(
        frames.len(),
        1,
        "1,024 repeated glyphs must fit 1 submission"
    );
    assert_eq!(
        tex_writes, 1,
        "first occurrence queues exactly 1 atlas upload"
    );
    assert_eq!(drawn_instances, 1024);

    // 2. Warm replay of the exact same 1,024 repeated glyphs: 0 texture writes, 1 submission.
    let mut warm_replay = Replay::new_with_rasterizer(
        Handle::new(1, 1),
        Handle::new(1, 1),
        512,
        512,
        &repeated,
        &mut rast,
    );
    let mut warm_frames = Vec::new();
    while !warm_replay.batches.is_empty() {
        let mut frame = Frame {
            commands: vec![],
            bytes: vec![],
        };
        let mut enc = EncodeState {
            frame: &mut frame,
            r,
            dim: ATLAS_DIM,
            slot: (sub % 2) as u32,
            submission: sub,
            in_flight: &[],
            target_format: Format::Bgra8Unorm,
            pipelines: &mut pipes,
            scratch: false,
            glyph_ready: true,
            glyph_cache: &mut gcache,
        };
        assert!(encode(&mut enc, &mut warm_replay));
        warm_frames.push(frame);
        sub += 1;
    }
    let warm_tex_writes: usize = warm_frames
        .iter()
        .flat_map(|f| &f.commands)
        .filter(|c| matches!(c, Command::WriteTexture(..)))
        .count();
    assert_eq!(
        warm_frames.len(),
        1,
        "warm replay must stay in 1 submission"
    );
    assert_eq!(
        warm_tex_writes, 0,
        "warm replay must emit 0 texture uploads"
    );

    // 3. Cold unique large glyphs still respect the per-submission staging upload cap.
    let mut cold_cache = GlyphAtlasCache::new(256);
    let cold_list = glyph_run_list(1..=40, 96.0);
    let mut cold_rast = FixedAlphaRasterizer {
        width: 96,
        height: 96,
        calls: 0,
    };
    let mut cold_replay = Replay::new_with_rasterizer(
        Handle::new(1, 1),
        Handle::new(1, 1),
        512,
        512,
        &cold_list,
        &mut cold_rast,
    );
    let mut cold_frames = Vec::new();
    let mut cold_sub = 1u64;
    while !cold_replay.batches.is_empty() {
        let mut frame = Frame {
            commands: vec![],
            bytes: vec![],
        };
        let mut enc = EncodeState {
            frame: &mut frame,
            r,
            dim: ATLAS_DIM,
            slot: (cold_sub % 2) as u32,
            submission: cold_sub,
            in_flight: &[],
            target_format: Format::Bgra8Unorm,
            pipelines: &mut pipes,
            scratch: false,
            glyph_ready: true,
            glyph_cache: &mut cold_cache,
        };
        assert!(encode(&mut enc, &mut cold_replay));
        // Each submission's padded texture staging + vertex upload stays under 1 MiB.
        let mut staging = 0u64;
        for c in &frame.commands {
            match c {
                Command::WriteTexture(_, rect, ..) => {
                    staging += u64::from(rect.width.next_multiple_of(256)) * u64::from(rect.height);
                }
                Command::WriteBuffer { bytes, .. } => staging += u64::from(bytes.length),
                _ => {}
            }
        }
        assert!(
            staging <= u64::from(MIB),
            "submission {cold_sub} exceeded staging cap: {staging} > {MIB}"
        );
        cold_frames.push(frame);
        cold_sub += 1;
    }
    assert!(
        cold_frames.len() > 1,
        "40 unique 96x96 cold glyphs must split across submissions"
    );
}

/// Glyph and blur-tile batches consume in O(N) moves (not quadratic `Vec::remove(0)`),
/// including across multi-submission splits, skipped oversized glyphs, and `Busy` atlas retries.
#[test]
fn glyph_and_blur_consumption_is_linear_across_busy_retries_and_multi_submissions() {
    let r = Resources {
        base: 16,
        generation: 1,
    };

    // Measure glyph consumption moves at N and 2N across multi-submission splits and Busy retries.
    let run_glyphs = |n: u16| -> (u64, u32, usize, usize) {
        let mut pipes = 0u64;
        // Small 48px atlas forces shelf evictions and Busy retries while submission is in flight.
        let mut gcache = GlyphAtlasCache::new(48);
        struct MixedRasterizer;
        impl GlyphRasterizer for MixedRasterizer {
            fn rasterize(&mut self, _face: u32, gid: u16, _size_bits: u32) -> Option<GlyphBitmap> {
                // Every 10th glyph is oversized (skipped as TooLarge); others are 20x20.
                let dim = if gid.is_multiple_of(10) { 64 } else { 20 };
                Some(GlyphBitmap {
                    width: dim,
                    height: dim,
                    bearing_x: 0,
                    bearing_y: dim as i16,
                    format: GlyphFormat::Alpha8,
                    pixels: vec![255u8; (dim * dim) as usize],
                })
            }
        }
        let list = glyph_run_list(1..=n, 20.0);
        let mut rast = MixedRasterizer;
        let mut replay = Replay::new_with_rasterizer(
            Handle::new(1, 1),
            Handle::new(1, 1),
            512,
            512,
            &list,
            &mut rast,
        );
        let mut sub = 1u64;
        let mut in_flight: Vec<u64> = Vec::new();
        let mut busy_retries = 0usize;
        let mut submissions = 0usize;
        let mut drawn = 0u32;
        while !replay.batches.is_empty() {
            let mut frame = Frame {
                commands: vec![],
                bytes: vec![],
            };
            let mut enc = EncodeState {
                frame: &mut frame,
                r,
                dim: ATLAS_DIM,
                slot: (sub % 2) as u32,
                submission: sub,
                in_flight: &in_flight,
                target_format: Format::Bgra8Unorm,
                pipelines: &mut pipes,
                scratch: false,
                glyph_ready: true,
                glyph_cache: &mut gcache,
            };
            if encode(&mut enc, &mut replay) {
                for c in &frame.commands {
                    if let Command::Draw(_, span) = c {
                        drawn += span.end - span.start;
                    }
                }
                in_flight.push(sub);
                if in_flight.len() > 1 {
                    in_flight.remove(0);
                }
                submissions += 1;
                sub += 1;
            } else {
                // Atlas reported Busy with an in-flight submission; retire it and retry same glyph.
                assert!(!in_flight.is_empty());
                in_flight.clear();
                busy_retries += 1;
            }
        }
        (replay.glyph_moves, drawn, submissions, busy_retries)
    };

    let (moves_n, drawn_n, subs_n, busy_n) = run_glyphs(120);
    let (moves_2n, drawn_2n, subs_2n, busy_2n) = run_glyphs(240);
    assert_eq!(moves_n, 120);
    assert_eq!(moves_2n, 240);
    assert_eq!(moves_2n, 2 * moves_n, "glyph moves must scale linearly 2:1");
    assert_eq!(drawn_n, 120 - 12);
    assert_eq!(drawn_2n, 240 - 24);
    assert!(subs_n > 1 && subs_2n > subs_n);
    assert!(
        busy_n > 0 && busy_2n > 0,
        "test must exercise Busy atlas retry preserving the front glyph"
    );

    // Measure blur tile consumption moves at N and 2N across multi-submission splits (>16 tiles).
    let run_blur = |height: u32| -> (u64, usize) {
        let mut list = PaintList::default();
        // sigma = 11 -> radius = 32 -> 64x64 tiles.
        list.blur_rect(0, 0, 256, height, 11.0, None);
        let mut replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), 256, height, &list);
        let mut pipes = 0u64;
        let mut gcache = GlyphAtlasCache::default();
        let mut subs = 0usize;
        let mut sub = 1u64;
        while !replay.batches.is_empty() {
            let mut frame = Frame {
                commands: vec![],
                bytes: vec![],
            };
            let mut enc = EncodeState {
                frame: &mut frame,
                r,
                dim: ATLAS_DIM,
                slot: (sub % 2) as u32,
                submission: sub,
                in_flight: &[],
                target_format: Format::Bgra8Unorm,
                pipelines: &mut pipes,
                scratch: false,
                glyph_ready: false,
                glyph_cache: &mut gcache,
            };
            assert!(encode(&mut enc, &mut replay));
            subs += 1;
            sub += 1;
        }
        (replay.blur_moves, subs)
    };
    let (blur_n, blur_subs_n) = run_blur(512); // 4 x 8 = 32 tiles -> 2 submissions
    let (blur_2n, blur_subs_2n) = run_blur(1024); // 4 x 16 = 64 tiles -> 4 submissions
    assert_eq!(blur_n, 32);
    assert_eq!(blur_2n, 64);
    assert_eq!(blur_2n, 2 * blur_n, "blur tile moves must scale linearly");
    assert_eq!(blur_subs_n, 2);
    assert_eq!(blur_subs_2n, 4);
}

#[test]
fn solid_spans_following_cold_glyphs_flush_before_atlas_capacity_underflows() {
    assert_eq!(atlas_capacity(MIB), 0);
    assert_eq!(atlas_capacity(MIB - 1), 0);
    assert_eq!(atlas_capacity(MIB - 15), 0);
    assert_eq!(atlas_capacity(u32::MAX), 0);

    // 231 distinct cold 16x16 alpha glyphs (~1_005_312 upload bytes) followed immediately by
    // 2,000 solid 2x1 Fill rects (reproducer from the P0 audit).
    let mut list = glyph_run_list(1..=231, 16.0);
    for i in 0..2000u32 {
        let x = (i % 256) as f32 * 2.0;
        let y = (i / 256) as f32;
        list.fill_rect(
            x,
            y,
            2.0,
            1.0,
            Color {
                r: 255,
                g: 128,
                b: 64,
                a: 255,
            },
        );
    }
    let mut rast = FixedAlphaRasterizer {
        width: 16,
        height: 16,
        calls: 0,
    };
    let mut replay = Replay::new_with_rasterizer(
        Handle::new(1, 1),
        Handle::new(1, 1),
        512,
        512,
        &list,
        &mut rast,
    );
    let r = Resources {
        base: 16,
        generation: 1,
    };
    let mut pipes = 0u64;
    let mut gcache = GlyphAtlasCache::default();
    let mut sub = 1u64;
    let mut submissions = 0usize;
    let mut total_instances = 0u32;
    while !replay.batches.is_empty() {
        let mut frame = Frame {
            commands: vec![],
            bytes: vec![],
        };
        let mut enc = EncodeState {
            frame: &mut frame,
            r,
            dim: ATLAS_DIM,
            slot: (sub % 2) as u32,
            submission: sub,
            in_flight: &[],
            target_format: Format::Bgra8Unorm,
            pipelines: &mut pipes,
            scratch: false,
            glyph_ready: true,
            glyph_cache: &mut gcache,
        };
        assert!(encode(&mut enc, &mut replay));
        let mut staging = 0u64;
        for c in &frame.commands {
            match c {
                Command::WriteTexture(_, rect, ..) => {
                    staging += u64::from(rect.width.next_multiple_of(256)) * u64::from(rect.height);
                }
                Command::WriteBuffer { bytes, .. } => staging += u64::from(bytes.length),
                Command::Draw(_, span) => total_instances += span.end - span.start,
                _ => {}
            }
        }
        assert!(
            staging <= u64::from(MIB),
            "submission {sub} exceeded 1 MiB staging budget: {staging}"
        );
        submissions += 1;
        sub += 1;
    }
    assert!(submissions >= 2, "must flush into multiple submissions");
    assert_eq!(total_instances, 231 + 2000);
}

#[test]
fn embedded_rebind_preserves_in_flight_glyph_atlas_and_matches_reply_submissions() {
    // 1. Rebinding external submission IDs must also rebind Shelf.last_submission so the next
    //    submission sees the glyph shelf as in-flight and returns Pending instead of overwriting it.
    let mut painter =
        Painter::new(ShaderKey([1; 32]), 16, SubmissionId(1)).with_glyph_shader(ShaderKey([2; 32]));
    let mut rast = FixedAlphaRasterizer {
        width: 254,
        height: 254,
        calls: 0,
    };
    let list1 = glyph_run_list(std::iter::once(1u16), 254.0);
    let mut replay1 = Replay::new_with_rasterizer(
        Handle::new(1, 1),
        Handle::new(1, 1),
        512,
        512,
        &list1,
        &mut rast,
    );
    let mut frame1 = Frame {
        commands: vec![],
        bytes: vec![],
    };
    let (p1, id1) = painter
        .encode_step(1, &mut replay1, &mut frame1)
        .expect("encode glyph 1");
    assert_eq!(p1, Progress::Submitted);
    let id1 = id1.expect("id1");
    let ext1 = SubmissionId(99);
    painter.rebind_external_submission(id1, ext1, &mut replay1, &mut frame1);

    // 2. Unrelated host Committed reply must NOT clear `creating` (still waiting on ext1).
    painter
        .observe_embedded_replies(&[Reply {
            submission: SubmissionId(500),
            generation: 1,
            body: ReplyBody::Committed,
        }])
        .expect("unrelated commit");
    assert!(
        !painter.can_encode(),
        "unrelated Committed must not clear pending creation"
    );

    // Commit ext1 (without Readback yet — GPU still executing ext1 in slot 0).
    painter
        .observe_embedded_replies(&[Reply {
            submission: ext1,
            generation: 1,
            body: ReplyBody::Committed,
        }])
        .expect("commit ext1");
    assert!(painter.can_encode());

    // Try encoding glyph 2 while ext1 is still in flight; atlas shelf must remain pinned (Busy -> Pending).
    let list2 = glyph_run_list(std::iter::once(2u16), 254.0);
    let mut replay2 = Replay::new_with_rasterizer(
        Handle::new(1, 1),
        Handle::new(1, 1),
        512,
        512,
        &list2,
        &mut rast,
    );
    let mut frame2 = Frame {
        commands: vec![],
        bytes: vec![],
    };
    let (p2, id2) = painter
        .encode_step(1, &mut replay2, &mut frame2)
        .expect("pending while shelf pinned");
    assert_eq!(p2, Progress::Pending);
    assert!(id2.is_none());
    assert!(
        frame2.commands.is_empty(),
        "must not emit WriteTexture overwriting in-flight glyph atlas"
    );

    // 3. Refused on slot 1 must clear only slot 1 and undo only slot 1's `making`, preserving slot 0 (`ext1`).
    let mut solid_list = PaintList::default();
    solid_list.fill_rect(
        0.0,
        0.0,
        8.0,
        8.0,
        Color {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        },
    );
    let mut solid_replay = Replay::new(Handle::new(1, 1), Handle::new(1, 1), 64, 64, &solid_list);
    let mut frame_solid = Frame {
        commands: vec![],
        bytes: vec![],
    };
    let (ps, ids) = painter
        .encode_step(1, &mut solid_replay, &mut frame_solid)
        .expect("encode solid into slot 1");
    assert_eq!(ps, Progress::Submitted);
    let ids = ids.expect("ids");
    let ext_solid = SubmissionId(100);
    painter.rebind_external_submission(ids, ext_solid, &mut solid_replay, &mut frame_solid);
    let err = painter
        .observe_embedded_replies(&[Reply {
            submission: ext_solid,
            generation: 1,
            body: ReplyBody::Refused(d::Refusal {
                command_index: 0,
                reason: "injected refusal".into(),
            }),
        }])
        .unwrap_err();
    assert!(err.contains("injected refusal"));
    assert_eq!(
        painter.slots[0],
        Some(ext1),
        "Refused on slot 1 must preserve live slot 0"
    );
    assert_eq!(painter.slots[1], None, "Refused must clear its own slot");
    assert_eq!(
        painter.pipelines & (1u64 << crate::resources::pipeline(CompositeOp::SourceOver as u32)),
        0,
        "Refused must undo only the refused submission's pipeline bit"
    );
    assert!(
        painter.glyph_ready,
        "Refused on solid slot 1 must keep committed glyph_ready"
    );

    // 4. DeviceLost must reset pipelines, scratch, glyph_ready, blur_ready, trimming;
    //    reset_for_generation must also clear `other`.
    painter.trimming = true;
    painter.other.push(Reply {
        submission: SubmissionId(777),
        generation: 1,
        body: ReplyBody::Committed,
    });
    let _ = painter.observe_embedded_replies(&[Reply {
        submission: SubmissionId(0),
        generation: 1,
        body: ReplyBody::DeviceLost { generation: 1 },
    }]);
    assert_eq!(painter.pipelines, 0);
    assert!(!painter.scratch);
    assert!(!painter.glyph_ready);
    assert!(!painter.blur_ready);
    assert!(!painter.trimming);
    assert!(painter.fatal);

    painter.reset_for_generation();
    assert!(painter.other.is_empty());
    assert!(!painter.fatal);
    assert!(painter.fault.is_none());
    assert!(painter.can_encode());
}
