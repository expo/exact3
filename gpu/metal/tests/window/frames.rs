//! The frame executor in a window, as a frame loop drives it (LLP 1187 D7,
//! LLP 1187.001 B4): the display link is in the frame thread's own run loop, a
//! frame is drawn to the drawable the executor kept past its delegate's
//! return, and its presented outcome is told back to the thread that drew it.
use super::*;
use exact_gpu_metal::{HostLayer, MetalFrameExecutor, MetalInterrupt, UNSEEN_CAUSES};
use objc2::runtime::{AnyClass, NSObject, Sel};
use objc2::{msg_send, sel};
use objc2_metal::MTLDrawable;
use objc2_quartz_core::{CAMetalDisplayLink, CAMetalDisplayLinkUpdate};
use std::cell::RefCell;
use std::num::NonZeroU32;

const SECOND: u64 = 1_000_000_000;

/// The link's own update, in seconds on the display's clock: what its delegate
/// was called with, which the interface does not give.
#[derive(Clone, Copy)]
struct Given {
    drawable: usize,
    arrived: f64,
    /// The update's `targetTimestamp`, which its present comes before.
    due: f64,
    /// The update's `targetPresentationTimestamp`.
    target: f64,
}

thread_local! {
    /// The updates given to a link on this thread, oldest first.
    static GIVEN: RefCell<Vec<Given>> = const { RefCell::new(vec![]) };
}

/// The class of the executor's delegate, and the selectors of its own method
/// and of the one the observer takes its place with.
const DELEGATE: &str = concat!(
    "exact_gpu_metal::ffi::link::LinkDelegate",
    env!("CARGO_PKG_VERSION"),
    "\0"
);

fn selectors() -> (Sel, Sel) {
    (
        sel!(metalDisplayLink:needsUpdate:),
        sel!(exactObservedLink:needsUpdate:),
    )
}

/// In place of the delegate's method: records the update on the thread it came
/// on, and calls the delegate's own.
extern "C-unwind" fn observe(
    delegate: &NSObject,
    _: Sel,
    link: &CAMetalDisplayLink,
    update: &CAMetalDisplayLinkUpdate,
) {
    let given = Given {
        drawable: update.drawable().drawableID(),
        arrived: CACurrentMediaTime(),
        due: update.targetTimestamp(),
        target: update.targetPresentationTimestamp(),
    };
    GIVEN.with_borrow_mut(|all| all.push(given));
    // SAFETY: while this is called in the delegate method's place, this
    // selector is the method itself, with the signature it was added with.
    unsafe { msg_send![delegate, exactObservedLink: link, needsUpdate: update] }
}

