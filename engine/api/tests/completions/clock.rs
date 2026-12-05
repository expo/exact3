use super::harness::*;
use exact_core_engine::CoreEngine;
use exact_engine_api::*;

const TIMER: &str = r#"component App
  state identity = 1
  state count = 0
  state draft = "start"
  state visible = true
  action add
    count = count + 1
  action edit(v: string)
    draft = v
  action hide
    visible = false
  view
    column testId="root"
      input value=draft input=edit testId="field" aria-label="Draft"
      button press=add testId="add"
        text "Add"
      button press=hide testId="hide"
        text "Hide"
      text `${count}` testId="state"
"#;

/// Lightweight `Deadlines` test harness enforcing `(session, generation, owner)` identity
/// over a live `CoreEngine`.
struct CapturedClock {
    inner: CoreEngine,
    session: u64,
    construction: Construction,
    live: Option<Box<dyn FnMut() -> f64>>,
    now_ms: f64,
    next_owner: u64,
    armed: Option<ArmedDeadline>,
}

impl CapturedClock {
    fn new(source: &str, session: u64, due_at_ms: Option<f64>) -> Self {
        let inner = core(source, session);
        let construction =
            exact_engine_api::reply_authority::ReplyEpoch::default().construction(session);
        let mut this = Self {
            inner,
            session,
            construction,
            live: None,
            now_ms: 0.,
            next_owner: 0,
            armed: None,
        };
        if let Some(at_ms) = due_at_ms {
            this.arm(at_ms);
        }
        this
    }

    fn arm(&mut self, at_ms: f64) {
        self.next_owner += 1;
        self.armed = Some(ArmedDeadline {
            time: Deadline {
                at_ms,
                now_ms: self.now_ms,
                tolerance_ms: 0.,
            },
            construction: self.construction,
            owner: self.next_owner,
        });
    }

    fn cancel(&mut self) {
        self.armed = None;
    }

    fn check_arm(&self, arm: ArmedDeadline, now_ms: f64) -> Result<(), Verdict> {
        if !now_ms.is_finite() || now_ms < 0. {
            return Err(Verdict::AppRefused);
        }
        if arm.construction.session != self.session {
            return Err(Verdict::WrongSession);
        }
        if arm.construction != self.construction {
            return Err(Verdict::StaleGeneration);
        }
        match self.armed {
            Some(current) if current == arm => Ok(()),
            _ => Err(Verdict::OwnerGone),
        }
    }
}

impl Engine for CapturedClock {
    type Capability = <CoreEngine as Engine>::Capability;
    fn info(c: &Self::Capability) -> CapabilityInfo {
        <CoreEngine as Engine>::info(c)
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        self.inner.open(url)
    }
    fn post(&mut self, event: Event) -> Verdict {
        if matches!(event, Event::Clock { .. }) && self.live.is_some() {
            return Verdict::AppRefused;
        }
        self.inner.post(event)
    }
    fn deliver(&mut self, c: &Self::Capability, r: Reply) -> Verdict {
        self.inner.deliver(c, r)
    }
    fn run(&mut self) -> Verdict {
        self.inner.run()
    }
    fn sync(&mut self, q: Question) -> Result<Answered, Verdict> {
        self.inner.sync(q)
    }
    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        self.inner.take_work()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.inner.take_cancelled()
    }
    fn resize(&mut self, v: Viewport) -> Verdict {
        self.inner.resize(v)
    }
    fn acknowledge(&mut self, a: Acknowledgement) -> Verdict {
        self.inner.acknowledge(a)
    }
    fn refuse(&mut self, a: Acknowledgement) -> Verdict {
        self.inner.refuse(a)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.inner.take_revision()
    }
    fn url(&self) -> String {
        self.inner.url()
    }
    fn turns(&self, since: u64) -> Vec<Turn> {
        self.inner.turns(since)
    }
}

impl Inspect for CapturedClock {
    fn state(&mut self) -> String {
        self.inner.state()
    }
}

impl Deadlines for CapturedClock {
    fn live_clock(&mut self, mut clock: Box<dyn FnMut() -> f64>) -> Verdict {
        let sampled = clock();
        if !sampled.is_finite() || sampled < 0. {
            return Verdict::AppRefused;
        }
        self.now_ms = sampled;
        if let Some(arm) = self.armed {
            self.arm(sampled + arm.time.at_ms);
        }
        self.live = Some(clock);
        Verdict::Accepted
    }

    fn deadline(&self) -> Option<Deadline> {
        self.armed.map(|a| a.time)
    }

    fn armed_deadline(&mut self) -> Option<ArmedDeadline> {
        self.armed
    }

