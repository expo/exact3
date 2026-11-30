#[path = "../../search/tests/session/session_allocations.rs"]
mod allocations;
#[allow(dead_code)]
mod support;

use std::{rc::Rc, time::Instant};

use exact_store_api::{Batch, Durability, Operation, Store};
use exact_store_memory::{Directories, Memory};
use exact_sync_api::{Availability, Edit, Installed, Intent, Session, Written};
use exact_sync_client::{notes::operation, ReferenceClient};

use allocations::{allocated, Allocations};
use support::{
    memory, memory_device, open, server, snapshot, Device, INCARNATION, INSTALLATION, LIMITS,
};

const SAMPLES: usize = 1_000;

type Host = Session<ReferenceClient, Device<Memory>>;

struct Fixture {
    image: Batch,
    reply: Vec<u8>,
    intent: Intent,
    edits: [Edit; 1],
}

impl Fixture {
    fn new(rows: usize) -> Self {
        let dirs = Rc::new(Directories::default());
        let mut owner = open(memory_device(&dirs, 1));
        owner.certify().unwrap();
        let mut server = server();
        for index in 0..rows {
            let key = format!("row-{index:03}");
            let key = key.as_bytes();
            for (kind, bytes) in [(0, &[b't'; 64][..]), (3, &[b'b'; 256][..])] {
                assert_eq!(
                    server.other(&operation(kind, key, Some(bytes)).unwrap()),
                    [1]
                );
            }
        }
        let reply = server.request(&owner.request().unwrap());
        owner.install(&reply).unwrap();
        let mut owner = open(owner.into_port());
        owner.certify().unwrap();
        assert_eq!(owner.window().unwrap().len(), rows);
        assert!(owner.writes().unwrap().is_empty());

        assert_eq!(
            server.other(&operation(1, b"row-000", Some(&[b'n'; 64])).unwrap()),
            [1]
        );
        let reply = server.request(&owner.request().unwrap());
        let image = Batch::new(
            snapshot(&memory(&dirs, 1))
                .into_iter()
                .map(|(key, value)| Operation::Put(key, value)),
        )
        .unwrap();
        Self {
            image,
            reply,
            intent: Intent::Add {
                key: b"new-note".to_vec(),
                title: vec![b'x'; 64],
            },
            edits: [Edit {
                key: b"draft".to_vec(),
                value: Some(b"edited".to_vec()),
            }],
        }
    }

    fn port(&self, durable: bool) -> Device<Memory> {
        let dirs = Rc::new(Directories::default().with_opened_durable(durable));
        memory(&dirs, 1)
            .commit(&self.image, Durability::Strict)
            .unwrap();
        memory_device(&dirs, 2)
    }
}

fn open_host(port: Device<Memory>) -> Host {
    Host::open(port, INCARNATION, INSTALLATION, LIMITS)
}

fn ready_host(port: Device<Memory>) -> Host {
    let mut host = open_host(port);
    assert_eq!(host.certify(), Availability::Ready);
    host
}

#[derive(Clone, Copy)]
struct Sample {
    micros: f64,
    allocations: Allocations,
}

fn measure<T>(call: impl FnOnce() -> T) -> (T, Sample) {
    let ((answer, micros), allocations) = allocated(|| {
        let start = Instant::now();
        let answer = std::hint::black_box(call());
        (answer, start.elapsed().as_secs_f64() * 1e6)
    });
    (
        answer,
        Sample {
            micros,
            allocations,
        },
    )
}

fn print(label: &str, samples: &[Sample]) {
    assert_eq!(samples.len(), SAMPLES);
    let mut times: Vec<_> = samples.iter().map(|sample| sample.micros).collect();
    times.sort_unstable_by(f64::total_cmp);
    let median = (times[SAMPLES / 2 - 1] + times[SAMPLES / 2]) / 2.0;
    let allocations = samples[0].allocations;
    assert!(samples
        .iter()
        .all(|sample| sample.allocations == allocations));
    println!(
        "{label}: {median:.3} us, {} B, {} allocations",
        allocations.bytes, allocations.calls
    );
}

fn print_open_and_certify(label: &str, opens: &[Sample], certifies: &[Sample]) {
    let pairs: Vec<_> = opens
        .iter()
        .zip(certifies)
        .map(|(opened, certified)| Sample {
            micros: opened.micros + certified.micros,
            allocations: Allocations {
                bytes: opened.allocations.bytes + certified.allocations.bytes,
                calls: opened.allocations.calls + certified.allocations.calls,
            },
        })
        .collect();
    print(label, &pairs);
}

#[test]
#[ignore = "run the 1,000-sample device-port measurement in release"]
fn hourly_session_device_cost() {
    for rows in [1, 256] {
        let fixture = Fixture::new(rows);
        let [mut act, mut write, mut install, mut durable_open, mut durable_certify, mut uncertain_open, mut uncertain_certify] =
            std::array::from_fn(|_| Vec::with_capacity(SAMPLES));

        for i in 0..SAMPLES {
            let mut owner = open(fixture.port(true));
            owner.certify().unwrap();
            let mut host = ready_host(fixture.port(true));
            let mut direct = || measure(|| owner.act(&fixture.intent, &fixture.edits));
            let mut session = || measure(|| host.write(&fixture.intent, &fixture.edits));
            let ((expected, a), (result, w)) = if i % 2 == 0 {
                (direct(), session())
            } else {
                let written = session();
                (direct(), written)
            };
            let (handle, key) = expected.unwrap();
            assert_eq!(result, Written::Saved { handle, key });
            assert_eq!(a.allocations, w.allocations);
            act.push(a);
            write.push(w);

            let mut host = ready_host(fixture.port(true));
            let (installed, sample) = measure(|| host.install(&fixture.reply));
            assert_eq!(installed, Installed::Installed);
            install.push(sample);

            for (durable, opens, certifies) in [
                (true, &mut durable_open, &mut durable_certify),
                (false, &mut uncertain_open, &mut uncertain_certify),
            ] {
                let port = fixture.port(durable);
                let (mut host, opened) = measure(|| open_host(port));
                assert_eq!(host.availability(), Availability::Opened);
                let (status, certified) = measure(|| host.certify());
                assert_eq!(status, Availability::Ready);
                opens.push(opened);
                certifies.push(certified);
            }
        }

        println!("{rows} retained rows, {SAMPLES} samples per operation");
        print("Owner::act", &act);
        print("Session::write", &write);
        print("Session::install", &install);
        print("durable Session::open", &durable_open);
        print("durable Session::certify", &durable_certify);
        print_open_and_certify("durable open plus certify", &durable_open, &durable_certify);
        print("non-durable Session::open", &uncertain_open);
        print("non-durable Session::certify", &uncertain_certify);
        print_open_and_certify(
            "non-durable open plus certify",
            &uncertain_open,
            &uncertain_certify,
        );
    }
}
