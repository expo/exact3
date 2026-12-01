//! The counted law through the loop the product runs: a session begun as the product
//! begins one, served by `serve`, its writer behind a door that counts what reaches it
//! (given to `launch`), and driven through its client. Per kind of turn, at 200 and 1,600
//! notes (W10): an add posts one edit and the read its answer demands, and pumps the
//! writer once at each answer's wake (2 posts, 2 pumps). Two adds queued and admitted by
//! one drain before any answer post four: the first edit; at its answer the second edit and
//! the read the first demands, together; at the second's answer its read. Answers ready together
//! may share one wake, so they pump three or four times. The door is held over that run,
//! so both adds are shown admitted while their first edit waits unanswered. Two adds one
//! after the other, each answered first, are a row of their own (4 posts, 4 pumps). A turn
//! that touches no collection and a quiet second post nothing and pump nothing. The seed
//! is a door that pumps the writer after every post as well, which the same check refuses.

use super::*;
use crate::api::{Answer, Op, Until};
use crate::client::Client;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, Weak};

/// What reached the writer: posts and pumps; and the door's hold.
#[derive(Default)]
struct Tally {
    posts: AtomicU64,
    pumps: AtomicU64,
    /// While `Some`, a post waits here instead of reaching the writer: the door is held.
    held: Mutex<Option<Vec<Posted<CollectionCapability>>>>,
    /// The writer, to be given what was held.
    worker: Mutex<Weak<Worker<CollectionCapability>>>,
}

impl Tally {
    fn read(&self) -> [u64; 2] {
        [self.posts.load(SeqCst), self.pumps.load(SeqCst)]
    }

    fn hold(&self) {
        *self.held.lock().unwrap() = Some(Vec::new());
    }

    /// How many posts wait at the held door.
    fn holding(&self) -> usize {
        self.held.lock().unwrap().as_ref().map_or(0, Vec::len)
    }

    /// Give the writer what the door held, in order, and stop holding.
    fn release(&self) {
        let held = self.held.lock().unwrap().take().unwrap_or_default();
        let worker = self
            .worker
            .lock()
            .unwrap()
            .upgrade()
            .expect("the writer runs");
        for work in held {
            Door::post(&*worker, work).expect("the writer takes what was held");
        }
    }

    /// The tally once it has reached `least` and then held still for 300 ms: what a turn
    /// caused, all of it, on a machine however loaded. More than the law shows as more.
    fn settled(&self, least: [u64; 2]) -> [u64; 2] {
        let began = Instant::now();
        let (mut last, mut still) = (self.read(), Instant::now());
        loop {
            std::thread::sleep(Duration::from_millis(25));
            let now = self.read();
            let reached = now[0] >= least[0] && now[1] >= least[1];
            if now != last {
                (last, still) = (now, Instant::now());
            } else if reached && still.elapsed() > Duration::from_millis(300) {
                return now;
            }
            assert!(
                began.elapsed() < BOUND,
                "the tally {now:?} never reached {least:?}"
            );
        }
    }
}

/// The writer, each post and pump tallied; `excess` is the seed, a pump after every post.
struct Tallied {
    worker: Arc<Worker<CollectionCapability>>,
    tally: Arc<Tally>,
    excess: bool,
}

impl Door for Tallied {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>> {
        self.tally.posts.fetch_add(1, SeqCst);
        if let Some(held) = self.tally.held.lock().unwrap().as_mut() {
            held.push(work);
            return Ok(());
        }
        let posted = Door::post(&*self.worker, work);
        if self.excess {
            self.pumped();
        }
        posted
    }
    fn pumped(&self) {
        self.tally.pumps.fetch_add(1, SeqCst);
        self.worker.pumped()
    }
}

/// The node `test_id` names. A synchronous question: it drains every queued event first.
fn found(client: &Client, test_id: &str) -> Node {
    let find = Op::Sync(Question::Find {
        test_id: test_id.into(),
    });
    let Ok(Answer::Answered(Answered::Node(Some(node)))) = client.call(find) else {
        panic!("find {test_id}");
    };
    node
}

/// Queue a press on `node`.
fn queue_press(client: &Client, node: &Node) {
    let posted = client.call(Op::Post(Event::Press { node: node.clone() }));
    assert!(matches!(posted, Ok(Answer::Verdict(Verdict::Queued))));
}

fn press(client: &Client, test_id: &str) {
    queue_press(client, &found(client, test_id));
}

fn typed(client: &Client, title: &str) {
    let typed = client.call(Op::Type {
        test_id: "draft".into(),
        text: title.into(),
    });
    assert!(typed.is_ok(), "{typed:?}");
}

