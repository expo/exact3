use std::time::Duration;

use exact_sync_api::{
    Availability, Failure, Happened, Inadmissible, Installed, Next, Pace, PaceSettings,
};

const SETTINGS: PaceSettings = PaceSettings {
    idle: Duration::from_secs(30),
    retry_first: Duration::from_secs(2),
    retry_most: Duration::from_secs(12),
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Wanted,
    Ready,
    Timer,
    Asked(bool),
    Failed,
    Progress,
    NothingNew,
    Refusal,
    Stop,
}

impl Event {
    fn apply(self, pace: &mut Pace) -> Next {
        let happened: Happened<'_, ()> = match self {
            Self::Wanted => Happened::Wanted,
            Self::Ready => Happened::Ready,
            Self::Timer => Happened::Timer,
            Self::Asked(bytes) => Happened::Asked { bytes },
            Self::Failed => Happened::Failed,
            Self::Progress => Happened::Installed(&Installed::Installed),
            Self::NothingNew => Happened::Installed(&Installed::NothingNew),
            Self::Refusal => Happened::Installed(&Installed::RefusedByServer(1)),
            Self::Stop => Happened::Installed(&Installed::WrongPeer),
        };
        pace.on(happened)
    }
}

use Event::*;
use Next::*;

fn expect(steps: &[(Event, Next)]) {
    let mut pace = Pace::new(SETTINGS);
    for &(event, expected) in steps {
        assert_eq!(event.apply(&mut pace), expected, "{event:?}");
    }
}

#[test]
fn ready_opens_a_cycle() {
    expect(&[(Ready, Ask), (Asked(true), Hold), (Timer, Hold)]);
    expect(&[(Timer, Ask), (Asked(true), Hold), (Wanted, Hold)]);
}

#[test]
fn replies_outside_a_cycle_and_duplicate_door_answers_are_ignored() {
    expect(&[
        (Asked(true), Hold),
        (Asked(false), Hold),
        (Failed, Hold),
        (Progress, Hold),
        (NothingNew, Hold),
        (Refusal, Hold),
        (Stop, Hold),
        (Timer, Ask),
        (Asked(true), Hold),
        (Asked(false), Hold),
        (Asked(true), Hold),
        (NothingNew, Wait(SETTINGS.idle)),
        (Asked(false), Hold),
        (Failed, Hold),
        (Stop, Hold),
        (Timer, Ask),
        (Failed, Wait(SETTINGS.retry_first)),
    ]);
}

#[test]
fn a_new_reply_asks_again_and_an_idle_reply_sets_the_timer() {
    expect(&[
        (Wanted, Ask),
        (Asked(true), Hold),
        (Progress, Ask),
        (Asked(true), Hold),
        (Timer, Hold),
        (NothingNew, Wait(SETTINGS.idle)),
        (Timer, Ask),
    ]);
}

#[test]
fn wanted_during_a_cycle_survives_an_idle_reply() {
    expect(&[
        (Wanted, Ask),
        (Wanted, Hold),
        (Asked(true), Hold),
        (NothingNew, Ask),
        (Asked(true), Hold),
        (Ready, Hold),
        (Ready, Hold),
        (Timer, Hold),
        (NothingNew, Ask),
        (NothingNew, Wait(SETTINGS.idle)),
    ]);
}

#[test]
fn retries_double_up_to_the_cap_and_stay_there() {
    let mut pace = Pace::new(SETTINGS);
    for (event, seconds) in [(Asked(false), 2), (Failed, 4), (Refusal, 8), (Failed, 12)] {
        assert_eq!(Timer.apply(&mut pace), Ask);
        assert_eq!(event.apply(&mut pace), Wait(Duration::from_secs(seconds)));
    }
    for _ in 5..=256 {
        assert_eq!(Timer.apply(&mut pace), Ask);
        assert_eq!(Failed.apply(&mut pace), Wait(SETTINGS.retry_most));
    }
}

