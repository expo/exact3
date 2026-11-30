//! The Metal screen in a real window (LLP 1187 D4.2, D7), in the form of the
//! executor's pacing check. The test's main thread owns the window, makes and
//! drops its layers, and here is the world's thread too. One script runs three
//! worlds: on the window's Metal screen, on Metal offscreen and on the reference
//! offscreen; every picture the window shows, read back from its drawable, is
//! the other two's for the same ticks. Then a resize, a change of scale, an
//! occlusion, a renewed layer and a lost device each cause what they should, the
//! window presents each frame once, and the screen's work a frame is counted at
//! two sizes. Last, Wharf runs in the window from its bundle, compiling no
//! source, filmed at three ticks.
//!
//! Like an ignored test, this runs only under `--ignored`. On a machine whose
//! session is not on the console, or whose display sleeps, it says why and
//! exits 77; a locked screen, which nothing public reports, is kept from it by
//! the hourly row's own requirement, and a run there fails naming it.
#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod bundle;
#[cfg(target_os = "macos")]
#[path = "metal_window/changes.rs"]
mod changes;
#[cfg(target_os = "macos")]
mod common;
#[cfg(target_os = "macos")]
#[path = "../../fixtures/wharf/tests/hashes/mod.rs"]
mod hashes;
#[cfg(target_os = "macos")]
#[path = "../examples/support/wharf_keys.rs"]
mod keys;
#[cfg(target_os = "macos")]
#[path = "metal_window/watched.rs"]
mod watched;
#[cfg(target_os = "macos")]
#[path = "metal_window/wharf.rs"]
mod wharf;

#[cfg(target_os = "macos")]
fn main() {
    window::main()
}