fn run(client: &Client) {
    let ran = client.call(Op::Run);
    assert!(
        matches!(ran, Ok(Answer::Verdict(Verdict::Accepted))),
        "{ran:?}"
    );
}

/// Each kind of turn's [posts, pumps] on a collection of `rows` notes, through `serve`:
/// an add, two adds in one run, two adds one after the other, a typed turn, and a quiet
/// second.
fn served(rows: usize, excess: bool) -> [[u64; 2]; 5] {
    let data = seeded(rows);
    let path = data.path().canonicalize().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("s");
    let tally = Arc::new(Tally::default());
    let counted = tally.clone();
    let started = crate::begin(Some(&app()), &dir, Hosts::default(), move |begun, ready| {
        let app = begun.app.clone().expect("an app session");
        let door = move |worker| {
            let worker = Arc::new(worker);
            *counted.worker.lock().unwrap() = Arc::downgrade(&worker);
            Tallied {
                worker,
                tally: counted,
                excess,
            }
        };
        super::super::origin::start_with(begun, ready, &app, Some(path), door)
    });
    assert!(matches!(started, Ok(crate::Started::New(_))));
    let client = Client::connect(&dir).unwrap();
    assert!(matches!(
        client.call(Op::Open("/".into())),
        Ok(Answer::Opened(_))
    ));
    let ready = Op::Wait {
        until: Until::Shows {
            test_id: "ready".into(),
            text: "Ready".into(),
        },
        within_ms: BOUND.as_millis() as u64,
        host: None,
    };
    assert!(matches!(client.call(ready), Ok(Answer::Held(_))));
    let mut before = tally.settled([0, 0]);
    let mut turns = LAW.iter();
    let mut turn = |act: &dyn Fn(&Client)| {
        let (posts, fewest, _) = turns.next().expect("a law for each turn");
        act(&client);
        let after = tally.settled([before[0] + posts, before[1] + fewest]);
        let cost = [after[0] - before[0], after[1] - before[1]];
        before = after;
        cost
    };
    let add = turn(&|client| {
        typed(client, "one");
        press(client, "add");
        run(client);
    });
    let two = turn(&|client| {
        tally.hold();
        typed(client, "two");
        // Both presses wait in the queue for the one drain that runs them: a question
        // between them would drain the first, and `Op::Run` runs one event.
        let add = found(client, "add");
        let posts = tally.read()[0];
        queue_press(client, &add);
        queue_press(client, &add);
        let queued = (tally.holding(), tally.read()[0] - posts);
        assert_eq!(queued, (0, 0), "an add was admitted before the drain");
        found(client, "draft");
        // Both adds are admitted and shown, the draft's and two rows, while the first
        // edit waits at the door: neither is answered.
        let Ok(Answer::Screen(Ok(screen))) = client.call(Op::Screen) else {
            panic!("the screen");
        };
        let shown = screen.iter().filter(|t| *t == "two").count();
        assert_eq!((tally.holding(), shown), (1, 3), "{screen:?}");
        tally.release();
    });
    let serial = turn(&|client| {
        let from = tally.read();
        typed(client, "three");
        press(client, "add");
        run(client);
        tally.settled([from[0] + 2, from[1] + 2]);
        press(client, "add");
        run(client);
    });
    let typing = turn(&|client| typed(client, "no collection"));
    let quiet = turn(&|_| std::thread::sleep(Duration::from_secs(1)));
    client.call(Op::Close).unwrap();
    [add, two, serial, typing, quiet]
}

/// Per kind of turn: its posts, and the fewest and most pumps.
const LAW: [(u64, u64, u64); 5] = [(2, 2, 2), (4, 3, 4), (4, 4, 4), (0, 0, 0), (0, 0, 0)];

fn lawful(counts: [[u64; 2]; 5]) -> bool {
    (counts.iter().zip(LAW)).all(|([posts, pumps], (law, fewest, most))| {
        *posts == law && (fewest..=most).contains(pumps)
    })
}

fn law_holds(rows: usize) {
    let started = Instant::now();
    let counts = served(rows, false);
    println!("{rows} notes: {counts:?} in {:?}", started.elapsed());
    assert!(lawful(counts), "{rows} notes: {counts:?} against {LAW:?}");
}

/// 25 strict commits seed it.
#[test]
fn each_turn_through_serve_costs_the_law_at_200_notes() {
    law_holds(200);
}

/// 200 strict commits seed it.
#[test]
fn each_turn_through_serve_costs_the_law_at_1600_notes() {
    law_holds(1_600);
}

#[test]
fn a_pump_after_every_post_is_refused() {
    let counts = served(200, true);
    assert!(!lawful(counts), "{counts:?}");
}
