use super::*;
use exact_game_native::{
    shared, Display, Event, Got, Gpu, Note, Renewal, Shown, Time, World, VIEW,
};
use std::collections::BTreeMap;
use std::sync::{mpsc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Site {
    Surface,
    Support,
    Chain,
    FirstAcquire,
    FirstPresent,
    LaterAcquire,
    LaterPresent,
    Resize,
}
use Site::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum During {
    Plain,
    DeviceLoss,
    Close,
    Screenshot,
    SizeEvent,
}
use During::*;

#[derive(Clone, Copy, Debug)]
struct Case {
    site: Site,
    // One occurrence, then zero to five further replacements, or no end.
    losses: Option<usize>,
    during: During,
}

const TURN_MS: usize = 16;
const TURNS: usize = 300;
const FLOOR_MS: usize = 2000;
const MAX_REPLACEMENTS: usize = 8;
const RECOVERY_TURNS: usize = 32;

struct Trace {
    case: Case,
    turn: usize,
    losses: usize,
    last_fault: Option<usize>,
    // Completed episodes pair the loss with the first subsequently shown frame.
    recoveries: Vec<(usize, usize)>,
    episode: usize,
    longest: usize,
    shortest_gap: usize,
    attempts: Vec<(usize, usize)>,
    requests: usize,
    retired: Vec<usize>,
    shown_on_layer: bool,
    interleaved: bool,
    pictures: usize,
    restored: bool,
    extent: [u32; 2],
}

impl Trace {
    fn new(case: Case) -> Self {
        Self {
            case,
            turn: 0,
            losses: 0,
            last_fault: None,
            recoveries: Vec::new(),
            episode: 0,
            longest: 0,
            shortest_gap: usize::MAX,
            attempts: Vec::new(),
            requests: 0,
            retired: Vec::new(),
            shown_on_layer: false,
            interleaved: false,
            pictures: 0,
            restored: false,
            extent: SIZE,
        }
    }

    fn inject(&mut self, device: &mut VulkanDevice, fault: Fault) {
        self.losses += 1;
        self.last_fault = Some(self.turn);
        device.test_window_fault(fault);
    }

    fn active(&self) -> bool {
        self.case.losses.is_none_or(|n| self.losses < n)
    }

    fn attach(&mut self, id: usize, device: &mut VulkanDevice) {
        // Device restoration may reattach the same owner.
        if self.attempts.last().is_none_or(|&(last, _)| id != last) {
            if self.episode > 0 {
                let (_, previous) = self.attempts.last().unwrap();
                self.shortest_gap = self.shortest_gap.min((self.turn - previous) * TURN_MS);
            }
            self.attempts.push((id, self.turn));
            self.episode += 1;
            self.longest = self.longest.max(self.episode);
            self.shown_on_layer = false;
            if self.case.during == DeviceLoss && self.losses == 1 && !self.interleaved {
                self.interleaved = true;
                device.test_window_fault(Fault::AttachTimeout);
                return;
            }
        }
        if self.active() {
            match self.case.site {
                Surface => self.inject(device, Fault::CreateSurfaceLost),
                Support => self.inject(device, Fault::AttachLost),
                Chain => self.inject(device, Fault::CreateChainLost),
                _ => {}
            }
        }
    }

    fn before_frame(&mut self, gpu: &mut Gpu<VulkanScreen>) -> Result<(), String> {
        if self.attempts.is_empty() || !self.active() || gpu.device().acquire()? != Presented::Shown
        {
            return Ok(());
        }
        let shown = self.shown_on_layer;
        let device = &mut gpu.device().device;
        match self.case.site {
            FirstAcquire if !shown => self.inject(device, Fault::AcquireLost),
            FirstPresent if !shown => self.inject(device, Fault::PresentLost),
            LaterAcquire if shown => self.inject(device, Fault::AcquireLost),
            LaterPresent if shown => self.inject(device, Fault::PresentLost),
            Resize => {
                self.inject(device, Fault::AttachLost);
                let [w, h] = self.extent;
                gpu.resize([w + 1, h])?;
                gpu.resize(self.extent)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn shown(&mut self) {
        self.episode = 0;
        self.shown_on_layer = true;
        if let Some(fault) = self.last_fault.take() {
            self.recoveries.push((fault, self.turn));
        }
    }
}

type Record = Arc<Mutex<Trace>>;

// Use a tiny texture in place of game art. The world, display, executor, readback
// comparison, main-thread mailbox and retirement all take their usual paths.
struct Scheduled {
    gpu: Gpu<VulkanScreen>,
    trace: Record,
    serial: u32,
}

impl Display for Scheduled {
    fn show(&mut self, _: Frame, _: bool) -> Result<Shown, String> {
        let held = {
            let mut t = self.trace.lock().unwrap();
            t.before_frame(&mut self.gpu)?;
            t.case.during == Screenshot
        };
        self.serial += 1;
        let picture = frame(self.gpu.screen(), self.serial);
        let shown = self.gpu.show(picture, held)?;
        if matches!(shown, Shown::Lost(_)) {
            self.trace.lock().unwrap().restored = true;
        }
        if let Shown::Done(pixels) = &shown {
            let mut t = self.trace.lock().unwrap();
            if held {
                assert_eq!(
                    pixels.as_ref().unwrap().len(),
                    (t.extent[0] * t.extent[1] * 4) as usize
                );
                t.pictures += 1;
            }
            t.shown();
        }
        Ok(shown)
    }
    fn ready(&mut self) -> Result<bool, String> {
        self.gpu.ready()
    }
    fn acquire(&mut self) -> Result<Presented, String> {
        // A held draw goes straight from readiness to a screenshot submission.
        if self.trace.lock().unwrap().case.during == Screenshot {
            Ok(Presented::Shown)
        } else {
            self.gpu.acquire()
        }
    }
    fn resize(&mut self, size: [u32; 2]) -> Result<(), String> {
        self.trace.lock().unwrap().extent = size;
        self.gpu.resize(size)
    }
    fn configured(&self) -> u64 {
        self.gpu.configured()
    }
    fn paced(&self) -> bool {
        self.gpu.paced()
    }
    fn compiles_source(&self) -> bool {
        self.gpu.compiles_source()
    }
    fn describe(&self) -> String {
        self.gpu.describe()
    }
    fn release(&mut self) -> Result<(), String> {
        self.trace.lock().unwrap().turn += 1;
        self.gpu.release()
    }
}

struct Clock {
    trace: Record,
    size_back: Option<usize>,
}
impl Time for Clock {
    fn now(&mut self) -> Duration {
        Duration::from_millis((self.trace.lock().unwrap().turn * TURN_MS) as u64)
    }
    fn wait(&mut self, events: &mpsc::Receiver<Event>, wait: Duration) -> Got {
        let mut t = self.trace.lock().unwrap();
        if t.turn >= TURNS {
            return Err(mpsc::RecvTimeoutError::Disconnected);
        }
        if self.size_back.is_some_and(|at| t.turn >= at) {
            self.size_back = None;
            return Ok(Event::Size(SIZE, 1.0));
        }
        if t.losses > 0 && !t.interleaved {
            let event = match t.case.during {
                Close => Some(Event::Close),
                SizeEvent => {
                    self.size_back = Some(t.turn + 3);
                    Some(Event::Size(RESIZED, 1.0))
                }
                _ => None,
            };
            if let Some(event) = event {
                t.interleaved = true;
                return Ok(event);
            }
        }
        if let Ok(event) = events.try_recv() {
            return Ok(event);
        }
        // An empty mailbox cannot wake a world that asked to wait for an event.
        if wait == Duration::MAX {
            if self.size_back.take().is_some() {
                return Ok(Event::Size(SIZE, 1.0));
            }
            return Err(mpsc::RecvTimeoutError::Disconnected);
        }
        Err(mpsc::RecvTimeoutError::Timeout)
    }
}

fn mailbox(
    trace: &Record,
    time: Option<crate::WindowTime>,
) -> (
    Renewal<Layer>,
    mpsc::Receiver<Event>,
    exact_game_native::Shared<Layer>,
) {
    let surfaces = shared();
    let (wake, events) = mpsc::channel();
    let reply = surfaces.clone();
    let record = trace.clone();
    let renewal = Renewal {
        surfaces: surfaces.clone(),
        seed: None,
        ask: Box::new(move |note| match note {
            Note::Renew => {
                let mut t = record.lock().unwrap();
                t.requests += 1;
                t.longest = t.longest.max(t.episode + 1);
                let id = t.requests;
                let mut window = owner(SIZE, false);
                window.time = time.clone();
                window.ticket = id;
                let record = record.clone();
                window.on_attach = Some(Box::new(move |d| record.lock().unwrap().attach(id, d)));
                reply.lock().unwrap().made = Some(Ok(window));
                wake.send(Event::Redraw).unwrap();
            }
            Note::Retired => {
                let mut t = record.lock().unwrap();
                t.retired
                    .extend(reply.lock().unwrap().retired.drain(..).map(|w| w.ticket));
            }
            _ => unreachable!(),
        }),
    };
    (renewal, events, surfaces)
}

fn run(case: Case) -> Result<(Trace, Note), String> {
    let trace = Arc::new(Mutex::new(Trace::new(case)));
    let origin = Instant::now();
    let clock = trace.clone();
    let time: crate::WindowTime = Arc::new(move || {
        origin + Duration::from_millis((clock.lock().unwrap().turn * TURN_MS) as u64)
    });
    let mut first = owner(SIZE, false);
    first.time = Some(time.clone());
    let mut screen = open_window(first)?;
    lose_surface(&mut screen, Fault::PresentLost, false)?;
    let (renewal, events, surfaces) = mailbox(&trace, Some(time));
    let gpu = Gpu::window(Ok(screen), renewal)?;
    let display = Scheduled {
        gpu,
        trace: trace.clone(),
        serial: 0,
    };
    let options = exact_game_guide::window();
    let mut session = options.start.session(None)?;
    session.attach(VIEW, SIZE.map(|n| n as f32), 1.0)?;
    let mut world = World::new(session, options.bindings, Box::new(display))?;
    let end = world.run_by(
        events,
        Clock {
            trace: trace.clone(),
            size_back: None,
        },
    );
    drop(world);
    // A close can leave a newly made owner in the main thread's mailbox.
    if let Some(Ok(pending)) = surfaces.lock().unwrap().made.take() {
        let mut t = trace.lock().unwrap();
        assert_eq!(t.requests, t.attempts.len() + 1);
        assert_eq!(pending.ticket, t.requests);
        t.retired.push(pending.ticket);
    }
    let trace = Arc::into_inner(trace).unwrap().into_inner().unwrap();
    Ok((trace, end))
}

impl Trace {
    fn law(&self, end: &Note) -> Result<(), &'static str> {
        let c = self.case;
        let mut returned = self.retired.clone();
        returned.sort_unstable();
        if returned != (0..=self.requests).collect::<Vec<_>>() {
            return Err("owner");
        }
        if self.losses == 0 {
            return Err("site never reached");
        }
        if matches!(c.during, Close | SizeEvent | DeviceLoss) && !self.interleaved {
            return Err("interleaving never reached");
        }
        if c.during == DeviceLoss && !self.restored {
            return Err("device unrestored");
        }
        if c.during == Close {
            return if matches!(end, Note::Closed(_)) && self.turn < TURNS {
                Ok(())
            } else {
                Err("close")
            };
        }
        if let Note::Stopped(why) = end {
            if !why.contains("ERROR_SURFACE_LOST_KHR") || !why.contains("fix: reopen the window") {
                return Err("wrong reason");
            }
            if self.turn * TURN_MS < FLOOR_MS {
                return Err("early stop");
            }
            if c.losses.is_some() || self.episode < 3 || self.turn * TURN_MS > FLOOR_MS + 500 {
                return Err("wrong stop");
            }
        } else if c.losses.is_none() && !matches!(c.site, LaterAcquire | LaterPresent) {
            return Err("unbounded loss");
        } else if c.losses.is_some_and(|n| n != self.losses)
            || self.recoveries.is_empty()
            || c.losses.is_none()
                && (self.recoveries.len() < 2
                    || self
                        .last_fault
                        .is_some_and(|at| self.turn - at > RECOVERY_TURNS))
            || self.last_fault.is_some() && c.losses.is_some()
            || self
                .recoveries
                .iter()
                .any(|(lost, shown)| shown - lost > RECOVERY_TURNS)
            || c.during == Screenshot && self.pictures == 0
        {
            return Err("no recovery");
        }
        if self.longest > MAX_REPLACEMENTS {
            return Err("replacement bound");
        }
        Ok(())
    }
}

#[test]
#[ignore = "requires a Vulkan headless surface"]
fn every_surface_loss_schedule_shows_or_stops() {
    const CHILD: &str = "EXACT_TEST_SURFACE_SCHEDULES";
    if std::env::var_os(CHILD).is_none() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "screen::schedules::every_surface_loss_schedule_shows_or_stops",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        print!("{}", String::from_utf8_lossy(&child.stdout));
        let log = String::from_utf8(child.stderr).unwrap();
        let mut lines = Vec::new();
        let mut cases = 0;
        for line in log.lines() {
            if let Some(expected) = line.strip_prefix("end schedule ") {
                if expected.is_empty() {
                    assert!(lines.is_empty(), "{lines:?}");
                } else {
                    assert_eq!(lines, [format!("the world stopped: {expected}")]);
                }
                lines.clear();
                cases += 1;
            } else {
                lines.push(line);
            }
        }
        assert_eq!(cases, 280, "{lines:?}");
        assert!(child.status.success(), "{lines:?}");
        assert!(lines.is_empty(), "{lines:?}");
        return;
    }
    let mut failed = BTreeMap::<_, (usize, String)>::new();
    let mut total = 0;
    let (mut closest, mut most, mut latest_stop) = (usize::MAX, 0, 0);
    for site in [
        Surface,
        Support,
        Chain,
        FirstAcquire,
        FirstPresent,
        LaterAcquire,
        LaterPresent,
        Resize,
    ] {
        for losses in (1..=6).map(Some).chain([None]) {
            for during in [Plain, DeviceLoss, Close, Screenshot, SizeEvent] {
                let case = Case {
                    site,
                    losses,
                    during,
                };
                let (t, end) = run(case).unwrap();
                closest = closest.min(t.shortest_gap);
                most = most.max(t.longest);
                if matches!(end, Note::Stopped(_)) {
                    latest_stop = latest_stop.max(t.turn * TURN_MS);
                }
                let line = match &end {
                    Note::Stopped(why) => why,
                    _ => "",
                };
                eprintln!("end schedule {line}");
                if let Err(why) = t.law(&end) {
                    let seen = failed.entry(why).or_default();
                    seen.0 += 1;
                    if seen.1.is_empty() {
                        seen.1 = format!(
                            "{case:?}, turn {}, {} replacements, ninth at {:?}",
                            t.turn,
                            t.attempts.len(),
                            t.attempts.get(8)
                        );
                    }
                    println!("failed {case:?}: {why}");
                }
                total += 1;
            }
        }
    }
    println!("{total} schedules, failures {failed:?}");
    assert_eq!(total, 280);
    assert!(failed.is_empty());
    println!(
        "minimum spacing {closest} ms, maximum {most} replacements, latest stop {latest_stop} ms"
    );
    assert!(closest >= 250);
    assert!(most <= MAX_REPLACEMENTS);
}

// The held runner has its own readiness loop and deadline. Exercise it with the
// game's baked shaders and the system clock through the same window mailbox.
#[test]
#[ignore = "requires a Vulkan headless surface"]
fn the_held_screenshot_recovers_or_returns_the_surface_reason_before_its_deadline() {
    use exact_game_native::{held, Command as Run};
    use exact_game_web::WebGame;
    let mut options = exact_game_guide::window();
    let bundle = crate::bundle::bundle(
        &options,
        exact_game_guide::GuideGame::producers,
        0,
        "held window recovery",
    );
    options.start = options.start.shaders(bundle);
    let command = Run {
        held: true,
        window: true,
        size: Some(SIZE.map(|n| n as f32)),
        screenshot: Some(
            std::env::temp_dir().join(format!("held-window-recovery-{}.png", std::process::id())),
        ),
        ..Run::default()
    };
    for losses in [Some(5), None] {
        let trace = Arc::new(Mutex::new(Trace::new(Case {
            site: Support,
            losses,
            during: Screenshot,
        })));
        let mut screen = open().unwrap();
        screen.device.test_window_fault(Fault::PresentLost);
        let (renewal, events, _) = mailbox(&trace, None);
        let gpu = Gpu::window(Ok(screen), renewal).unwrap();
        let start = Instant::now();
        let run = held::run_on(
            &options,
            &command,
            Some((Box::new(gpu), &events)),
            &mut Instant::now(),
        );
        let elapsed = start.elapsed();
        match losses {
            Some(n) => {
                let (mut world, drawn) = run.unwrap();
                held::write(&command, &mut world, &drawn).unwrap();
                let file = command.screenshot.as_ref().unwrap();
                let png = std::fs::read(file).unwrap();
                std::fs::remove_file(file).unwrap();
                assert!(png.starts_with(b"\x89PNG"));
                assert_eq!(
                    drawn.picture.unwrap().len(),
                    (SIZE[0] * SIZE[1] * 4) as usize
                );
                assert_eq!(trace.lock().unwrap().requests, n + 1);
            }
            None => {
                assert_eq!(run.err().unwrap(), SURFACE_LOSS);
                assert!(elapsed >= Duration::from_secs(2));
            }
        }
        let t = trace.lock().unwrap();
        println!(
            "held {losses:?}: {} replacements in {} ms",
            t.requests,
            elapsed.as_millis()
        );
        assert!(t.requests <= MAX_REPLACEMENTS && elapsed < Duration::from_secs(10));
        assert_eq!(t.retired, (0..=t.requests).collect::<Vec<_>>());
    }
}
