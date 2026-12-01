//! The counted law through the loop the product runs: a session begun as the product
//! begins one, served by `serve`, its writer behind a door that counts what reaches it
//! (given to `launch`), and driven through its client. Per kind of turn, at 200 and 1,600
//! notes (W10): an add posts one edit and the read its answer demands, and pumps the
//! writer once at each answer's wake (2 posts, 2 pumps). Two adds admitted in one run
//! before any answer post four: the first edit; at its answer the second edit and the read
//! the first demands, together; at the second's answer its read. Answers ready together
//! may share one wake, so they pump three or four times. A turn that touches no collection
//! and a quiet second post nothing and pump nothing. The seed is a door that pumps the
//! writer after every post as well, which the same check refuses.

use super::*;
use crate::api::{Answer, Op, Until};
use crate::client::Client;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::Arc;

/// What reached the writer: posts and pumps.
#[derive(Default)]
struct Tally {
    posts: AtomicU64,
    pumps: AtomicU64,
}

impl Tally {
    fn read(&self) -> [u64; 2] {
        [self.posts.load(SeqCst), self.pumps.load(SeqCst)]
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
    worker: Worker<CollectionCapability>,
    tally: Arc<Tally>,
    excess: bool,
}

impl Door for Tallied {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>> {
        self.tally.posts.fetch_add(1, SeqCst);
        let posted = Door::post(&self.worker, work);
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

fn press(client: &Client, test_id: &str) {
    let find = Op::Sync(Question::Find {
        test_id: test_id.into(),
    });
    let Ok(Answer::Answered(Answered::Node(Some(node)))) = client.call(find) else {
        panic!("find {test_id}");
    };
    let posted = client.call(Op::Post(Event::Press { node }));
    assert!(matches!(posted, Ok(Answer::Verdict(Verdict::Queued))));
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
/// an add, two adds in one run, a typed turn, and a quiet second.
fn served(rows: usize, excess: bool) -> [[u64; 2]; 4] {
    let data = seeded(rows);
    let path = data.path().canonicalize().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("s");
    let tally = Arc::new(Tally::default());
    let counted = tally.clone();
    let started = crate::begin(Some(&app()), &dir, Hosts::default(), move |begun, ready| {
        let app = begun.app.clone().expect("an app session");
        let door = move |worker| Tallied {
            worker,
            tally: counted,
            excess,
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
        typed(client, "two");
        press(client, "add");
        press(client, "add");
        run(client);
    });
    let typing = turn(&|client| typed(client, "no collection"));
    let quiet = turn(&|_| std::thread::sleep(Duration::from_secs(1)));
    client.call(Op::Close).unwrap();
    [add, two, typing, quiet]
}

/// Per kind of turn: its posts, and the fewest and most pumps.
const LAW: [(u64, u64, u64); 4] = [(2, 2, 2), (4, 3, 4), (0, 0, 0), (0, 0, 0)];

fn lawful(counts: [[u64; 2]; 4]) -> bool {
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
