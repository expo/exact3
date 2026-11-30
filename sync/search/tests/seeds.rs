use std::{borrow::Cow, convert::Infallible};

use exact_sync_api::{
    Batch, Core, Edit, Handle, Installation, Intent, Limits, NotInstalled, NotSaved, Poll, Rows,
    Saved, Start, Stored, ViewRow, Write, WrongPeer,
};
use exact_sync_client::{read, Confirmed, ConfirmedRow, ReferenceClient};
use exact_sync_search::{
    search::{replay, search, Outcome},
    store::Fate,
    wire,
    world::{Event, Menu, World},
};

macro_rules! changed_core {
    ($name:ident, $act:expr, $window:expr $(, $read:expr)?) => {
        struct $name;

        impl Core for $name {
            fn open(stored: &Stored, incarnation: u64) -> Result<(), WrongPeer> {
                ReferenceClient::open(stored, incarnation)
            }

            fn certify(
                stored: &Stored,
                durable: bool,
                incarnation: u64,
                installation: Installation,
                limits: Limits,
            ) -> Result<(u64, Option<Batch>), WrongPeer> {
                ReferenceClient::certify(stored, durable, incarnation, installation, limits)
            }

            fn act(
                stored: &Stored,
                intent: &Intent,
                edits: &[Edit],
                limits: Limits,
            ) -> Result<(Batch, Saved), NotSaved> {
                let (batch, saved) = ReferenceClient::act(stored, intent, edits, limits)?;
                Ok((batch, ($act)(saved)))
            }

            fn dismiss(stored: &Stored, handle: Handle, edits: &[Edit]) -> Option<Batch> {
                ReferenceClient::dismiss(stored, handle, edits)
            }

            fn install(
                stored: &Stored,
                reply: &[u8],
                limits: Limits,
            ) -> Result<Batch, NotInstalled> {
                ReferenceClient::install(stored, reply, limits)
            }

            fn poll(stored: &Stored, handle: Handle) -> Poll {
                ReferenceClient::poll(stored, handle)
            }

            fn writes(stored: &Stored) -> Vec<Write> {
                ReferenceClient::writes(stored)
            }

            fn window(stored: &Stored, limits: Limits) -> Vec<ViewRow> {
                ($window)(stored, limits)
            }

            $(
                fn read(stored: &Stored, start: Start<'_>, limit: usize, limits: Limits) -> Vec<ViewRow> {
                    ($read)(stored, start, limit, limits)
                }
            )?

            fn request(stored: &Stored, limits: Limits) -> Vec<u8> {
                ReferenceClient::request(stored, limits)
            }
        }
    };
}

changed_core!(
    WrongKey,
    |(handle, key): Saved| (handle, key.map(|_| b"invented-key".to_vec())),
    ReferenceClient::window
);

changed_core!(
    InventedRow,
    std::convert::identity,
    |stored: &Stored, limits| {
        let mut window = ReferenceClient::window(stored, limits);
        if stored.head.is_some() && stored.last_saved() == 0 {
            window.push(ViewRow {
                key: b"invented".to_vec(),
                row: vec![0, 1, b'x', 0, 0],
                pending: false,
            });
        }
        window
    }
);

#[test]
fn wrong_add_key_in_the_saved_reply_is_refused() {
    let outcome = search::<WrongKey>(&Menu::small(), 3, None);
    let found = outcome
        .found
        .expect("the search must judge the returned key");
    assert_eq!(found.refusal.promise, "NEW_KEY");
    assert!(found.refusal.detail.contains("act returned key"));
    assert_eq!(found.depth, 3);
    println!("{}", found.replay);
}

#[test]
fn invented_row_is_refused_in_search_and_on_the_five_event_durable_reopen() {
    let menu = Menu::small();
    let history = [
        Event::Open { durable: false },
        Event::Certify(Fate::Returned),
        Event::Stop,
        Event::Open { durable: true },
        Event::Certify(Fate::Returned),
    ];
    let control = replay::<ReferenceClient>(&menu, &history);
    assert!(!control.contains("REFUSED"), "{control}");

    // The stored value is already visible at the first certification. A
    // stateless core gives its same wrong answer when that value is reopened.
    let outcome = search::<InventedRow>(&menu, history.len(), None);
    let found = outcome
        .found
        .expect("the search must judge the published row");
    assert_eq!(found.refusal.promise, "P6");
    assert!(found.refusal.detail.contains("window() shows"));
    assert_eq!(found.depth, 2);
    println!("{}", found.replay);

    let mut world = World::<InventedRow>::new(&menu);
    for event in &history[..4] {
        world = world.transition(&menu, *event, &mut None).unwrap().unwrap();
    }
    let mut log = Some(String::new());
    let result = world.step(&menu, history[4], &mut log).unwrap();
    let error = result
        .err()
        .expect("the fifth event must refuse the invented row");
    assert_eq!(error.promise, "P6");
    assert!(error.detail.contains("window() shows"));
    println!(
        "5. {} refused by {}: {}",
        log.unwrap(),
        error.promise,
        error.detail
    );
}

changed_core!(
    AfterAsAt,
    std::convert::identity,
    ReferenceClient::window,
    |stored, start, limit, limits| {
        let start = match start {
            Start::After(key) => Start::At(key),
            start => start,
        };
        ReferenceClient::read(stored, start, limit, limits)
    }
);

struct CutConfirmed<'a> {
    rows: &'a Rows,
    limit: usize,
}

impl Confirmed for CutConfirmed<'_> {
    type Error = Infallible;

    fn get(&self, key: &[u8]) -> Result<Option<Cow<'_, [u8]>>, Self::Error> {
        Confirmed::get(self.rows, key)
    }

    fn rows(&self, start: Start<'_>, limit: usize) -> Result<Vec<ConfirmedRow<'_>>, Self::Error> {
        self.rows.rows(start, limit.min(self.limit))
    }

    fn count(&self) -> Result<usize, Self::Error> {
        self.rows.count()
    }
}

changed_core!(
    ShortConfirmedRead,
    std::convert::identity,
    ReferenceClient::window,
    |stored: &Stored, start, limit, limits| {
        let confirmed = CutConfirmed {
            rows: &stored.confirmed,
            limit,
        };
        let Ok(rows) = read(&confirmed, &stored.pending, start, limit, limits);
        rows
    }
);

fn read_refusal(outcome: Outcome, demand: &str, expected: (usize, usize, usize)) {
    println!("{outcome}");
    let found = outcome
        .found
        .expect("the search must refuse the wrong read");
    assert_eq!(found.refusal.promise, "P6");
    assert!(found.refusal.detail.contains(demand), "{:?}", found.refusal);
    assert_eq!((found.depth, outcome.states, outcome.steps), expected);
}

#[test]
fn read_after_must_exclude_the_current_row() {
    read_refusal(
        search::<AfterAsAt>(&Menu::small(), 3, None),
        "read(After",
        (3, 17, 63),
    );
}

#[test]
fn read_must_fetch_beyond_a_pending_remove() {
    let mut menu = Menu::lean();
    menu.intents = vec![(Intent::Remove { key: b"k".to_vec() }, vec![])];
    menu.others = [b"k", b"z"]
        .map(|key| wire::encode_op(0, key, Some(b"confirmed")).unwrap())
        .into();
    menu.held = 1;
    menu.progress = false;
    read_refusal(
        search::<ShortConfirmedRead>(&menu, 8, None),
        "read(Low, 1)",
        (8, 2_629, 19_089),
    );
}
