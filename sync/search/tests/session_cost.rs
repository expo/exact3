use std::convert::Infallible;
use std::hint::black_box;
use std::time::Instant;

use exact_sync_api::{
    Availability, Batch, Commit, Edit, Failure, Head, Intent, Limits, Owner, Port, Session, Stored,
    Written,
};
use exact_sync_client::ReferenceClient;

#[path = "session/session_allocations.rs"]
mod allocations;
use allocations::{allocated, Allocations};

const INSTALLATION: [u8; 16] = [8; 16];
const LIMITS: Limits = Limits {
    run: 64,
    kept: 192,
    rows: 256,
    gone: 256,
    pending: 64,
};

#[derive(Debug)]
struct Memory {
    stored: Stored,
    device: exact_sync_api::Rows,
}

impl Port for Memory {
    type Error = Infallible;

    fn load(&mut self) -> Result<(Stored, bool), Infallible> {
        Ok((self.stored.clone(), true))
    }

    fn commit(&mut self, batch: &Batch) -> Commit<Infallible> {
        self.stored.apply_in_place(batch);
        for edit in &batch.device_only {
            match &edit.value {
                Some(value) => self.device.insert(edit.key.clone(), value.clone()),
                None => self.device.remove(&edit.key),
            };
        }
        Commit::Applied
    }
}

fn fixture(rows: usize) -> Memory {
    let row = [vec![0, 64], vec![b't'; 64], vec![1, 0], vec![b'b'; 256]].concat();
    Memory {
        stored: Stored {
            head: Some(Head {
                incarnation: 1,
                installation: INSTALLATION,
                last_saved: 0,
                frontier: 0,
                strict_frontier: 0,
                frontier_chain: [0; 32],
            }),
            position: 1,
            confirmed: (0..rows)
                .map(|n| (format!("row-{n:03}").into_bytes(), row.clone()))
                .collect(),
            ..Stored::default()
        },
        device: Default::default(),
    }
}

type Host = Session<ReferenceClient, Memory>;
type DeviceOwner = Owner<ReferenceClient, Memory>;

fn opened(rows: usize) -> (DeviceOwner, Host) {
    let mut owner = Owner::open(fixture(rows), 1, INSTALLATION, LIMITS).unwrap();
    assert_eq!(owner.certify(), Ok(0));
    let mut host = Session::open(fixture(rows), 1, INSTALLATION, LIMITS);
    assert_eq!(host.certify(), Availability::Ready);
    (owner, host)
}

fn work() -> (Intent, [Edit; 1]) {
    (
        Intent::Add {
            key: b"new-note".to_vec(),
            title: vec![b'x'; 64],
        },
        [Edit {
            key: b"draft".to_vec(),
            value: Some(b"edited".to_vec()),
        }],
    )
}

fn write_law(owner: Allocations, session: Allocations) -> bool {
    session == owner
}

#[test]
fn returned_write_costs_exactly_what_owner_act_costs() {
    let (intent, edits) = work();
    let mut counts = Vec::new();
    for rows in [1, 256] {
        let (mut owner, mut host) = opened(rows);
        let (expected, direct) = allocated(|| owner.act(&intent, &edits).unwrap());
        let (result, wrapped) = allocated(|| host.write(&intent, &edits));
        assert_eq!(
            result,
            Written::Saved {
                handle: expected.0,
                key: expected.1
            }
        );
        assert!(
            write_law(direct, wrapped),
            "{rows} rows: {direct:?} and {wrapped:?}"
        );
        let (reads, count) = allocated(|| {
            let revision = black_box(host.revision());
            let availability = black_box(host.availability());
            let waiting = black_box(host.waiting());
            (revision, availability, waiting)
        });
        assert_eq!(reads, (3, Availability::Ready, Some(1)));
        assert_eq!(count, Allocations::default());
        counts.push(direct);
        println!("{rows} rows: act {direct:?}, write {wrapped:?}, reads {count:?}");
    }
    assert_eq!(counts[0], counts[1]);

    let failed = Host::open(fixture(1), 2, INSTALLATION, LIMITS);
    let (reads, count) = allocated(|| {
        (
            failed.revision(),
            failed.availability(),
            failed.waiting(),
            failed.failure(),
        )
    });
    assert_eq!(
        reads,
        (
            1,
            Availability::Failed(Failure::WrongPeer.into()),
            None,
            Some(&Failure::WrongPeer)
        )
    );
    assert_eq!(count, Allocations::default());
}

#[test]
fn same_cost_law_refuses_copying_the_window() {
    let (intent, edits) = work();
    for rows in [1, 256] {
        let (mut owner, mut host) = opened(rows);
        let (_, direct) = allocated(|| owner.act(&intent, &edits));
        let (_, seeded) = allocated(|| {
            black_box(host.window());
            host.write(&intent, &edits)
        });
        assert!(!write_law(direct, seeded));
        assert!(seeded.bytes > direct.bytes);
    }
}

fn elapsed<T>(operation: impl FnOnce() -> T) -> (T, f64) {
    let start = Instant::now();
    let result = black_box(operation());
    (result, start.elapsed().as_secs_f64() * 1e6)
}

fn median(mut samples: Vec<f64>) -> f64 {
    samples.sort_unstable_by(f64::total_cmp);
    (samples[499] + samples[500]) / 2.0
}

#[test]
#[ignore = "run the 1,000-sample timing in release"]
fn session_medians() {
    let (intent, edits) = work();
    for rows in [1, 256] {
        let mut direct = Vec::new();
        let mut wrapped = Vec::new();
        for sample in 0..1000 {
            let (mut owner, mut host) = opened(rows);
            let mut act = || {
                let (answer, time) = elapsed(|| owner.act(&intent, &edits));
                assert!(answer.is_ok());
                direct.push(time);
            };
            let mut write = || {
                let (answer, time) = elapsed(|| host.write(&intent, &edits));
                assert!(matches!(answer, Written::Saved { .. }));
                wrapped.push(time);
            };
            if sample % 2 == 0 {
                act();
                write();
            } else {
                write();
                act();
            }
        }
        println!(
            "{rows} rows: median µs act={:.3}, write={:.3}",
            median(direct),
            median(wrapped)
        );
    }
}