    fn post_deadline(&mut self, arm: ArmedDeadline, now_ms: f64) -> Verdict {
        if let Err(v) = self.check_arm(arm, now_ms) {
            return v;
        }
        self.now_ms = self.now_ms.max(now_ms);
        self.armed = None;
        let add = node(&mut self.inner, "add");
        self.inner.post(Event::Press { node: add })
    }
}

fn wake(e: &mut impl Deadlines, arm: ArmedDeadline, now_ms: f64) -> Verdict {
    let posted = e.post_deadline(arm, now_ms);
    if posted == Verdict::Queued {
        e.run()
    } else {
        posted
    }
}

#[test]
pub(super) fn completion_deadlines_use_both_seek_and_platform_monotonic_clocks() {
    for real in [false, true] {
        let mut d = Drive::new(CapturedClock::new(TIMER, 7, Some(10.)));
        let start = std::time::Instant::now();
        if real {
            assert_eq!(
                d.e.live_clock(Box::new(
                    move || 1000. + start.elapsed().as_secs_f64() * 1000.
                )),
                Verdict::Accepted
            );
        }
        let deadline = d.e.deadline().unwrap();
        assert!(deadline.at_ms.is_finite());
        assert!(deadline.tolerance_ms >= 0.);
        let due = d.e.armed_deadline().unwrap();
        let before = d.capture();
        assert_eq!(wake(&mut d.e, due, -1.), Verdict::AppRefused);
        unchanged(&before, &d.capture(), Verdict::AppRefused).unwrap();
        assert_eq!(d.e.state(), "0");

        let now = if real { due.time.at_ms } else { 10. };
        assert_eq!(wake(&mut d.e, due, now), Verdict::Accepted);
        assert_eq!(d.e.state(), "1");
        assert_eq!(d.e.deadline(), None);
        // Repeating delivery of the spent arm is refused as OwnerGone.
        let before = d.capture();
        assert_eq!(wake(&mut d.e, due, now), Verdict::OwnerGone);
        unchanged(&before, &d.capture(), Verdict::OwnerGone).unwrap();
        d.usable();
    }
}

#[test]
pub(super) fn completion_captured_clock_checks_session_and_keeps_the_current_arm() {
    let mut origin = Drive::new(CapturedClock::new(TIMER, 8, Some(10.)));
    let mut target = Drive::new(CapturedClock::new(TIMER, 7, Some(10.)));
    let old = origin.e.armed_deadline().unwrap();
    let current = target.e.armed_deadline().unwrap();
    let before = target.capture();
    let turns = target.e.turns(0);
    assert_eq!(
        wake(&mut target.e, old, old.time.at_ms),
        Verdict::WrongSession
    );
    unchanged(&before, &target.capture(), Verdict::WrongSession).unwrap();
    assert_eq!(target.e.turns(0), turns);
    assert_eq!(target.e.armed_deadline(), Some(current));
    assert_eq!(
        wake(&mut target.e, current, current.time.at_ms),
        Verdict::Accepted
    );
    target.usable();
    origin.usable();
}

#[test]
pub(super) fn completion_explorer_restored_timer_instance_alias() {
    // Reopening the same session id produces a fresh Construction stamp;
    // an arm captured before restore is refused as StaleGeneration.
    let mut first = Drive::new(CapturedClock::new(TIMER, 7, Some(10.)));
    let old = first.e.armed_deadline().unwrap();
    let mut restored = Drive::new(CapturedClock::new(TIMER, 7, Some(10.)));
    let current = restored.e.armed_deadline().unwrap();
    assert_eq!(current.time, old.time);
    assert_eq!(current.owner, old.owner);
    assert_ne!(current.construction, old.construction);

    let before = restored.capture();
    assert_eq!(
        wake(&mut restored.e, old, old.time.at_ms),
        Verdict::StaleGeneration
    );
    unchanged(&before, &restored.capture(), Verdict::StaleGeneration).unwrap();
    assert_eq!(
        wake(&mut restored.e, current, current.time.at_ms),
        Verdict::Accepted
    );
    assert_eq!(restored.e.state(), "1");

    // Cancelling the arm before wake refuses as OwnerGone.
    restored.e.arm(20.);
    let cancelled = restored.e.armed_deadline().unwrap();
    restored.e.cancel();
    assert_eq!(wake(&mut restored.e, cancelled, 20.), Verdict::OwnerGone);

    // Verify ClockFiring closed structure fields.
    super::closed_clock(ClockFiring {
        arm: current,
        now_ms: 10.,
        step: Some(ClockStep {
            scheduled_ms: Some(10.),
            by_ms: 10.,
        }),
        live: Some(LiveClockStep {
            cutoff_ms: 10.,
            samples: vec![10.],
        }),
        arrival: Arrival::try_from(10.).ok(),
    });
}