#[test]
fn retry_handles_duration_limits_and_a_zero_delay() {
    for (first, most, expected) in [
        (Duration::MAX, SETTINGS.retry_most, SETTINGS.retry_most),
        (
            Duration::MAX / 2 + Duration::from_nanos(1),
            Duration::MAX,
            Duration::MAX,
        ),
        (Duration::ZERO, Duration::MAX, Duration::ZERO),
        (Duration::MAX, Duration::ZERO, Duration::ZERO),
    ] {
        let mut pace = Pace::new(PaceSettings {
            retry_first: first,
            retry_most: most,
            ..SETTINGS
        });
        assert_eq!(Wanted.apply(&mut pace), Ask);
        assert_eq!(Failed.apply(&mut pace), Wait(first.min(most)));
        assert_eq!(Wanted.apply(&mut pace), Hold);
        assert_eq!(Timer.apply(&mut pace), Ask);
        assert_eq!(Failed.apply(&mut pace), Wait(expected));
    }
}

#[test]
fn either_success_resets_the_retry_delay() {
    expect(&[
        (Wanted, Ask),
        (Asked(false), Wait(SETTINGS.retry_first)),
        (Timer, Ask),
        (Progress, Ask),
        (Failed, Wait(SETTINGS.retry_first)),
        (Timer, Ask),
        (Wanted, Hold),
        (NothingNew, Ask),
        (Refusal, Wait(SETTINGS.retry_first)),
        (Timer, Ask),
        (NothingNew, Wait(SETTINGS.idle)),
        (Timer, Ask),
        (Failed, Wait(SETTINGS.retry_first)),
    ]);

    let mut pace = Pace::new(SETTINGS);
    assert_eq!(Wanted.apply(&mut pace), Ask);
    assert_eq!(Failed.apply(&mut pace), Wait(SETTINGS.retry_first));
    assert_eq!(Timer.apply(&mut pace), Ask);
    assert_eq!(
        pace.on::<()>(Happened::Installed(&Installed::Reopened)),
        Ask
    );
    assert_eq!(Failed.apply(&mut pace), Wait(SETTINGS.retry_first));
}

#[test]
fn a_save_during_retry_wait_leaves_the_timer_armed() {
    expect(&[
        (Wanted, Ask),
        (Failed, Wait(SETTINGS.retry_first)),
        (Wanted, Hold),
        (Timer, Ask),
        (NothingNew, Wait(SETTINGS.idle)),
    ]);
}

#[test]
fn ready_interrupts_retry_wait_and_preserves_the_delay() {
    expect(&[
        (Wanted, Ask),
        (Failed, Wait(SETTINGS.retry_first)),
        (Timer, Ask),
        (Failed, Wait(SETTINGS.retry_first * 2)),
        (Ready, Ask),
        (Failed, Wait(SETTINGS.retry_first * 4)),
    ]);
}

#[test]
fn a_save_during_idle_wait_asks_now() {
    expect(&[
        (Ready, Ask),
        (NothingNew, Wait(SETTINGS.idle)),
        (Wanted, Ask),
    ]);
}

#[test]
fn a_stopping_reply_ends_exchange_permanently() {
    for installed in [
        Installed::WrongPeer,
        Installed::CopiedStore,
        Installed::RefusedByServer(2),
    ] {
        let mut pace = Pace::new(SETTINGS);
        assert_eq!(Wanted.apply(&mut pace), Ask);
        assert_eq!(Wanted.apply(&mut pace), Hold);
        assert_eq!(
            pace.on::<()>(Happened::Installed(&installed)),
            Hold,
            "{installed:?}"
        );
        for event in EVENTS {
            assert_eq!(event.apply(&mut pace), Hold, "{installed:?}, {event:?}");
        }
    }
}

#[test]
fn installed_answers_are_classed() {
    for installed in [
        Installed::Installed,
        Installed::NothingNew,
        Installed::NotAReply,
        Installed::RefusedByServer(1),
        Installed::RefusedByServer(2),
        Installed::WrongPeer,
        Installed::CopiedStore,
        Installed::TooLarge,
        Installed::Busy,
        Installed::InvalidBatch(Inadmissible::EntryLimit),
        Installed::StoreFailed(Failure::Load(())),
        Installed::Unsettled,
        Installed::Reopened,
        Installed::Unavailable(Availability::Opened),
    ] {
        let expected = match installed {
            Installed::Installed | Installed::Reopened => Ask,
            Installed::NothingNew => Wait(SETTINGS.idle),
            Installed::WrongPeer | Installed::CopiedStore | Installed::RefusedByServer(2) => Hold,
            Installed::NotAReply
            | Installed::RefusedByServer(_)
            | Installed::TooLarge
            | Installed::Busy
            | Installed::InvalidBatch(_)
            | Installed::StoreFailed(_)
            | Installed::Unsettled
            | Installed::Unavailable(_) => Wait(SETTINGS.retry_first),
        };
        let mut pace = Pace::new(SETTINGS);
        assert_eq!(Wanted.apply(&mut pace), Ask);
        assert_eq!(
            pace.on(Happened::Installed(&installed)),
            expected,
            "{installed:?}"
        );
    }
}

