//! Frame pacing of a Metal layer in a real window, on the layer's `nextDrawable`
//! and on `CAMetalDisplayLink` (LLP 1187 D4.2, D7). The main thread owns the
//! window and is the session's GPU thread; the link runs on the executor's own
//! thread. The frame executor's case (`--only frames`) has a frame thread, whose
//! run loop holds the link. Like an ignored test, this runs only under `--ignored` or
//! `--include-ignored`, and it refuses by name without a window server session.
#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    window::main()
}

#[cfg(target_os = "macos")]
#[allow(dead_code)]
mod support;

#[cfg(target_os = "macos")]
mod window {
    use super::support::replay;
    use exact_gpu_device::*;
    mod cycles;
    mod frames;
    mod host;
    #[path = "../../src/ffi/host_tests.rs"]
    mod observed;
    use exact_gpu_metal::{MetalDevice, MetalSurfaceConfig, Pacing, Presented};
    use objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSView, NSWindow,
        NSWindowStyleMask,
    };
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSRunLoop};
    use objc2_quartz_core::{CACurrentMediaTime, CAMetalLayer, CATransaction};
    use std::time::Duration;
    use std::time::Instant;

    const SURFACE: SurfaceId = SurfaceId(7);
    const TEX: Handle<Texture> = Handle::new(0, 1);
    const SIDE: u32 = 256;
    const FRAMES: usize = 600;

    struct Window {
        window: Retained<NSWindow>,
        // Only the development cycles suspend the layer through its view.
        #[cfg_attr(not(debug_assertions), allow(dead_code))]
        view: Retained<NSView>,
        layer: Retained<CAMetalLayer>,
    }

    fn pump() {
        // SAFETY: the default mode is a process-lifetime constant.
        let mode = unsafe { NSDefaultRunLoopMode };
        NSRunLoop::currentRunLoop().runMode_beforeDate(mode, &NSDate::distantPast());
        CATransaction::flush();
    }

    fn open(mtm: MainThreadMarker) -> Window {
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let frame = CGRect::new(
            CGPoint::new(80., 80.),
            CGSize::new(SIDE.into(), SIDE.into()),
        );
        // SAFETY: AppKit's designated initializer, on the main thread.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Titled,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: the window is released by its owner below, not on close.
        unsafe { window.setReleasedWhenClosed(false) };
        let view = NSView::new(mtm);
        let layer = CAMetalLayer::new();
        view.setLayer(Some(&layer));
        view.setWantsLayer(true);
        window.setContentView(Some(&view));
        window.orderFrontRegardless();
        pump();
        Window {
            window,
            view,
            layer,
        }
    }

    /// Attaches the window's layer, which the check before this one may have
    /// left to a stopped link: a dropped device waits 50 ms for its link and
    /// then leaves the layer's claim to the pacing thread. Its refusal says to
    /// retry once the link has let go, so this does, for at most five seconds.
    fn attach(d: &mut MetalDevice, layer: &CAMetalLayer, timeout: bool) {
        let config = MetalSurfaceConfig {
            width: SIDE,
            height: SIDE,
            format: Format::Bgra8Unorm,
            allows_next_drawable_timeout: timeout,
        };
        let limit = Instant::now() + Duration::from_secs(5);
        loop {
            match d.attach_metal_layer(SURFACE, layer.retain(), config) {
                Err(held) if held.contains("has not let go") && Instant::now() < limit => {
                    pump();
                    std::thread::sleep(Duration::from_millis(5));
                }
                attached => break attached.unwrap(),
            }
        }
        setup_texture(d);
    }

    fn setup_texture(d: &mut MetalDevice) {
        replay(
            d,
            &[Frame {
                commands: vec![
                    Command::CreateTexture(
                        TEX,
                        TextureDesc {
                            size: Size {
                                width: SIDE,
                                height: SIDE,
                            },
                            samples: SampleCount::One,
                            usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                            format: Format::Bgra8Unorm,
                            layers: 0,
                        },
                    ),
                    Command::CreateTextureView(Handle::new(0, 1), TEX),
                ],
                bytes: vec![],
            }],
        );
    }

    /// One drawn frame: a clear whose colour follows `i`, then the present.
    fn frame(i: usize) -> Frame {
        let shade = Scalar::new((i % 8) as f32 / 8.0);
        Frame {
            commands: vec![
                Command::BeginRenderPass(PassDesc {
                    pass: 1,
                    reads: vec![],
                    depth: None,
                    colors: vec![ColorAttachment {
                        view: Handle::new(0, 1),
                        resolve: None,
                        store: Store::Store,
                        load: ColorLoad::Clear([shade, shade, Scalar::new(1.0), Scalar::new(1.0)]),
                    }],
                }),
                Command::EndRenderPass,
                Command::Present {
                    target: PresentTarget::Surface {
                        surface: SURFACE,
                        texture: TEX,
                    },
                },
            ],
            bytes: vec![],
        }
    }

    fn skipped(replies: &[Reply]) -> usize {
        replies
            .iter()
            .filter(|r| matches!(r.body, ReplyBody::PresentSkipped { .. }))
            .count()
    }

    /// Frames are submissions from this id on; their presented handlers record it.
    pub(super) const BASE: u64 = 1000;

    /// Submits `frame` as submission `id` and polls until it commits.
    pub(super) fn submit(d: &mut MetalDevice, id: u64, frame: &Frame) -> Vec<Reply> {
        let id = SubmissionId(id);
        d.submit(id, frame);
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut replies = vec![];
        loop {
            replies.extend(d.poll());
            if let Some(r) = replies.iter().find(|r| {
                r.submission == id
                    && matches!(
                        r.body,
                        ReplyBody::Committed
                            | ReplyBody::Refused(_)
                            | ReplyBody::Fault { .. }
                            | ReplyBody::DeviceLost { .. }
                    )
            }) {
                assert!(matches!(r.body, ReplyBody::Committed), "{replies:?}");
                return replies;
            }
            assert!(Instant::now() < deadline, "submission {id:?} timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A rate at which the link's first update comes about 250 ms after
    /// pacing begins, past any short wait for it.
    pub(super) const SLOW: f32 = 4.0;

    /// Each frame's update time, target presentation time and presented time (0 if never shown).
    struct Reading {
        period: f64,
        frames: Vec<(f64, f64, f64)>,
    }

    impl Reading {
        /// Missed: never shown. Doubled: the previous picture stayed on screen at
        /// least one extra period. Late: shown over half a period after its target.
        fn counts(&self) -> (usize, usize, usize) {
            let missed = self.frames.iter().filter(|f| f.2 == 0.0).count();
            let shown: Vec<_> = self.frames.iter().filter(|f| f.2 > 0.0).collect();
            let doubled = shown
                .windows(2)
                .filter(|w| w[1].2 - w[0].2 >= 1.5 * self.period)
                .count();
            let late = shown
                .iter()
                .filter(|f| f.2 > f.1 + 0.5 * self.period)
                .count();
            (missed, doubled, late)
        }
        /// Prints the counts, and `more` at their end.
        fn report(&self, label: &str, more: &str) {
            let (missed, doubled, late) = self.counts();
            let span = self.frames.last().unwrap().0 - self.frames[0].0;
            println!(
                "pacing {label}: {} frames over {span:.3} s, period {:.2} ms: missed {missed}, doubled {doubled}, late {late}{more}",
                self.frames.len(),
                self.period * 1e3
            );
        }
    }

    /// The host's cadence: a frame each display period, or each second one.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(super) enum Cadence {
        Full,
        Half,
    }

    /// Each frame's presented time, read from the presented handler its own
    /// submission registered. A frame with no handler, more than one, an
    /// unreadable drawable or, where `expected` is given, a drawable other
    /// than the one its update handed it, is refused by number.
    fn shown(
        presented: &[Presented],
        frames: usize,
        expected: Option<&[usize]>,
    ) -> Result<Vec<f64>, Vec<String>> {
        let mut errors = vec![];
        let mut times = vec![];
        for i in 0..frames {
            let id = SubmissionId(BASE + i as u64);
            let mine: Vec<_> = presented.iter().filter(|p| p.submission == id).collect();
            match &mine[..] {
                [one] => match &one.shown {
                    Ok((drawable, time)) => {
                        if let Some(expected) = expected
                            && expected[i] != *drawable
                        {
                            errors.push(format!(
                                "frame {i} presented drawable {drawable}; its update handed {}",
                                expected[i]
                            ));
                        }
                        times.push(*time);
                    }
                    Err(reason) => errors.push(format!("frame {i}: {reason}")),
                },
                [] => errors.push(format!("frame {i}: no presented handler ran")),
                many => errors.push(format!("frame {i}: {} presented handlers ran", many.len())),
            }
        }
        if errors.is_empty() {
            Ok(times)
        } else {
            Err(errors)
        }
    }

    fn presented(d: &MetalDevice, frames: usize) -> Vec<Presented> {
        // Each presented handler runs once its drawable leaves the screen queue.
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let presented = d.presentations(SURFACE);
            if presented.len() >= frames || Instant::now() > deadline {
                return presented;
            }
            pump();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The fallback: the executor takes the layer's `nextDrawable` at the
    /// present. At the full cadence the host submits as fast as drawables come;
    /// at half it submits each second period. A frame's target is the first
    /// shown picture's time plus its distance from that frame in periods; the
    /// frames before it, which nothing showed, have none.
    fn fallback(w: &Window, rate: f64, cadence: Cadence) -> Result<Reading, String> {
        let mut d = MetalDevice::new(Capabilities::default()).unwrap();
        attach(&mut d, &w.layer, true);
        d.record_presentations(SURFACE).unwrap();
        let period = match cadence {
            Cadence::Full => 1.0 / rate,
            Cadence::Half => 2.0 / rate,
        };
        let start = CACurrentMediaTime();
        let mut arrived = Vec::with_capacity(FRAMES);
        for i in 0..FRAMES {
            let wait = start + i as f64 * period - CACurrentMediaTime();
            if cadence == Cadence::Half && wait > 0.0 {
                std::thread::sleep(Duration::from_secs_f64(wait));
            }
            arrived.push(CACurrentMediaTime());
            if skipped(&submit(&mut d, BASE + i as u64, &frame(i))) != 0 {
                return Err(format!("fallback frame {i} skipped its present"));
            }
            pump();
        }
        let shown = shown(&presented(&d, FRAMES), FRAMES, None).map_err(|e| e.join("; "))?;
        if !d.metal_surface(SURFACE).unwrap().first_picture_presented() {
            return Err("the fallback's first picture was never presented".into());
        }
        let first = shown
            .iter()
            .position(|t| *t > 0.0)
            .ok_or_else(|| format!("nothing was shown; {}", exact_gpu_metal::UNSEEN_CAUSES))?;
        let frames = (0..FRAMES)
            .map(|i| {
                let target = shown[first] + (i as f64 - first as f64) * period;
                (arrived[i], target, shown[i])
            })
            .collect();
        Ok(Reading { period, frames })
    }

    /// The display link: each frame begins at its update and presents that
    /// update's drawable. Returns the reading, every presented handler's
    /// record and each frame's update's drawable.
    fn linked(
        w: &Window,
        rate: f64,
        cadence: Cadence,
    ) -> Result<(Reading, Vec<Presented>, Vec<usize>), String> {
        let mut d = MetalDevice::new(Capabilities::default()).unwrap();
        attach(&mut d, &w.layer, true);
        d.record_presentations(SURFACE).unwrap();
        let rate = match cadence {
            Cadence::Full => rate,
            Cadence::Half => rate / 2.0,
        };
        if d.pace_metal_layer(SURFACE, Some(rate as f32))? != Pacing::DisplayLink {
            return Err("the windowed layer is not paced by the link".into());
        }
        let mut updates = Vec::with_capacity(FRAMES);
        for i in 0..FRAMES {
            let update = d
                .next_display_update(SURFACE, Duration::from_secs(1))?
                .ok_or(format!(
                    "the windowed link delivered no update for frame {i}"
                ))?;
            if skipped(&submit(&mut d, BASE + i as u64, &frame(i))) != 0 {
                return Err(format!("linked frame {i} skipped its present"));
            }
            updates.push(update);
            pump();
        }
        let presented = presented(&d, FRAMES);
        let expected: Vec<usize> = updates.iter().map(|u| u.drawable_id).collect();
        let shown = shown(&presented, FRAMES, Some(&expected)).map_err(|e| e.join("; "))?;
        if !d.metal_surface(SURFACE).unwrap().first_picture_presented() {
            return Err("the link's first picture was never presented".into());
        }
        let frames = updates
            .iter()
            .zip(&shown)
            .map(|(u, shown)| (u.arrived, u.target_presentation, *shown))
            .collect();
        let reading = Reading {
            period: 1.0 / rate,
            frames,
        };
        Ok((reading, presented, expected))
    }

    /// Seeds on a real run's records: frames 10 and 11 show each other's
    /// valid update, and frame 20's presented handler never runs.
    fn seeded(presented: &[Presented]) -> Vec<(&'static str, Vec<Presented>)> {
        let at = |records: &[Presented], frame: u64| {
            records
                .iter()
                .position(|p| p.submission == SubmissionId(BASE + frame))
                .unwrap()
        };
        let mut swapped = presented.to_vec();
        let (a, b) = (at(&swapped, 10), at(&swapped, 11));
        let shown_a = swapped[a].shown.clone();
        swapped[a].shown = std::mem::replace(&mut swapped[b].shown, shown_a);
        let mut dropped = presented.to_vec();
        dropped.remove(at(&dropped, 20));
        vec![
            ("swap of two valid updates", swapped),
            ("dropped presented handler", dropped),
        ]
    }

    fn instrument(w: &Window, rate: f64, cadence: Cadence) -> Result<(), String> {
        let label = format!("{cadence:?} cadence of a {rate} Hz display");
        fallback(w, rate, cadence)?.report(&format!("fallback at the {label}"), "");
        let (reading, presented, expected) = linked(w, rate, cadence)?;
        reading.report(&format!("display link at the {label}"), "");
        for (seed, records) in seeded(&presented) {
            match shown(&records, FRAMES, Some(&expected)) {
                Err(errors) => println!("pacing seed {seed} at the {label}: refused: {errors:?}"),
                Ok(_) => return Err(format!("the seeded {seed} was not refused")),
            }
        }
        Ok(())
    }

    fn power(w: &Window) -> Result<(), String> {
        let mut d = MetalDevice::new(Capabilities::default()).unwrap();
        attach(&mut d, &w.layer, true);
        d.pace_metal_layer(SURFACE, None)?;
        for i in 0..10 {
            d.next_display_update(SURFACE, Duration::from_secs(1))?;
            submit(&mut d, BASE + i as u64, &frame(i));
        }
        let cpu = || {
            let out = std::process::Command::new("/bin/ps")
                .args(["-o", "time=", "-p", &std::process::id().to_string()])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        std::thread::sleep(Duration::from_millis(200));
        let (before, paused) = d.display_link_updates(SURFACE)?;
        let cpu_before = cpu();
        std::thread::sleep(Duration::from_secs(1));
        let (after, still) = d.display_link_updates(SURFACE)?;
        println!(
            "power: paused {paused} after 200 ms idle; updates in the next second {}; process CPU {cpu_before} -> {}",
            after - before,
            cpu()
        );
        if !paused || !still || after != before {
            return Err("an idle link kept running".into());
        }
        d.next_display_update(SURFACE, Duration::from_secs(1))?
            .ok_or("a paused link did not resume")?;
        Ok(())
    }

    /// What failed, and what the machine's load did not let be judged.
    type Verdicts = (Vec<String>, Vec<String>);

    /// Runs the checks whose names contain `only` (all without it).
    fn run(mtm: MainThreadMarker, only: Option<&str>) -> Verdicts {
        let w = open(mtm);
        let screen = w.window.screen().map(|s| s.maximumFramesPerSecond());
        println!("window on a screen of {screen:?} frames a second");
        let rate = screen.unwrap_or(60) as f64;
        let selected = |name: &str| only.is_none_or(|only| name.contains(only));
        let (mut failures, mut unjudged) = (vec![], vec![]);
        let mut check = |name: &str, errors: Vec<String>| {
            for e in errors {
                println!("FAIL {name}: {e}");
                failures.push(e);
            }
        };
        let one = |r: Result<(), String>| r.err().into_iter().collect::<Vec<_>>();
        if selected("host") {
            check("host", one(host::cross_thread(&w, mtm)));
        }
        if selected("resize") {
            check("resize", one(host::paced_live_resize(&w, mtm)));
        }
        if selected("pacing") {
            check("pacing", one(instrument(&w, rate, Cadence::Full)));
            check("pacing", one(instrument(&w, rate, Cadence::Half)));
        }
        if selected("frames") {
            let (errors, unread) = frames::executor(&w, mtm, rate);
            unjudged = unread;
            check("frames", errors);
        }
        if selected("power") {
            check("power", one(power(&w)));
        }
        if selected("switch") {
            check("switch", cycles::switch_back(&w));
        }
        #[cfg(debug_assertions)]
        {
            if selected("events") {
                check("events", cycles::events(&w));
            }
            if selected("teardown") {
                check("teardown", cycles::teardown(&w));
            }
        }
        if selected("missed") {
            check("missed", cycles::missed_update(&w));
        }
        w.window.orderOut(None);
        (failures, unjudged)
    }

    /// The exit of a run on a machine whose screen cannot be seen, or too
    /// loaded for what it showed to be judged (the row's `unavailable_exit`).
    const UNSEEN: i32 = 77;

    /// The exit of a run: a failure is one whatever could not be judged beside it.
    fn status(failures: usize, unjudged: usize) -> i32 {
        match (failures, unjudged) {
            (0, 0) => 0,
            (0, _) => UNSEEN,
            _ => 1,
        }
    }

    pub fn main() {
        host::lifecycle(MainThreadMarker::new().expect("the test's main thread"));
        println!("host layer lifecycle: passed");
        frames::verdict();
        println!("frame executor verdict: seeds refused");
        let args: Vec<String> = std::env::args().collect();
        if !args
            .iter()
            .any(|a| a == "--ignored" || a == "--include-ignored")
        {
            println!("pacing: 1 windowed check, ignored; run it with --ignored");
            return;
        }
        // A window opened where none can be seen shows nothing, on both paths:
        // that is this machine's state, not the executor's failure, and the row
        // reads this exit as not run here. A locked screen is not among what
        // can be read: the row's own requirement keeps it from running there,
        // and a run that shows nothing fails naming it as one cause.
        let session = exact_gpu_metal::Session::now().unwrap_or_else(|e| {
            println!("FAIL the session was not read: {e}");
            std::process::exit(1)
        });
        if let Some(why) = session.unseen() {
            println!(
                "NOT RUN here: {why}; a window shows nothing there; fix: run in the console session with its display awake"
            );
            std::process::exit(UNSEEN);
        }
        let only = args
            .iter()
            .position(|a| a == "--only")
            .and_then(|i| args.get(i + 1));
        let mtm = MainThreadMarker::new().expect("the test's main thread");
        let (failures, unjudged) = run(mtm, only.map(String::as_str));
        for why in &unjudged {
            println!("NOT RUN here: {why}");
        }
        println!(
            "pacing: {} failures, {} not judged",
            failures.len(),
            unjudged.len()
        );
        std::process::exit(status(failures.len(), unjudged.len()));
    }
}