#[cfg(target_os = "macos")]
mod window {
    use super::common::*;
    pub use super::watched::{Double, Watched};
    use exact_game_core::Game;
    use exact_game_native::metal::WindowLayer;
    use exact_game_native::{
        shared, Display, Event, Executor, Gpu, Note, Options, Renewal, Screen, Shown, Surfaces,
        Wgpu, World, VIEW,
    };
    use exact_gpu_device::{Frame, SubmissionId, SurfaceId};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};
    use winit::application::ApplicationHandler;
    use winit::event::WindowEvent;
    use winit::event_loop::{ActiveEventLoop, EventLoop};
    use winit::platform::pump_events::EventLoopExtPumpEvents;
    use winit::window::{Window, WindowId};

    pub type Check = Result<(), String>;
    pub const SURFACE: SurfaceId = SurfaceId(VIEW.0);
    /// The exit of a run on a machine whose screen cannot be seen.
    const UNSEEN: i32 = 77;
    /// How long a draw of the window may take to show a picture: past the
    /// layer's timeout and the bound on a layer another link holds.
    const SHOWS_WITHIN: Duration = Duration::from_secs(3);

    macro_rules! ensure {
        ($cond:expr, $($why:tt)+) => {
            if !$cond {
                return Err(format!($($why)+));
            }
        };
    }
    pub(crate) use ensure;

    #[derive(Default)]
    struct App {
        window: Option<Arc<Window>>,
        events: Vec<WindowEvent>,
        title: &'static str,
    }

    impl ApplicationHandler for App {
        fn resumed(&mut self, el: &ActiveEventLoop) {
            if self.window.is_none() {
                let size = winit::dpi::LogicalSize::new(272.0, 272.0);
                let attributes = Window::default_attributes()
                    .with_title(self.title)
                    .with_inner_size(size);
                self.window = Some(Arc::new(el.create_window(attributes).unwrap()));
            }
        }
        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
            self.events.push(event);
        }
    }

    /// The window's event loop, pumped on the main thread between steps.
    pub struct Main {
        el: EventLoop<()>,
        app: App,
    }

    impl Main {
        fn open() -> Main {
            let el = EventLoop::new().expect("an event loop on the main thread");
            let mut main = Main {
                el,
                app: App {
                    title: "Metal screen",
                    ..App::default()
                },
            };
            let deadline = Instant::now() + Duration::from_secs(5);
            while main.app.window.is_none() && Instant::now() < deadline {
                main.pump();
            }
            assert!(main.app.window.is_some(), "no window opened");
            main
        }
        pub fn pump(&mut self) -> Vec<WindowEvent> {
            self.el
                .pump_app_events(Some(Duration::from_millis(1)), &mut self.app);
            std::mem::take(&mut self.app.events)
        }
        /// Pumps until `wanted` sees an event, at most `bound`.
        pub fn until(&mut self, bound: Duration, wanted: impl Fn(&WindowEvent) -> bool) -> bool {
            let deadline = Instant::now() + bound;
            while Instant::now() < deadline {
                if self.pump().iter().any(&wanted) {
                    return true;
                }
            }
            false
        }
        /// Pumps for `time`.
        pub fn idle(&mut self, time: Duration) {
            let deadline = Instant::now() + time;
            while Instant::now() < deadline {
                self.pump();
            }
        }
        pub fn window(&self) -> Arc<Window> {
            self.app.window.clone().expect("the window")
        }
        pub fn pixels(&self) -> [u32; 2] {
            let size = self.window().inner_size();
            [size.width, size.height]
        }
        /// The display's refresh period, in seconds.
        pub fn period(&self) -> f64 {
            let rate = self
                .window()
                .current_monitor()
                .and_then(|m| m.refresh_rate_millihertz());
            1e3 / f64::from(rate.unwrap_or(60_000))
        }
    }

    /// The window's display, which a check reaches while the world draws on it.
    pub type Shared = Rc<RefCell<Gpu<Watched>>>;

    /// A display a world owns that is the shared one.
    pub struct Probe(pub Shared);

    impl Display for Probe {
        fn show(&mut self, frame: Frame, read: bool) -> Result<Shown, String> {
            self.0.borrow_mut().show(frame, read)
        }
        fn ready(&mut self) -> Result<bool, String> {
            self.0.borrow_mut().ready()
        }
        fn resize(&mut self, pixels: [u32; 2]) -> Result<(), String> {
            self.0.borrow_mut().resize(pixels)
        }
        fn configured(&self) -> u64 {
            self.0.borrow().configured()
        }
        fn paced(&self) -> bool {
            self.0.borrow().paced()
        }
        fn acquire(&mut self) -> Result<exact_gpu_wgpu::Presented, String> {
            self.0.borrow_mut().acquire()
        }
        fn release(&mut self) -> Result<(), String> {
            self.0.borrow_mut().release()
        }
        fn describe(&self) -> String {
            self.0.borrow().describe()
        }
        fn compiles_source(&self) -> bool {
            self.0.borrow().compiles_source()
        }
        fn register_shaders(&mut self, manifest: &[u8]) -> Result<(), String> {
            self.0.borrow_mut().register_shaders(manifest)
        }
    }

    /// What a window's display asks of the main thread, which serves it here as
    /// the host's main thread does: a layer made again, layers to drop.
    pub struct MainSide {
        notes: mpsc::Receiver<Note>,
        pub surfaces: Arc<Mutex<Surfaces<WindowLayer>>>,
        pub renewals: u32,
    }

    impl MainSide {
        pub fn serve(&mut self, main: &Main) {
            while let Ok(note) = self.notes.try_recv() {
                let mut surfaces = self.surfaces.lock().unwrap();
                match note {
                    Note::Renew => {
                        self.renewals += 1;
                        surfaces.made = Some(WindowLayer::from_window(&*main.window()));
                    }
                    Note::Retired => surfaces.retired.clear(),
                    _ => {}
                }
            }
        }
    }

    /// The window's Metal display at the window's size, watched, with the
    /// main thread's side of its renewals.
    pub fn screen(main: &Main, double: Option<Double>) -> Result<(Shared, MainSide), String> {
        let layer = WindowLayer::from_window(&*main.window())?;
        let made = Gpu::metal_window(layer, main.pixels()).map(|m| Watched::new(m, double));
        let (tell, notes) = mpsc::channel::<Note>();
        let tell = Mutex::new(tell);
        let surfaces: Arc<Mutex<Surfaces<WindowLayer>>> = shared();
        let renewal = Renewal {
            ask: Box::new(move |note| drop(tell.lock().unwrap().send(note))),
            surfaces: surfaces.clone(),
            seed: None,
        };
        let gpu = Gpu::window(made, renewal)?;
        let side = MainSide {
            notes,
            surfaces,
            renewals: 0,
        };
        Ok((Rc::new(RefCell::new(gpu)), side))
    }

    /// A world of `options` on `display` at `points` and `scale`, given `bundle`.
    pub fn world<G: Game>(
        options: &Options<G>,
        display: Box<dyn Display>,
        (points, scale): ([f32; 2], f32),
        bundle: Option<&[u8]>,
    ) -> Result<World, String> {
        let mut session = options.start.session(None)?;
        session.attach(VIEW, points, scale)?;
        let mut world = World::new(session, options.bindings.clone(), display)?;
        world.shaders(bundle)?;
        world.arrive()?;
        Ok(world)
    }

    /// One script's three worlds: the window's, Metal offscreen and the reference.
    pub struct Three {
        pub window: World,
        pub metal: World,
        pub reference: World,
        pub screen: Shared,
        pub side: MainSide,
        /// The view's size in pixels, as the last size given set it.
        pub pixels: [u32; 2],
        /// Draws of the window that found its device lost.
        pub losses: u32,
        /// Draws the last picture took, and the submission that showed it.
        pub tries: u32,
        pub shown: Option<SubmissionId>,
    }

    impl Three {
        pub fn new<G: Game>(
            main: &Main,
            options: &Options<G>,
            bundle: &[u8],
            double: Option<Double>,
        ) -> Result<Three, String> {
            let scale = main.window().scale_factor();
            let pixels = main.pixels();
            let points = pixels.map(|v| (v as f64 / scale) as f32);
            let at = (points, scale as f32);
            let start = options.start.clone().shaders(bundle.to_vec());
            let keyed = Options {
                title: options.title,
                start,
                bindings: options.bindings.clone(),
                size: options.size,
            };
            let (screen, side) = screen(main, double)?;
            let window = world(&keyed, Box::new(Probe(screen.clone())), at, Some(bundle))?;
            let sized = |world: &World| world.session.pixels(points, scale as f32);
            let offscreen = sized(&window)?;
            let metal = Box::new(exact_game_native::metal::Metal::offscreen(offscreen)?);
            let metal = world(&keyed, metal, at, Some(bundle))?;
            let reference = Box::new(Wgpu::offscreen(offscreen)?);
            let reference = world(options, reference, at, None)?;
            Ok(Three {
                window,
                metal,
                reference,
                screen,
                side,
                pixels: offscreen,
                losses: 0,
                tries: 0,
                shown: None,
            })
        }

        /// Applies `event` to the three worlds, and follows a size.
        pub fn apply(&mut self, event: Event) -> Check {
            if let Event::Size(pixels, scale) = &event {
                let points = pixels.map(|v| (v as f64 / scale) as f32);
                self.pixels = self.window.session.pixels(points, *scale as f32)?;
            }
            for world in [&mut self.window, &mut self.metal, &mut self.reference] {
                world.apply(event.clone())?;
                world.follow()?;
            }
            Ok(())
        }

        pub fn advance(&mut self, ticks: u64) -> Check {
            for world in [&mut self.window, &mut self.metal, &mut self.reference] {
                world.session.advance(ticks)?;
            }
            Ok(())
        }

        /// The window's picture, read back from its drawable after the present, at
        /// the last tick; drawn again where a present found no drawable or a
        /// device was lost, for at most [`SHOWS_WITHIN`]. Refuses one that is
        /// not the offscreen pictures.
        pub fn draw(&mut self, main: &mut Main, what: &str) -> Result<(Vec<u8>, [u32; 2]), String> {
            let (mut window, deadline) = (None, Instant::now() + SHOWS_WITHIN);
            self.tries = 0;
            while Instant::now() < deadline {
                main.pump();
                self.side.serve(main);
                self.tries += 1;
                // As the host's acquire does: a layer made again is taken
                // first; the present then acquires its own drawable.
                if !self.screen.borrow_mut().ready()? {
                    continue;
                }
                match self.window.draw(1.0, true, &mut |_| {})? {
                    Shown::Done(Some(picture)) => {
                        window = Some(picture);
                        break;
                    }
                    Shown::Done(None) => return Err(format!("{what}: no picture read back")),
                    Shown::Lost(_) => self.losses += 1,
                    Shown::Again => {}
                }
            }
            self.shown = self.screen.borrow().screen().presented().map(|p| p.0);
            let window = window.ok_or_else(|| {
                format!(
                    "{what}: the window showed nothing in {} draws over {SHOWS_WITHIN:?}; {}",
                    self.tries,
                    exact_gpu_metal::UNSEEN_CAUSES
                )
            })?;
            let offscreen = |world: &mut World| match world.draw(1.0, true, &mut |_| {})? {
                Shown::Done(Some(picture)) => Ok(picture),
                other => Err(format!("{what}: an offscreen world showed {other:?}")),
            };
            let (metal, reference) = (offscreen(&mut self.metal)?, offscreen(&mut self.reference)?);
            let pixels = self.pixels;
            ensure!(
                window.len() == (pixels[0] * pixels[1] * 4) as usize,
                "{what}: the window's picture is not the view's {pixels:?} pixels"
            );
            for (other, name) in [(&metal, "Metal offscreen"), (&reference, "the reference")] {
                let at = window
                    .chunks(4)
                    .zip(other.chunks(4))
                    .position(|(a, b)| a != b);
                ensure!(
                    window.len() == other.len() && at.is_none(),
                    "{what}: the window's picture is not {name}'s (first differing pixel {at:?})"
                );
            }
            Ok((window, pixels))
        }
    }

    pub fn drift_options() -> Options<Drift> {
        drift(DriftArgs::default())
    }

    /// Draws `ticks` frames after a change; the first must show at its first
    /// draw (no repaint owed), presented once at a refresh.
    fn first_after(main: &mut Main, three: &mut Three, what: &str) -> Result<[u32; 2], String> {
        three.advance(1)?;
        let (_, pixels) = three.draw(main, &format!("the first frame after {what}"))?;
        ensure!(
            three.tries == 1,
            "the first frame after {what} was drawn {} times: the repaint it owes waited",
            three.tries
        );
        let id = three.shown.ok_or("no submission showed the frame")?;
        main.idle(Duration::from_millis(100));
        let records = three
            .screen
            .borrow()
            .screen()
            .metal
            .device()
            .presentations(SURFACE);
        let mine: Vec<_> = records.iter().filter(|r| r.submission == id).collect();
        match &mine[..] {
            [one] => match &one.shown {
                Ok((_, time)) if *time > 0.0 => Ok(pixels),
                other => Err(format!(
                    "the first frame after {what} was not shown at a refresh: {other:?}"
                )),
            },
            many => Err(format!(
                "the first frame after {what} has {} presented records",
                many.len()
            )),
        }
    }

    /// Steady frames, then a resize, a change of scale, an occlusion, a renewed
    /// layer, a lost device, a resize while it is lost, and a layer another
    /// device holds.
    fn events(main: &mut Main, bundle: &[u8], double: Option<Double>) -> Vec<String> {
        let mut failures = vec![];
        let mut run = || -> Check {
            let mut three = Three::new(main, &drift_options(), bundle, double)?;
            let [width, height] = main.pixels();
            let scale = main.window().scale_factor();
            for tick in 0..8 {
                three.advance(1)?;
                three.draw(main, &format!("steady frame {tick}"))?;
            }
            three
                .screen
                .borrow_mut()
                .device()
                .metal
                .device_mut()
                .record_presentations(SURFACE)?;
            // A resize: the window's own, followed by every world.
            let size = winit::dpi::PhysicalSize::new(width * 3 / 2, height * 5 / 4);
            let _ = main.window().request_inner_size(size);
            let deadline = Instant::now() + Duration::from_secs(2);
            while main.pixels() != [size.width, size.height] && Instant::now() < deadline {
                main.pump();
            }
            ensure!(
                main.pixels() == [size.width, size.height],
                "the window was not resized: {:?}, asked {size:?}",
                main.pixels()
            );
            three.apply(Event::Size(main.pixels(), scale))?;
            let pixels = first_after(main, &mut three, "the resize")?;
            ensure!(
                pixels == main.pixels(),
                "after the resize a frame is {pixels:?}, the window {:?}",
                main.pixels()
            );
            for tick in 1..4 {
                three.advance(1)?;
                three.draw(main, &format!("frame {tick} after the resize"))?;
            }
            // A change of scale, as the window reports one moving to a screen of
            // twice the density.
            let doubled = main.pixels().map(|v| v * 2);
            three.apply(Event::Size(doubled, scale * 2.0))?;
            let pixels = first_after(main, &mut three, "the scale doubled")?;
            ensure!(
                pixels == doubled,
                "after the scale doubled a frame is {pixels:?}"
            );
            three.apply(Event::Size(main.pixels(), scale))?;
            three.advance(1)?;
            three.draw(main, "the frame after the scale returned")?;
            occluded(main, &mut three)?;
            renewed(main, &mut three)?;
            super::changes::lost(main, &mut three)?;
            super::changes::claimed(main, &mut three)?;
            Ok(())
        };
        if let Err(e) = run() {
            failures.push(e);
        }
        failures
    }

    /// Minimised, the window's world draws nothing and nothing is presented:
    /// a link stops delivering (it pauses after the updates no frame takes),
    /// and on `nextDrawable` no present is made; shown again, the window shows
    /// a frame, and a link resumes.
    fn occluded(main: &mut Main, three: &mut Three) -> Check {
        let updates = |three: &Three| gpu_updates(&three.screen.borrow());
        let presents = |three: &Three| {
            three
                .screen
                .borrow()
                .screen()
                .metal
                .device()
                .presentations(SURFACE)
                .len()
        };
        let linked = updates(three);
        let has_link = exact_gpu_metal::MetalDevice::has_display_link();
        ensure!(
            linked.is_some() == has_link,
            "the layer's link is {linked:?} on a system that has the class: {has_link}"
        );
        main.window().set_minimized(true);
        let hidden = main.until(Duration::from_secs(3), |e| {
            matches!(e, WindowEvent::Occluded(true))
        });
        ensure!(hidden, "the minimised window was never occluded");
        three.apply(Event::Visible(false))?;
        let shown_before = presents(three);
        main.idle(Duration::from_millis(300));
        let during = updates(three);
        main.idle(Duration::from_millis(300));
        let later = updates(three);
        ensure!(
            presents(three) == shown_before,
            "minimised, the window presented {} frames",
            presents(three) - shown_before
        );
        if has_link {
            let (during, later) = (
                during.ok_or("the link stopped pacing the layer")?,
                later.ok_or("the link stopped pacing the layer")?,
            );
            ensure!(
                later.0 == during.0,
                "minimised, the link went on delivering ({during:?} and then {later:?})"
            );
        }
        main.window().set_minimized(false);
        let shown = main.until(Duration::from_secs(3), |e| {
            matches!(e, WindowEvent::Occluded(false))
        });
        ensure!(shown, "the restored window was never shown");
        three.apply(Event::Visible(true))?;
        for tick in 0..3 {
            three.advance(1)?;
            three.draw(
                main,
                &format!("frame {tick} after the window was shown again"),
            )?;
        }
        if has_link {
            // Resumed, it delivered the frames' updates; it may pause again
            // while the offscreen worlds draw, as an idle link does.
            let (after, _) = updates(three).ok_or("the link stopped pacing the layer")?;
            let later = later.map_or(0, |l| l.0);
            ensure!(
                after >= later + 3,
                "shown again, the link did not resume ({later} then {after} for three frames)"
            );
            println!("occlusion: link updates {linked:?} before, {during:?} minimised, {later} later, {after} shown again");
        } else {
            println!("occlusion: on nextDrawable, no present while minimised");
        }
        Ok(())
    }

    /// The link's updates and whether it is paused, while a link paces the layer.
    fn gpu_updates(gpu: &Gpu<Watched>) -> Option<(u64, bool)> {
        gpu.screen()
            .metal
            .device()
            .display_link_updates(SURFACE)
            .ok()
    }

    /// A layer made again for the window replaces the one before it in the view,
    /// and the window shows the others' pictures on it.
    fn renewed(main: &mut Main, three: &mut Three) -> Check {
        let layer = WindowLayer::from_window(&*main.window())?;
        let old = three
            .screen
            .borrow_mut()
            .device()
            .renew(layer)
            .map_err(|(e, _)| e)?;
        drop(old);
        main.pump();
        let layers = super::changes::layers_in_view(three)?;
        ensure!(
            layers == 1,
            "{layers} Metal layers in the view after a renewal"
        );
        three.advance(1)?;
        three.draw(main, "the frame after the layer was made again")?;
        Ok(())
    }

    /// Draws until a picture of the window's new layer is shown at a refresh:
    /// those presented before Core Animation first shows the layer report no
    /// presented time. Records presentations from here on.
    pub fn warm(main: &mut Main, three: &mut Three) -> Check {
        three
            .screen
            .borrow_mut()
            .device()
            .metal
            .device_mut()
            .record_presentations(SURFACE)?;
        for tick in 0..60 {
            three.advance(1)?;
            three.draw(main, &format!("warming frame {tick}"))?;
            main.idle(Duration::from_millis(20));
            let records = three
                .screen
                .borrow()
                .screen()
                .metal
                .device()
                .presentations(SURFACE);
            if records
                .iter()
                .any(|r| r.shown.as_ref().is_ok_and(|s| s.1 > 0.0))
            {
                return Ok(());
            }
        }
        Err(format!(
            "no picture of the window's layer was shown at a refresh in 60 frames; {}",
            exact_gpu_metal::UNSEEN_CAUSES
        ))
    }

    /// Each frame the window shows is presented once: exactly one presented
    /// record for the submission that showed it, at a refresh, on a drawable
    /// of its own, and none for any other submission.
    fn presents(main: &mut Main, bundle: &[u8], double: Option<Double>) -> Check {
        let mut three = Three::new(main, &drift_options(), bundle, double)?;
        warm(main, &mut three)?;
        let frames = 8;
        let mut shown = vec![];
        for tick in 0..frames {
            three.advance(1)?;
            three.draw(main, &format!("frame {tick}"))?;
            shown.push(three.shown.ok_or("no submission showed the frame")?);
        }
        main.idle(Duration::from_millis(250));
        let records = three
            .screen
            .borrow()
            .screen()
            .metal
            .device()
            .presentations(SURFACE);
        let mut errors = vec![];
        let mut drawables = vec![];
        for (frame, id) in shown.iter().enumerate() {
            let mine: Vec<_> = records.iter().filter(|r| r.submission == *id).collect();
            match &mine[..] {
                [one] => match &one.shown {
                    Ok((drawable, time)) if *time > 0.0 => drawables.push(*drawable),
                    other => errors.push(format!(
                        "frame {frame} was not shown at a refresh: {other:?}"
                    )),
                },
                many => errors.push(format!(
                    "frame {frame} has {} presented records",
                    many.len()
                )),
            }
        }
        let first = shown[0];
        let others = records
            .iter()
            .filter(|r| r.submission.0 > first.0 && !shown.contains(&r.submission))
            .count();
        drawables.sort_unstable();
        drawables.dedup();
        ensure!(
            errors.is_empty() && others == 0 && drawables.len() == frames,
            "{} presents for {frames} frames shown ({others} of other submissions, {} drawables): {}",
            records.len(),
            drawables.len(),
            errors.join("; ")
        );
        Ok(())
    }

    #[cfg(debug_assertions)]
    pub fn refused(name: &str, check: Check, why: &str) -> Option<String> {
        match check {
            Err(e) if e.contains(why) => {
                println!("seed {name}: refused: {e}");
                None
            }
            Err(e) => Some(format!("seed {name} was refused for another reason: {e}")),
            Ok(()) => Some(format!("seed {name} was not refused")),
        }
    }

    fn one(check: Check) -> Vec<String> {
        check.err().into_iter().collect()
    }

    fn run(main: &mut Main, only: Option<&str>) -> Vec<String> {
        let selected = |name: &str| only.is_none_or(|only| name.contains(only));
        let mut failures = vec![];
        let mut check = |name: &str, errors: Vec<String>| {
            for e in errors {
                println!("FAIL {name}: {e}");
                failures.push(format!("{name}: {e}"));
            }
            println!("checked {name}");
        };
        let options = super::common::drift(Default::default());
        let producers = super::common::drift_producers;
        let bundle = super::bundle::bundle(&options, producers, 60, "drift");
        if selected("events") {
            check("events", events(main, &bundle, None));
        }
        if selected("presents") {
            check("presents", one(presents(main, &bundle, None)));
        }
        if selected("start") {
            check("start", one(super::changes::refused_start(main, &bundle)));
        }
        if selected("read") {
            check(
                "read",
                one(super::changes::read_through_attachment(main, &bundle)),
            );
        }
        #[cfg(debug_assertions)]
        {
            if selected("law") {
                check("law", one(super::changes::law(main, &bundle, None)));
            }
            if selected("seeds") {
                let failed = |e: Vec<String>| match e.is_empty() {
                    true => Ok(()),
                    false => Err(e.join("; ")),
                };
                let owed = failed(events(main, &bundle, Some(Double::ResizeOwesRepaint)));
                let twice = presents(main, &bundle, Some(Double::PresentsTwice));
                let kept = failed(events(main, &bundle, Some(Double::RenewKeepsLayer)));
                let law_twice = super::changes::law(main, &bundle, Some(Double::PresentsTwice));
                let seeds = [
                    refused("ResizeOwesRepaint", owed, "the repaint it owes waited"),
                    refused("PresentsTwice", twice, "of other submissions"),
                    refused("RenewKeepsLayer", kept, "2 Metal layers in the view"),
                    refused("PresentsTwice (law)", law_twice, "presents and"),
                ];
                check("seeds", seeds.into_iter().flatten().collect());
            }
        }
        if selected("wharf") {
            check("wharf", super::wharf::filmed(main));
        }
        // Last: the wgpu screen's layer stays in the view once its surface is
        // dropped, so no check after this one counts the view's layers.
        if selected("colour") {
            check("colour", one(super::changes::colour(main, &bundle)));
        }
        failures
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().collect();
        if !args
            .iter()
            .any(|a| a == "--ignored" || a == "--include-ignored")
        {
            println!("metal_window: 1 windowed check, ignored; run it with --ignored");
            return;
        }
        let session = exact_gpu_metal::Session::now().unwrap_or_else(|e| {
            println!("FAIL the session was not read: {e}");
            std::process::exit(1)
        });
        if let Some(why) = session.unseen() {
            println!("NOT RUN here: {why}; a window shows nothing there; fix: run in the console session with its display awake");
            std::process::exit(UNSEEN);
        }
        let only = args
            .iter()
            .position(|a| a == "--only")
            .and_then(|i| args.get(i + 1));
        let mut main = Main::open();
        let failures = run(&mut main, only.map(String::as_str));
        println!("metal_window: {} failures", failures.len());
        std::process::exit(i32::from(!failures.is_empty()));
    }

    pub use Main as Pumped;
}