const EVENTS: [Event; 10] = [
    Wanted,
    Ready,
    Timer,
    Asked(false),
    Asked(true),
    Failed,
    Progress,
    NothingNew,
    Refusal,
    Stop,
];

fn every_sequence(mut check: impl FnMut(&[Event])) {
    fn walk(events: &mut Vec<Event>, depth: usize, check: &mut impl FnMut(&[Event])) -> usize {
        check(events);
        let mut visited = 1;
        if depth != 0 {
            for event in EVENTS {
                events.push(event);
                visited += walk(events, depth - 1, check);
                events.pop();
            }
        }
        visited
    }

    assert_eq!(walk(&mut Vec::new(), 6, &mut check), 1_111_111);
}

fn answers(events: &[Event]) -> impl Iterator<Item = (Event, Next)> + '_ {
    let mut pace = Pace::new(SETTINGS);
    events
        .iter()
        .map(move |&event| (event, event.apply(&mut pace)))
}

struct Step {
    event: Event,
    answer: Next,
    cycle_still_open: bool,
    stopped_here: bool,
}

// Delimit cycles by what the host was told to do and by the closing events.
fn steps(events: &[Event]) -> impl Iterator<Item = Step> + '_ {
    let mut open = None;
    answers(events).map(move |(event, answer)| {
        let mut stopped_here = false;
        if let Some(bytes_reported) = &mut open {
            match event {
                Asked(true) => *bytes_reported = true,
                Asked(false) if !*bytes_reported => open = None,
                Failed | Progress | NothingNew | Refusal => open = None,
                Stop => {
                    open = None;
                    stopped_here = true;
                }
                Wanted | Ready | Timer | Asked(false) => {}
            }
        }
        let cycle_still_open = open.is_some();
        if answer == Ask {
            open = Some(false);
        }
        Step {
            event,
            answer,
            cycle_still_open,
            stopped_here,
        }
    })
}

#[test]
fn no_second_ask_in_an_open_cycle() {
    every_sequence(|events| {
        for step in steps(events) {
            assert!(!step.cycle_still_open || step.answer != Ask, "{events:?}");
        }
    });
}

#[test]
fn never_silent_once_the_host_starts() {
    every_sequence(|events| {
        let mut started = false;
        let mut stopped = false;
        let mut timer_set = false;
        for step in steps(events) {
            started |= matches!(step.event, Wanted | Ready | Timer);
            stopped |= step.stopped_here;
            if step.event == Timer || step.answer == Ask {
                timer_set = false;
            }
            timer_set |= matches!(step.answer, Wait(_));
            assert!(
                !started || stopped || step.cycle_still_open || step.answer == Ask || timer_set,
                "{events:?}"
            );
        }
    });
}

#[test]
fn wanted_gets_an_ask_before_an_idle_wait() {
    every_sequence(|events| {
        let mut wanted = false;
        for (event, answer) in answers(events) {
            wanted |= matches!(event, Wanted | Ready);
            wanted &= answer != Ask;
            assert!(!wanted || answer != Wait(SETTINGS.idle), "{events:?}");
        }
    });
}

#[test]
fn retry_wait_holds_until_timer_or_ready() {
    every_sequence(|events| {
        let mut retrying = false;
        for (event, answer) in answers(events) {
            retrying &= !matches!(event, Timer | Ready);
            assert!(!retrying || answer != Ask, "{events:?}");
            retrying |= matches!(answer, Wait(delay) if delay != SETTINGS.idle);
        }
    });
}