/// The delegate's method observed, until this is dropped.
struct Observed(&'static AnyClass);

impl Observed {
    /// The delegate's class exists once a link has been made.
    fn start() -> Result<Self, String> {
        let (own, observed) = selectors();
        let name = std::ffi::CStr::from_bytes_with_nul(DELEGATE.as_bytes()).unwrap();
        let class = AnyClass::get(name)
            .filter(|class| class.instance_method(own).is_some())
            .ok_or_else(|| format!("no class {name:?} with the link delegate's method; fix: name the executor's delegate in this check"))?;
        if class.instance_method(observed).is_none() {
            let method = class.instance_method(own).unwrap();
            // SAFETY: the class is live, the selector is this check's own, and
            // the function has the method's signature, whose encoding it takes.
            unsafe {
                objc2::ffi::class_addMethod(
                    std::ptr::from_ref(class).cast_mut(),
                    observed,
                    std::mem::transmute::<*const (), objc2::runtime::Imp>(observe as *const ()),
                    objc2::ffi::method_getTypeEncoding(method),
                );
            }
        }
        let observed = Self(class);
        observed.exchange();
        Ok(observed)
    }

    fn exchange(&self) {
        let (own, observed) = selectors();
        let method = |name| self.0.instance_method(name).expect("a method added");
        // SAFETY: the two methods have one signature, and the observer calls
        // the delegate's own with what it was given.
        unsafe { method(own).exchange_implementation(method(observed)) }
    }
}

impl Drop for Observed {
    fn drop(&mut self) {
        self.exchange();
    }
}

/// One frame drawn: its update, which of the updates given that is, the period
/// it was handed with, the clock before and after its submit, which commits its
/// present, when its answer is due, and the answer.
struct Drawn {
    given: Given,
    at: usize,
    period: u64,
    began: f64,
    submitted: f64,
    expires: u64,
    answer: Option<Presentation>,
}

/// What Metal's own presented handler read for `frame`'s drawable, in
/// nanoseconds: zero where it was never shown, and none where nothing was read.
fn native(records: &[Presented], frame: usize) -> Option<u64> {
    let id = SubmissionId(BASE + frame as u64);
    let record = records.iter().find(|record| record.submission == id)?;
    let (_, seconds) = record.shown.as_ref().ok()?;
    let time = Duration::try_from_secs_f64(*seconds).ok()?;
    u64::try_from(time.as_nanos()).ok()
}

/// What a run is refused for, by frame: a frame missed, a submission with no
/// shown time, a shown time that is not its drawable's own, and a present after
/// its update's deadline.
fn refused(frames: &[Drawn], records: &[Presented]) -> Vec<String> {
    let expected: Vec<usize> = frames.iter().map(|frame| frame.given.drawable).collect();
    let shown = shown(records, frames.len(), Some(&expected));
    let mut errors = shown.err().unwrap_or_default();
    for (i, frame) in frames.iter().enumerate() {
        match (&frame.answer, native(records, i)) {
            (Some(Presentation::Presented { at }), Some(own)) if *at > 0 && own == *at => {}
            (Some(Presentation::Presented { at }), Some(0)) if *at > 0 => errors.push(format!(
                "frame {i} was answered shown at {at}, and its drawable was never shown"
            )),
            (Some(Presentation::Presented { at }), own) if *at > 0 => errors.push(format!(
                "frame {i} was answered shown at {at}, and its drawable's own time is {own:?}"
            )),
            (Some(Presentation::PresentSkipped), own) => errors.push(format!(
                "frame {i} was missed; its drawable's own time is {own:?}"
            )),
            (other, _) => errors.push(format!("frame {i} has no shown time: {other:?}")),
        }
        if frame.given.due < frame.began {
            errors.push(format!(
                "frame {i} was presented at least {:.2} ms after its deadline",
                (frame.began - frame.given.due) * 1e3
            ));
        }
    }
    errors
}

/// The frames whose deadline fell inside their own submit. The commit is in
/// there too, and which came first is not read.
fn inconclusive(frames: &[Drawn]) -> usize {
    let inside = |frame: &&Drawn| (frame.began..frame.submitted).contains(&frame.given.due);
    frames.iter().filter(inside).count()
}

/// Why a cadence cannot be judged: more than one frame in twenty of it is
/// inconclusive.
fn unjudged(frames: &[Drawn]) -> Option<String> {
    let (count, of) = (inconclusive(frames), frames.len());
    (20 * count > of).then(|| {
        format!(
            "the machine was too loaded to judge: {count} of {of} deadlines fell inside their own submit; fix: run it again with the machine idle"
        )
    })
}

/// The display's own interval, in nanoseconds: the middle of the periods it
/// handed. The rate is a request, and a half of one may be no whole number.
fn interval(frames: &[Drawn]) -> u64 {
    let mut periods: Vec<u64> = frames.iter().map(|frame| frame.period).collect();
    periods.sort_unstable();
    periods.get(periods.len() / 2).copied().unwrap_or(0)
}

/// How long a run of frames may take: three times a whole one's at the interval
/// observed, and at least a minute.
fn limit(interval: u64) -> Duration {
    let whole = Duration::from_nanos(interval.saturating_mul(3 * FRAMES as u64));
    whole.max(Duration::from_secs(60))
}

/// The updates given between the first frame's and the last's that no frame
/// was handed: how many, and how many of them were past their deadline by the
/// next update. One whose target did not increase tells no interval, and is
/// none of them.
fn unhanded(given: &[Given], frames: &[Drawn]) -> (usize, usize) {
    let (mut all, mut past) = (0, 0);
    for frames in frames.windows(2) {
        for at in frames[0].at + 1..frames[1].at {
            if given[at].target > given[at - 1].target {
                all += 1;
                past += usize::from(given[at].due <= given[at + 1].arrived);
            }
        }
    }
    (all, past)
}

/// The verdict on synthetic runs, with no window: a good one passes, each
/// seeded one is refused by what is wrong with it, and a deadline inside its
/// frame's submit is neither.
pub(super) fn verdict() {
    let run = |frames: usize| -> (Vec<Drawn>, Vec<Presented>) {
        let one = |i: usize| {
            let target = 10.0 + i as f64 / 60.0;
            let drawn = Drawn {
                given: Given {
                    drawable: 40 + i,
                    arrived: target - 0.030,
                    due: target - 0.016,
                    target,
                },
                at: 2 * i,
                period: SECOND / 60,
                began: target - 0.021,
                submitted: target - 0.020,
                expires: 0,
                answer: Some(Presentation::Presented {
                    at: Duration::from_secs_f64(target).as_nanos() as u64,
                }),
            };
            let record = Presented {
                submission: SubmissionId(BASE + i as u64),
                shown: Ok((drawn.given.drawable, target)),
            };
            (drawn, record)
        };
        (0..frames).map(one).unzip()
    };
    let (frames, records) = run(3);
    assert_eq!(refused(&frames, &records), [""; 0]);
    assert_eq!((inconclusive(&frames), unjudged(&frames)), (0, None));
    type Seed = fn(&mut Drawn, &mut Presented);
    let seeds: [(&str, Seed); 9] = [
        ("was missed", |f, _| {
            f.answer = Some(Presentation::PresentSkipped)
        }),
        ("has no shown time", |f, _| f.answer = None),
        ("has no shown time", |f, _| {
            f.answer = Some(Presentation::NotReported)
        }),
        ("has no shown time", |f, p| {
            f.answer = Some(Presentation::Presented { at: 0 });
            p.shown = Ok((f.given.drawable, 0.0));
        }),
        ("its drawable was never shown", |f, p| {
            p.shown = Ok((f.given.drawable, 0.0))
        }),
        ("its drawable's own time", |f, _| {
            if let Some(Presentation::Presented { at }) = &mut f.answer {
                *at += 1;
            }
        }),
        ("its drawable's own time", |f, p| {
            p.shown = Ok((f.given.drawable, -1.0))
        }),
        ("presented drawable", |f, _| f.given.drawable += 1),
        ("after its deadline", |f, _| f.given.due = f.began - 0.001),
    ];
    let mut kept = vec![];
    for (named, seed) in seeds {
        let (mut frames, mut records) = run(3);
        seed(&mut frames[1], &mut records[1]);
        let refusals = refused(&frames, &records);
        if !matches!(&refusals[..], [one] if one.contains("frame 1") && one.contains(named)) {
            kept.push(format!("{named}: {refusals:?}"));
        }
    }
    assert_eq!(kept, [""; 0], "seeds not refused by name");
    // A deadline inside its frame's submit is counted, and one the submit had
    // returned by is not.
    for (due, counted) in [(0.0, 1), (0.0005, 1), (0.001, 0)] {
        let (mut frames, records) = run(3);
        (frames[1].began, frames[1].submitted) = (10.0, 10.001);
        frames[1].given.due = 10.0 + due;
        assert_eq!(refused(&frames, &records), [""; 0], "{due}");
        assert_eq!(inconclusive(&frames), counted, "{due}");
    }
    // One frame in twenty is judged, and one more is not.
    let (mut frames, _) = run(FRAMES);
    for (i, judged) in [(FRAMES / 20, true), (FRAMES / 20 + 1, false)] {
        for frame in &mut frames[..i] {
            frame.given.due = (frame.began + frame.submitted) / 2.0;
        }
        assert_eq!(inconclusive(&frames), i);
        assert_eq!(unjudged(&frames).is_none(), judged, "{i}");
    }
    let statuses = [(0, 0), (0, 1), (1, 0), (1, 1)].map(|(f, u)| status(f, u));
    assert_eq!(statuses, [0, UNSEEN, 1, 1]);
    assert_eq!(interval(&frames), SECOND / 60);
    let limits = [0, SECOND / 60, SECOND / 10].map(|each| limit(each).as_secs());
    assert_eq!(limits, [60, 60, 180]);
    // Between the frames one update is past its deadline, and one is not.
    let (frames, _) = run(3);
    let between = |i: usize, due: f64| Given {
        due,
        target: frames[i].given.target + 0.001,
        ..frames[i].given
    };
    let given = [
        frames[0].given,
        between(0, 0.0),
        frames[1].given,
        between(1, 100.0),
        frames[2].given,
    ];
    assert_eq!(unhanded(&given, &frames), (2, 1));
}

/// The frame thread's loop, as a mount makes its turns: takes an update, draws
/// and presents on it while `draws` says so, drops the binding, and polls for
/// what the wake or an expiry says is ready, until every frame is answered.
fn turns(
    e: &mut MetalFrameExecutor,
    d: &mut MetalDevice,
    wake: &NoticeWake,
    base: u64,
    draws: impl Fn(&[Drawn]) -> bool,
) -> Result<Vec<Drawn>, String> {
    let start = Instant::now();
    let mut frames: Vec<Drawn> = vec![];
    let mut asked = false;
    loop {
        let drawing = draws(&frames);
        if drawing != asked {
            e.updates(drawing)?;
            asked = drawing;
        }
        let owed = frames.iter().filter(|frame| frame.answer.is_none());
        let due = owed.map(|frame| frame.expires).chain(e.poll_by(d)).min();
        if !drawing && frames.iter().all(|frame| frame.answer.is_some()) {
            return Ok(frames);
        }
        let taken = start.elapsed();
        if taken > limit(0) && taken > limit(interval(&frames)) {
            return Err(format!(
                "{} frames drawn in {} s",
                frames.len(),
                taken.as_secs()
            ));
        }
        let armed = wake.arm();
        let answer = match wake.take_feedback() {
            true => Wait::Deadline,
            false => e.wait(&armed, due, SECOND)?,
        };
        match answer {
            Wait::Update {
                target,
                period,
                binding,
                ..
            } => {
                let i = frames.len();
                let (at, given) = GIVEN
                    .with_borrow(|all| all.last().map(|given| (all.len() - 1, *given)))
                    .ok_or("an update was handed and none was given")?;
                if Duration::from_secs_f64(given.target).as_nanos() != u128::from(target) {
                    return Err(format!(
                        "frame {i} was handed an update shown at {target}, and the link's last is shown at {}",
                        given.target
                    ));
                }
                let id = SubmissionId(base + i as u64);
                let submitting = MetalFrameExecutor::now();
                let picture = frame(i);
                // The commit is inside the call, so it is between the two reads.
                let began = CACurrentMediaTime();
                d.submit(id, &picture);
                let submitted = CACurrentMediaTime();
                drop(binding);
                frames.push(Drawn {
                    given,
                    at,
                    period,
                    began,
                    submitted,
                    expires: e.expires(d, id, submitting),
                    answer: None,
                });
            }
            Wait::Wake => drop(wake.take_feedback()),
            Wait::Deadline => {}
            Wait::Rest if drawing => {
                return Err(format!(
                    "the windowed link gave no update in a second, after {} frames; {UNSEEN_CAUSES}",
                    frames.len()
                ));
            }
            Wait::Rest => {}
        }
        for reply in d.poll() {
            match (&reply.body, reply.body.presentation_outcome()) {
                (_, Some(outcome)) => {
                    let i = reply.submission.0.wrapping_sub(base) as usize;
                    let frame = frames
                        .get_mut(i)
                        .ok_or_else(|| format!("an answer no frame is owed: {reply:?}"))?;
                    if frame.answer.replace(outcome).is_some() {
                        return Err(format!("frame {i} was answered twice: {reply:?}"));
                    }
                }
                (
                    ReplyBody::Refused(_) | ReplyBody::Fault { .. } | ReplyBody::DeviceLost { .. },
                    _,
                ) => return Err(format!("{reply:?}")),
                _ => {}
            }
        }
    }
}

/// One cadence, on the frame thread: the host's order of calls, then frames
/// until one is shown (a window's first pictures are answered with no shown
/// time), then the frames that are read. What it answers is why the machine's
/// load let none of it be judged.
fn cadence(host: &HostLayer, rate: f64, cadence: Cadence) -> Result<Option<String>, String> {
    let label = format!("frame executor at the {cadence:?} cadence of a {rate} Hz display");
    let rate = match cadence {
        Cadence::Full => rate,
        Cadence::Half => rate / 2.0,
    };
    let hz = NonZeroU32::new(rate.round() as u32).ok_or("a display of no rate")?;
    let interrupt = MetalInterrupt::new();
    let wake = NoticeWake::with_signal(interrupt.signal());
    wake.bind();
    let mut e = MetalFrameExecutor::for_host(host, Capabilities::default(), &interrupt)?;
    let mut d = e.recover(None, 1)?;
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        match d.attach_host_layer(SURFACE, host, [SIDE, SIDE], true) {
            Err(held) if held.contains("has not let go") && Instant::now() < limit => {
                std::thread::sleep(Duration::from_millis(5));
            }
            attached => break attached?,
        }
    }
    setup_texture(&mut d);
    e.follow(&mut d, SURFACE)?;
    e.rate(&mut d, hz)?;
    let observed = Observed::start()?;
    GIVEN.take();
    let seen = |frame: &Drawn| matches!(frame.answer, Some(Presentation::Presented { .. }));
    let first = turns(&mut e, &mut d, &wake, BASE / 2, |frames| {
        frames.len() < 120 && !frames.iter().any(seen)
    })?;
    if !first.iter().any(seen) {
        return Err(format!(
            "none of {} frames was shown; {UNSEEN_CAUSES}",
            first.len()
        ));
    }
    d.record_presentations(SURFACE)?;
    GIVEN.take();
    let frames = turns(&mut e, &mut d, &wake, BASE, |frames| frames.len() < FRAMES)?;
    drop(observed);
    let presented = presented(&d, FRAMES);
    let expected: Vec<usize> = frames.iter().map(|frame| frame.given.drawable).collect();
    let reading = Reading {
        period: interval(&frames) as f64 / 1e9,
        frames: frames
            .iter()
            .enumerate()
            .map(|(i, frame)| {
                let at = native(&presented, i).unwrap_or(0) as f64 / 1e9;
                (frame.given.arrived, frame.given.target, at)
            })
            .collect(),
    };
    let count = inconclusive(&frames);
    reading.report(&label, &format!(", inconclusive {count}"));
    let (all, past) = GIVEN.with_borrow(|given| unhanded(given, &frames));
    let margin = frames
        .iter()
        .map(|frame| frame.given.due - frame.submitted)
        .fold(f64::INFINITY, f64::min);
    println!(
        "pacing {label}: updates not handed {all}, discarded past their deadline {past}; the nearest deadline {:.2} ms after its frame's submit returned",
        margin * 1e3
    );
    let mut errors = refused(&frames, &presented);
    for (seed, records) in seeded(&presented) {
        match shown(&records, FRAMES, Some(&expected)) {
            Err(refusal) => println!("pacing seed {seed} of the {label}: refused: {refusal:?}"),
            Ok(_) => errors.push(format!("the seeded {seed} was not refused")),
        }
    }
    d.detach_surface(SURFACE);
    match errors.is_empty() {
        true => Ok(unjudged(&frames).map(|why| format!("{label}: {why}"))),
        false => Err(format!("{label}: {}", errors.join("; "))),
    }
}

/// Both cadences on a frame thread of their own, while main keeps the window:
/// what failed, and what could not be judged.
pub(super) fn executor(w: &Window, main: MainThreadMarker, rate: f64) -> Verdicts {
    let made = HostLayer::new(&w.layer, main)
        .and_then(|host| host.set_pixel_size([SIDE, SIDE], main).map(|()| host));
    let host = match made {
        Ok(host) => host,
        Err(why) => return (vec![why], vec![]),
    };
    let thread = std::thread::spawn(move || {
        let read = [Cadence::Full, Cadence::Half].map(|each| cadence(&host, rate, each));
        (read, host)
    });
    while !thread.is_finished() {
        pump();
        std::thread::sleep(Duration::from_millis(1));
    }
    let Ok((read, host)) = thread.join() else {
        return (vec!["the frame thread panicked".into()], vec![]);
    };
    let (mut errors, mut unread) = (vec![], vec![]);
    for each in read {
        match each {
            Ok(why) => unread.extend(why),
            Err(why) => errors.push(why),
        }
    }
    errors.extend(host.release().err().map(|(_, why)| why.to_owned()));
    (errors, unread)
}
