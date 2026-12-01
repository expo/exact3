//! The Mac half of the spike. The repository has no session host on AppKit, so
//! a plain layer-backed view stands where a session's view would: its children
//! are the game's view, whose layer is a `CAMetalLayer`, and above it a label
//! the main thread owns and updates from the world's record. The main thread
//! keeps the window, forwards each press with the event's own timestamp, and
//! applies a record when the frame thread wakes it. It never waits on a frame.
#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    mac::main()
}

#[cfg(target_os = "macos")]
mod mac {
    use exact_spike_session_view::{HostLayer, Input, Mount, thread_cpu};
    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSColor, NSEvent,
        NSEventMask, NSEventModifierFlags, NSEventType, NSFont, NSTextField, NSView, NSWindow,
        NSWindowOcclusionState, NSWindowStyleMask,
    };
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSProcessInfo, NSString};
    use objc2_quartz_core::CAMetalLayer;
    use std::cell::RefCell;

    const WIDTH: f64 = 640.0;
    const HEIGHT: f64 = 360.0;
    /// Seconds between synthetic presses: not a multiple of any display period,
    /// so the presses walk across the frame.
    const PRESS_EVERY: f64 = 0.097;
    /// How long the main thread is read with no world mounted.
    const BASELINE: f64 = 4.0;
    /// The exit of a run on a machine whose screen cannot be seen.
    const UNSEEN: i32 = 77;

    /// What the main thread holds of the mounted world: the mount, the label
    /// above the game's view, and what applying records cost it.
    struct Hud {
        mount: Mount,
        label: Retained<NSTextField>,
        applied: usize,
        cpu: f64,
    }

    impl Hud {
        /// The main thread's turn for the world: takes the newest record, if one
        /// waits, and writes the label from it.
        fn turn(&mut self) {
            let began = thread_cpu();
            if let Some(record) = self.mount.take_record() {
                let text = format!("HUD label, above the Metal layer: {record}");
                self.label.setStringValue(&NSString::from_str(&text));
                self.applied += 1;
            }
            self.cpu += thread_cpu() - began;
        }
    }

    thread_local! {
        // The spike's one world, reached from the main queue. A product hangs
        // this off its session and wakes with the session's identity.
        static HUD: RefCell<Option<Hud>> = const { RefCell::new(None) };
    }

    fn uptime() -> f64 {
        NSProcessInfo::processInfo().systemUptime()
    }

    fn value(name: &str) -> Option<String> {
        let args: Vec<String> = std::env::args().collect();
        let at = args.iter().position(|a| a == name)?;
        args.get(at + 1).cloned()
    }

    struct Host {
        app: Retained<NSApplication>,
        window: Retained<NSWindow>,
        root: Retained<NSView>,
        game: Retained<NSView>,
        presses: usize,
        next_press: f64,
        forwarded: usize,
        forward_cpu: f64,
    }

    impl Host {
        /// Posts a press on the game's view as the window server would deliver
        /// one: an event in the application's queue, stamped when it is made.
        fn press(&mut self) {
            let at = CGPoint::new(40.0 + (self.presses % 9) as f64 * 60.0, 40.0);
            for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
                let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                    kind,
                    at,
                    NSEventModifierFlags::empty(),
                    uptime(),
                    self.window.windowNumber(),
                    None,
                    self.presses as isize,
                    1,
                    1.0,
                );
                if let Some(event) = event {
                    self.window.postEvent_atStart(&event, false);
                }
            }
            self.presses += 1;
        }

        /// Runs the main thread for at most `wait` seconds or one event. A
        /// press that lands on the game's view, and on nothing above it, is
        /// handed to `take` with the event's own timestamp; then the event
        /// goes on to AppKit as any other.
        fn step(&mut self, wait: f64, take: &dyn Fn(Input)) {
            let until = NSDate::dateWithTimeIntervalSinceNow(wait.max(0.0));
            // SAFETY: the default mode is a process-lifetime constant.
            let mode = unsafe { NSDefaultRunLoopMode };
            let event = self.app.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                Some(&until),
                mode,
                true,
            );
            let Some(event) = event else { return };
            if event.r#type() == NSEventType::LeftMouseDown {
                let hit = self.root.hitTest(event.locationInWindow());
                if hit.is_some_and(|view| Retained::as_ptr(&view) == Retained::as_ptr(&self.game)) {
                    let began = thread_cpu();
                    take(Input {
                        stamp: event.timestamp(),
                        kind: 1,
                    });
                    self.forward_cpu += thread_cpu() - began;
                    self.forwarded += 1;
                }
            }
            self.app.sendEvent(&event);
        }

        /// One pass of the main loop: a synthetic press when one is due, then a step.
        fn pass(&mut self, take: &dyn Fn(Input)) {
            let now = uptime();
            if now >= self.next_press {
                self.press();
                self.next_press = now + PRESS_EVERY;
            }
            self.step((self.next_press - uptime()).min(0.05), take);
        }
    }

    pub fn main() {
        let frames = value("--frames")
            .and_then(|v| v.parse().ok())
            .unwrap_or(600);
        let session = exact_gpu_metal::Session::now().unwrap_or_else(|e| {
            println!("FAIL the session was not read: {e}");
            std::process::exit(1)
        });
        if let Some(why) = session.unseen() {
            println!("NOT RUN here: {why}; a window shows nothing there");
            std::process::exit(UNSEEN);
        }
        let mtm = MainThreadMarker::new().expect("the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        let bounds = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(WIDTH, HEIGHT));
        let frame = CGRect::new(CGPoint::new(120.0, 120.0), bounds.size);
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
        // SAFETY: the window is released by its owner here, not on close.
        unsafe { window.setReleasedWhenClosed(false) };
        let root = NSView::initWithFrame(NSView::alloc(mtm), bounds);
        root.setWantsLayer(true);
        let game = NSView::initWithFrame(NSView::alloc(mtm), bounds);
        let layer = CAMetalLayer::new();
        game.setLayer(Some(&layer));
        game.setWantsLayer(true);
        root.addSubview(&game);
        // The label lies across the quad's path, so the quad passes under it.
        let label =
            NSTextField::labelWithString(&NSString::from_str("HUD label: no record yet"), mtm);
        let across = CGSize::new(WIDTH - 24.0, 28.0);
        label.setFrame(CGRect::new(
            CGPoint::new(12.0, (HEIGHT - 28.0) / 2.0),
            across,
        ));
        label.setTextColor(Some(&NSColor::whiteColor()));
        label.setFont(Some(&NSFont::boldSystemFontOfSize(18.0)));
        root.addSubview(&label);
        window.setContentView(Some(&root));
        window.orderFrontRegardless();
        let scale = window.backingScaleFactor();
        layer.setContentsScale(scale);
        let pixels = [(WIDTH * scale) as u32, (HEIGHT * scale) as u32];
        let rate = window.screen().map(|s| s.maximumFramesPerSecond());
        println!(
            "window {WIDTH} x {HEIGHT} points at scale {scale} on a screen of {rate:?} frames a second"
        );

        let mut host = Host {
            app,
            window,
            root,
            game,
            presses: 0,
            next_press: uptime(),
            forwarded: 0,
            forward_cpu: 0.0,
        };

        // The main thread with no world mounted: the same window, label and presses.
        let (unmounted, _kept) = std::sync::mpsc::channel();
        let (began, cpu) = (uptime(), thread_cpu());
        while uptime() - began < BASELINE {
            host.pass(&|input| {
                let _ = unmounted.send(input);
            });
        }
        let baseline = (thread_cpu() - cpu) / (uptime() - began);
        // What AppKit says of the window, which a locked screen or a sleeping
        // display covers: a window that is not visible is shown no frame.
        let visible = |host: &Host| {
            host.window
                .occlusionState()
                .contains(NSWindowOcclusionState::Visible)
        };
        let seen = visible(&host);
        println!("the window is visible before the world is mounted: {seen}");
        (host.forwarded, host.forward_cpu) = (0, 0.0);

        // The frame thread wakes the main thread through the main queue, which
        // the event loop drains; the turn runs there.
        let wake = || {
            dispatch2::DispatchQueue::main().exec_async(|| {
                HUD.with(|hud| {
                    if let Some(hud) = hud.borrow_mut().as_mut() {
                        hud.turn();
                    }
                });
            });
        };
        let mount = Mount::start(HostLayer::new(layer), pixels, frames, wake).unwrap_or_else(|e| {
            println!("FAIL {e}");
            std::process::exit(1)
        });
        HUD.set(Some(Hud {
            mount,
            label,
            applied: 0,
            cpu: 0.0,
        }));
        let read = |f: &dyn Fn(&Hud) -> bool| HUD.with(|hud| hud.borrow().as_ref().is_some_and(f));
        let forward = |input: Input| {
            HUD.with(|hud| {
                if let Some(hud) = hud.borrow().as_ref() {
                    hud.mount.input(input);
                }
            });
        };
        let mut window_read: Option<(f64, f64)> = None;
        let mut measured = None;
        let mut shot = value("--screenshot");
        while !read(&|hud| hud.mount.finished()) {
            host.pass(&forward);
            let measuring = read(&|hud| hud.mount.measuring());
            match (measuring, window_read, measured) {
                (true, None, None) => {
                    window_read = Some((uptime(), thread_cpu()));
                    (host.forwarded, host.forward_cpu) = (0, 0.0);
                    HUD.with(|hud| {
                        if let Some(hud) = hud.borrow_mut().as_mut() {
                            (hud.applied, hud.cpu) = (0, 0.0);
                        }
                    });
                }
                (false, Some((began, cpu)), None) => {
                    measured = Some((
                        uptime() - began,
                        thread_cpu() - cpu,
                        host.forwarded,
                        host.forward_cpu,
                    ));
                }
                // Before the measured frames: the window as the screen shows it.
                (false, None, None) if read(&|hud| hud.applied > 0) => {
                    if let Some(path) = shot.take() {
                        let id = format!("-l{}", host.window.windowNumber());
                        let taken = std::process::Command::new("/usr/sbin/screencapture")
                            .args(["-x", "-o", &id, &path])
                            .status();
                        println!("screenshot {path}: {taken:?}");
                    }
                }
                _ => {}
            }
        }
        let hud = HUD.take().expect("the mounted world");
        let (applied, apply_cpu) = (hud.applied, hud.cpu);
        let report = hud.mount.end();
        println!(
            "the window is visible after the measured frames: {}",
            visible(&host)
        );
        host.window.orderOut(None);
        let report = report.unwrap_or_else(|e| {
            println!("FAIL {e}");
            std::process::exit(1)
        });
        println!("{report}");
        let Some((seconds, cpu, forwarded, forward_cpu)) = measured else {
            println!("FAIL the measured frames never ended");
            std::process::exit(1)
        };
        let with_world = cpu / seconds;
        let per_frame = (with_world - baseline) * seconds / report.frames as f64;
        println!(
            "main thread CPU: {:.3} ms a second with no world mounted, {:.3} ms a second with it, over {seconds:.2} s",
            baseline * 1e3,
            with_world * 1e3
        );
        println!(
            "main thread CPU a frame attributable to the world: {:.1} us ({} frames)",
            per_frame * 1e6,
            report.frames
        );
        println!(
            "of which timed directly: {forwarded} presses forwarded at {:.2} us each, {applied} records applied to the label at {:.1} us each",
            forward_cpu / forwarded.max(1) as f64 * 1e6,
            apply_cpu / applied.max(1) as f64 * 1e6
        );
    }
}
